//! Extractor de texto de pantalla (fase 6).
//!
//! Flujo: atajo o bandeja → [`start`] (enable DPI, captura de cada monitor y un overlay por monitor) →
//! cada overlay pide su PNG con [`screen_overlay_frame`] → selección del usuario → [`screen_ocr_run`]
//! (recorte, OCR en el worker, copia o traducción) o [`screen_overlay_cancel`] (Esc).
//!
//! Las capturas viven en memoria dentro de una sesión. Una sesión caduca tras [`SESSION_TTL`] sin uso;
//! un barrido periódico la elimina y cierra sus overlays. Los temporales PNG se borran siempre.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ac_screen::{Capture, Monitor, PxRect, ScreenError};
use ac_workerhost::{WorkerError, WorkerHandle};
use base64::Engine as _;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::offline;
use crate::state::AppState;
use crate::translator;
use crate::windows;

/// Caducidad de una sesión sin uso.
pub const SESSION_TTL: Duration = Duration::from_secs(60);
/// Periodo del barrido de sesiones caducadas.
const SWEEP_INTERVAL: Duration = Duration::from_secs(5);
/// Espera máxima del OCR de una región en el worker.
const OCR_TIMEOUT: Duration = Duration::from_secs(60);
/// Lado mínimo de una selección, en píxeles.
const MIN_SELECTION_PX: i64 = 4;
/// Prefijo de los temporales PNG (distinto del del convertidor).
const TEMP_PREFIX: &str = "pantalla-ocr-";

/// Error tipado del extractor. Serializa como `{"kind": "noMonitors"}` o `{"kind": "capture", "detail": …}`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum ScreenOcrError {
    #[error("no hay monitores disponibles")]
    NoMonitors,
    #[error("no se pudo capturar la pantalla: {0}")]
    Capture(String),
    #[error("el OCR no está disponible")]
    OcrUnavailable,
    #[error("no se reconoció texto en la selección")]
    EmptyResult,
    #[error("la sesión de captura caducó")]
    SessionExpired,
    #[error("selección no válida")]
    InvalidSelection,
}

impl From<ScreenError> for ScreenOcrError {
    fn from(e: ScreenError) -> Self {
        match e {
            ScreenError::NoMonitors => Self::NoMonitors,
            ScreenError::Os(detail) => Self::Capture(detail),
            ScreenError::Invalid(_) => Self::InvalidSelection,
        }
    }
}

/// Traduce un error del worker `ocr` a un error del extractor. `limit_*` (región demasiado grande) es
/// una selección no válida; `bad_input` es un recorte que no se pudo leer; el resto, OCR no disponible.
pub fn map_worker_error(e: &WorkerError) -> ScreenOcrError {
    match e.remote_code() {
        Some("limit_pixels" | "limit_bytes" | "limit_lines") => ScreenOcrError::InvalidSelection,
        Some("bad_input") => ScreenOcrError::Capture("recorte no legible".into()),
        _ => ScreenOcrError::OcrUnavailable,
    }
}

/// Selección del overlay en píxeles de la captura (origen arriba a la izquierda).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct SelectionRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Valida la selección contra una captura de `width` × `height` y la recorta a sus límites.
/// Un rectángulo demasiado pequeño, con tamaño negativo o fuera de la captura es `InvalidSelection`.
pub fn validate_selection(sel: SelectionRect, width: u32, height: u32) -> Result<PxRect, ScreenOcrError> {
    let min = MIN_SELECTION_PX;
    if i64::from(sel.w) < min || i64::from(sel.h) < min {
        return Err(ScreenOcrError::InvalidSelection);
    }
    let x0 = i64::from(sel.x).max(0);
    let y0 = i64::from(sel.y).max(0);
    let x1 = (i64::from(sel.x) + i64::from(sel.w)).min(i64::from(width));
    let y1 = (i64::from(sel.y) + i64::from(sel.h)).min(i64::from(height));
    if x1 - x0 < min || y1 - y0 < min {
        return Err(ScreenOcrError::InvalidSelection);
    }
    Ok(PxRect {
        x: x0 as i32,
        y: y0 as i32,
        w: (x1 - x0) as i32,
        h: (y1 - y0) as i32,
    })
}

/// Modo de reconocimiento pedido por la UI. Se pasa tal cual al worker como `engine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OcrMode {
    Fast,
    Accurate,
}

impl OcrMode {
    pub fn engine(self) -> &'static str {
        match self {
            OcrMode::Fast => "fast",
            OcrMode::Accurate => "accurate",
        }
    }
}

/// Destino del texto reconocido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OcrAction {
    Copy,
    Translate,
}

/// Respuesta de `screen_overlay_frame`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayFrame {
    pub png_data_url: String,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

/// Respuesta de `screen_ocr_run`. `lines` son las líneas del worker (`{text, bbox, confidence}`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrOutput {
    pub text: String,
    pub engine: String,
    pub lines: Value,
}

/// Captura de una sesión: un monitor por posición, con su captura en el mismo índice.
struct Session {
    monitors: Vec<Monitor>,
    captures: Vec<Capture>,
    last_used: Instant,
}

/// Almacén de sesiones de captura. Vive en `AppState`.
#[derive(Default)]
pub struct ScreenSessions {
    map: Mutex<HashMap<String, Session>>,
    seq: AtomicU64,
    /// Hay un arranque (captura + overlays) en curso: un segundo disparo se ignora.
    starting: AtomicBool,
}

impl ScreenSessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reserva el arranque. `false` si ya hay uno en curso: dos arranques a la vez colisionan en las
    /// etiquetas de los overlays y una sesión queda huérfana.
    fn try_begin_start(&self) -> bool {
        self.starting
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn end_start(&self) {
        self.starting.store(false, Ordering::Release);
    }

    fn insert(&self, monitors: Vec<Monitor>, captures: Vec<Capture>, now: Instant) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let id = format!("{:x}{:x}", nanos, self.seq.fetch_add(1, Ordering::Relaxed));
        self.lock().insert(
            id.clone(),
            Session {
                monitors,
                captures,
                last_used: now,
            },
        );
        id
    }

    /// Ejecuta `f` sobre la sesión viva y la marca como usada. Una sesión caducada responde
    /// `SessionExpired` aunque el barrido aún no la haya quitado.
    fn with<T>(
        &self,
        id: &str,
        now: Instant,
        f: impl FnOnce(&mut Session) -> Result<T, ScreenOcrError>,
    ) -> Result<T, ScreenOcrError> {
        let mut map = self.lock();
        let s = map.get_mut(id).ok_or(ScreenOcrError::SessionExpired)?;
        if is_expired(s.last_used, now) {
            return Err(ScreenOcrError::SessionExpired);
        }
        s.last_used = now;
        f(s)
    }

    /// Quita la sesión. Devuelve su número de monitores (overlays a cerrar), o `None` si no existía.
    fn remove(&self, id: &str) -> Option<usize> {
        self.lock().remove(id).map(|s| s.monitors.len())
    }

    /// Quita todas las sesiones. Devuelve el mayor número de monitores que tenían (0 si no había ninguna).
    fn clear(&self) -> usize {
        let mut map = self.lock();
        let max = map.values().map(|s| s.monitors.len()).max().unwrap_or(0);
        map.clear();
        max
    }

    /// Quita las sesiones caducadas. Devuelve el mayor número de monitores entre ellas (0 si ninguna).
    pub fn prune(&self, now: Instant) -> usize {
        let mut max = 0;
        self.lock().retain(|_, s| {
            if is_expired(s.last_used, now) {
                max = max.max(s.monitors.len());
                false
            } else {
                true
            }
        });
        max
    }
}

/// Una sesión caduca cuando lleva [`SESSION_TTL`] o más sin uso.
pub fn is_expired(last_used: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_used) >= SESSION_TTL
}

/// Worker `ocr` propio del extractor (proceso aparte del convertidor; se lanza al primer uso).
pub struct ScreenWorker(pub WorkerHandle);

/// Etiqueta de la ventana overlay del monitor `index`.
pub fn overlay_label(index: usize) -> String {
    format!("screen-overlay-{index}")
}

/// Nombre de un temporal: `pantalla-ocr-<pid>-<seq>.png`. Sin separadores ni datos de la sesión.
pub fn temp_png_name(pid: u32, seq: u64) -> String {
    format!("{TEMP_PREFIX}{pid}-{seq}.png")
}

/// Pid de quien creó un temporal, si el nombre es de este módulo.
pub fn parse_temp_pid(name: &str) -> Option<u32> {
    name.strip_prefix(TEMP_PREFIX)?
        .strip_suffix(".png")?
        .split('-')
        .next()?
        .parse()
        .ok()
}

/// Borra los temporales de otros procesos (huérfanos de un cierre brusco). Devuelve cuántos borró.
pub fn sweep_stale_temps(dir: &Path, own_pid: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if parse_temp_pid(&name).is_some_and(|pid| pid != own_pid) && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Temporal PNG del OCR: se escribe al crearlo y se borra al soltarlo (también si el OCR falla).
struct TempPng(PathBuf);

impl TempPng {
    fn write(dir: &Path, png: &[u8]) -> Result<Self, ScreenOcrError> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(dir).map_err(temp_error)?;
        // El guardián existe antes de escribir: si la escritura falla, el fichero parcial también se borra.
        let guard = Self(dir.join(temp_png_name(std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed))));
        std::fs::write(&guard.0, png).map_err(temp_error)?;
        Ok(guard)
    }
}

impl Drop for TempPng {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temp_error(e: std::io::Error) -> ScreenOcrError {
    ScreenOcrError::Capture(format!("temporal: {e}"))
}

/// PNG en memoria de una captura RGBA (sin copiar el búfer).
pub fn encode_png(cap: &Capture) -> Result<Vec<u8>, ScreenOcrError> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&cap.rgba, cap.width, cap.height, ExtendedColorType::Rgba8)
        .map_err(|e| ScreenOcrError::Capture(format!("PNG: {e}")))?;
    Ok(out)
}

/// Lee `{"text", "engine", "lines"}` de `ocr_image`. Texto vacío → `EmptyResult`.
pub fn parse_ocr_reply(v: &Value) -> Result<OcrOutput, ScreenOcrError> {
    let text = v
        .get("text")
        .and_then(Value::as_str)
        .ok_or(ScreenOcrError::OcrUnavailable)?
        .trim();
    if text.is_empty() {
        return Err(ScreenOcrError::EmptyResult);
    }
    Ok(OcrOutput {
        text: text.to_owned(),
        engine: v.get("engine").and_then(Value::as_str).unwrap_or("").to_owned(),
        lines: v.get("lines").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
    })
}

/// Captura todos los monitores (hilo de bloqueo: BitBlt puede tardar). Habilita DPI por monitor antes.
fn capture_all() -> Result<(Vec<Monitor>, Vec<Capture>), ScreenOcrError> {
    ac_screen::enable_per_monitor_dpi();
    let monitors = ac_screen::monitors()?;
    if monitors.is_empty() {
        return Err(ScreenOcrError::NoMonitors);
    }
    let captures = monitors.iter().map(ac_screen::capture).collect::<Result<Vec<_>, _>>()?;
    Ok((monitors, captures))
}

/// Cierra los overlays `0..count`. Oculta antes de cerrar para que no salgan en una captura siguiente.
fn close_overlays(app: &AppHandle, count: usize) {
    for i in 0..count {
        windows::close_overlay(app, &overlay_label(i));
    }
}

/// Termina una sesión: quita la captura y cierra sus overlays.
fn end_session(app: &AppHandle, session: &str) {
    let state = app.state::<AppState>();
    if let Some(count) = state.screen_ocr.remove(session) {
        close_overlays(app, count);
    }
}

/// Atajo «Extraer texto de pantalla» y entrada de bandeja. Sustituye una sesión anterior.
pub fn start(app: &AppHandle) {
    let sessions = &app.state::<AppState>().screen_ocr;
    if !sessions.try_begin_start() {
        tracing::info!("extractor de pantalla: ya hay una captura en curso, se ignora el disparo");
        return;
    }
    // Overlays previos fuera antes de capturar: no deben aparecer en la captura nueva.
    let previous = sessions.clear();
    close_overlays(app, previous);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        open_session(&app).await;
        app.state::<AppState>().screen_ocr.end_start();
    });
}

/// Captura, guarda la sesión y abre un overlay por monitor. Si un overlay no se abre, deshace la sesión.
async fn open_session(app: &AppHandle) {
    let captured = match tauri::async_runtime::spawn_blocking(capture_all).await {
        Ok(r) => r,
        Err(e) => Err(ScreenOcrError::Capture(format!("hilo de captura: {e}"))),
    };
    let (monitors, captures) = match captured {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "extractor de pantalla: captura fallida");
            return;
        }
    };
    let count = monitors.len();
    let state = app.state::<AppState>();
    let id = state.screen_ocr.insert(monitors.clone(), captures, Instant::now());
    for (i, m) in monitors.iter().enumerate() {
        let page = format!("overlay.html#session={id}&monitor={i}");
        if let Err(e) = windows::open_overlay(app, &overlay_label(i), &page, m.rect) {
            tracing::error!(monitor = i, error = %e, "extractor de pantalla: no se abrió el overlay");
            state.screen_ocr.remove(&id);
            close_overlays(app, count);
            return;
        }
    }
    tracing::info!(monitors = count, "extractor de pantalla: overlays abiertos");
}

/// Crea el worker OCR del extractor (perezoso) y el barrido de sesiones caducadas. Al arrancar borra los
/// temporales huérfanos de ejecuciones anteriores.
pub fn init(app: &AppHandle) {
    let spec = offline::ocr_worker_spec(crate::system::resource_dir(app));
    tracing::info!(exe = %spec.exe.display(), "worker OCR de pantalla configurado");
    app.manage(ScreenWorker(WorkerHandle::new(spec)));
    let temp_dir = app.state::<AppState>().paths.temp_dir();
    let removed = sweep_stale_temps(&temp_dir, std::process::id());
    if removed > 0 {
        tracing::info!(removed, "temporales de pantalla huérfanos borrados");
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(SWEEP_INTERVAL);
        loop {
            tick.tick().await;
            let expired = handle.state::<AppState>().screen_ocr.prune(Instant::now());
            if expired > 0 {
                tracing::info!(monitors = expired, "sesión de captura caducada: overlays cerrados");
                close_overlays(&handle, expired);
            }
        }
    });
}

/// Apaga el worker del extractor al salir (acotado a 3 s).
pub fn shutdown(app: &AppHandle) {
    let Some(worker) = app.try_state::<ScreenWorker>().map(|w| w.0.clone()) else {
        return;
    };
    tauri::async_runtime::block_on(async move {
        if tokio::time::timeout(Duration::from_secs(3), worker.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("el worker OCR de pantalla no se cerró a tiempo");
        }
    });
}

/// PNG de la captura de un monitor, para pintarla en su overlay.
#[tauri::command]
pub async fn screen_overlay_frame(
    app: AppHandle,
    session: String,
    monitor: usize,
) -> Result<OverlayFrame, ScreenOcrError> {
    let state = app.state::<AppState>();
    state.screen_ocr.with(&session, Instant::now(), |s| {
        let (Some(cap), Some(mon)) = (s.captures.get(monitor), s.monitors.get(monitor)) else {
            return Err(ScreenOcrError::InvalidSelection);
        };
        let png = encode_png(cap)?;
        Ok(OverlayFrame {
            png_data_url: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png)
            ),
            width: cap.width,
            height: cap.height,
            scale: mon.scale,
        })
    })
}

/// Recorta la selección, la reconoce y entrega el texto (copia o traducción). Cierra la sesión tras una
/// entrega correcta o un fallo del OCR. Si la selección es inválida, no hay texto (`EmptyResult`) o la entrega
/// falla, la sesión sigue viva y el usuario puede volver a seleccionar o reintentar.
#[tauri::command]
pub async fn screen_ocr_run(
    app: AppHandle,
    session: String,
    monitor: usize,
    rect: SelectionRect,
    mode: OcrMode,
    action: OcrAction,
) -> Result<OcrOutput, ScreenOcrError> {
    let state = app.state::<AppState>();
    let png = state.screen_ocr.with(&session, Instant::now(), |s| {
        let cap = s.captures.get(monitor).ok_or(ScreenOcrError::InvalidSelection)?;
        let area = validate_selection(rect, cap.width, cap.height)?;
        let crop = ac_screen::crop(cap, area)?;
        encode_png(&crop)
    })?;

    let tmp = TempPng::write(&state.paths.temp_dir(), &png)?;
    let worker = app.state::<ScreenWorker>().0.clone();
    let cmd = json!({
        "cmd": "ocr_image",
        "path": tmp.0.display().to_string(),
        "force": true,
        "engine": mode.engine(),
    });
    let reply = worker.request_with_timeout(cmd, OCR_TIMEOUT).await;
    drop(tmp);

    let output = match reply
        .map_err(|e| map_worker_error(&e))
        .and_then(|v| parse_ocr_reply(&v))
    {
        Ok(o) => o,
        Err(e) => {
            if e != ScreenOcrError::EmptyResult {
                end_session(&app, &session);
            }
            return Err(e);
        }
    };

    // Esc durante el OCR cancela la sesión: si ya no existe, no se entrega nada.
    state.screen_ocr.with(&session, Instant::now(), |_| Ok(()))?;

    let delivered = match action {
        OcrAction::Copy => app
            .clipboard()
            .write_text(output.text.clone())
            .map_err(|e| ScreenOcrError::Capture(format!("portapapeles: {e}"))),
        OcrAction::Translate => {
            translator::offer_text(&app, output.text.clone());
            Ok(())
        }
    };
    // Si la entrega falla, la sesión y los overlays se conservan para que el usuario vea el error y reintente.
    delivered?;
    end_session(&app, &session);
    Ok(output)
}

/// Esc en el overlay: cierra los overlays y libera la captura. Una sesión inexistente no es error.
#[tauri::command]
pub fn screen_overlay_cancel(app: AppHandle, session: String) {
    end_session(&app, &session);
}

/// Latido del overlay: mantiene viva la sesión mientras la ventana está abierta (la selección con el ratón
/// no llama al backend, así que sin él la sesión caducaría a mitad de la selección).
#[tauri::command]
pub fn screen_overlay_touch(app: AppHandle, session: String) -> Result<(), ScreenOcrError> {
    app.state::<AppState>()
        .screen_ocr
        .with(&session, Instant::now(), |_| Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: &str) -> Monitor {
        let rect = PxRect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        Monitor {
            id: id.into(),
            rect,
            work: rect,
            scale: 1.0,
            primary: true,
        }
    }

    fn capture() -> Capture {
        Capture {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        }
    }

    fn sel(x: i32, y: i32, w: i32, h: i32) -> SelectionRect {
        SelectionRect { x, y, w, h }
    }

    #[test]
    fn selection_inside_capture_is_kept() {
        let r = validate_selection(sel(10, 20, 30, 40), 100, 100).unwrap();
        assert_eq!(
            r,
            PxRect {
                x: 10,
                y: 20,
                w: 30,
                h: 40
            }
        );
    }

    #[test]
    fn selection_partly_outside_is_clamped() {
        let r = validate_selection(sel(-5, 90, 30, 30), 100, 100).unwrap();
        assert_eq!(
            r,
            PxRect {
                x: 0,
                y: 90,
                w: 25,
                h: 10
            }
        );
    }

    #[test]
    fn invalid_selections_are_rejected() {
        // Demasiado pequeña, negativa, totalmente fuera y fuera por la derecha.
        for s in [
            sel(0, 0, 3, 50),
            sel(0, 0, 50, 0),
            sel(0, 0, -10, 10),
            sel(200, 0, 10, 10),
            sel(-50, -50, 10, 10),
            sel(100, 0, 10, 10),
        ] {
            assert_eq!(
                validate_selection(s, 100, 100),
                Err(ScreenOcrError::InvalidSelection),
                "{s:?}"
            );
        }
    }

    #[test]
    fn huge_coordinates_do_not_overflow() {
        let r = validate_selection(sel(i32::MAX, i32::MAX, i32::MAX, i32::MAX), 100, 100);
        assert_eq!(r, Err(ScreenOcrError::InvalidSelection));
        // Con x = i32::MIN el extremo derecho queda a la izquierda del origen: no hay área.
        let r = validate_selection(sel(i32::MIN, 0, i32::MAX, 10), 100, 100);
        assert_eq!(r, Err(ScreenOcrError::InvalidSelection));
    }

    #[test]
    fn session_expires_after_ttl_without_use() {
        let store = ScreenSessions::default();
        let t0 = Instant::now();
        let id = store.insert(vec![monitor("a")], vec![capture()], t0);
        assert!(store.with(&id, t0 + Duration::from_secs(59), |_| Ok(())).is_ok());
        // Cada uso reinicia el reloj: a los 59 s se usó por última vez en t0 + 59 s.
        assert_eq!(
            store.with(&id, t0 + Duration::from_secs(59 + 60), |_| Ok(())),
            Err(ScreenOcrError::SessionExpired)
        );
    }

    #[test]
    fn use_refreshes_the_timer() {
        let store = ScreenSessions::default();
        let t0 = Instant::now();
        let id = store.insert(vec![monitor("a")], vec![capture()], t0);
        assert!(store.with(&id, t0 + Duration::from_secs(50), |_| Ok(())).is_ok());
        assert!(store.with(&id, t0 + Duration::from_secs(100), |_| Ok(())).is_ok());
        assert_eq!(
            store.with(&id, t0 + Duration::from_secs(160), |_| Ok(())),
            Err(ScreenOcrError::SessionExpired)
        );
    }

    #[test]
    fn prune_removes_expired_and_reports_monitor_count() {
        let store = ScreenSessions::default();
        let t0 = Instant::now();
        let old = store.insert(vec![monitor("a"), monitor("b")], vec![capture(), capture()], t0);
        let fresh = store.insert(vec![monitor("c")], vec![capture()], t0 + Duration::from_secs(30));
        assert_eq!(store.prune(t0 + Duration::from_secs(61)), 2);
        assert_eq!(
            store.with(&old, t0 + Duration::from_secs(61), |_| Ok(())),
            Err(ScreenOcrError::SessionExpired)
        );
        assert!(store.with(&fresh, t0 + Duration::from_secs(61), |_| Ok(())).is_ok());
    }

    #[test]
    fn remove_and_clear_report_overlays_to_close() {
        let store = ScreenSessions::default();
        let t0 = Instant::now();
        let id = store.insert(vec![monitor("a"), monitor("b")], vec![capture(), capture()], t0);
        assert_eq!(store.remove(&id), Some(2));
        assert_eq!(store.remove(&id), None);
        store.insert(vec![monitor("c")], vec![capture()], t0);
        assert_eq!(store.clear(), 1);
        assert_eq!(store.clear(), 0);
    }

    #[test]
    fn second_start_is_refused_until_the_first_ends() {
        let store = ScreenSessions::default();
        assert!(store.try_begin_start());
        assert!(!store.try_begin_start());
        store.end_start();
        assert!(store.try_begin_start());
    }

    #[test]
    fn temp_names_are_unique_and_safe() {
        let a = temp_png_name(10, 1);
        let b = temp_png_name(10, 2);
        assert_ne!(a, b);
        assert!(a.starts_with(TEMP_PREFIX) && a.ends_with(".png"));
        for n in [&a, &b] {
            assert!(!n.contains('/') && !n.contains('\\') && !n.contains(".."));
        }
    }

    #[test]
    fn temp_name_round_trips_pid() {
        assert_eq!(parse_temp_pid(&temp_png_name(4242, 7)), Some(4242));
        assert_eq!(parse_temp_pid("ocr-123-4.png"), None);
        assert_eq!(parse_temp_pid("pantalla-ocr-x-1.png"), None);
        assert_eq!(parse_temp_pid("pantalla-ocr-5-1.jpg"), None);
    }

    #[test]
    fn sweep_removes_only_other_processes_temps() {
        let dir = std::env::temp_dir().join(format!("ac-screen-sweep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join(temp_png_name(1, 1));
        let other = dir.join(temp_png_name(2, 1));
        let foreign = dir.join("ocr-2-1.png");
        for p in [&own, &other, &foreign] {
            std::fs::write(p, b"x").unwrap();
        }
        assert_eq!(sweep_stale_temps(&dir, 1), 1);
        assert!(own.exists() && foreign.exists() && !other.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn temp_png_is_removed_on_drop() {
        let dir = std::env::temp_dir().join(format!("ac-screen-drop-{}", std::process::id()));
        let tmp = TempPng::write(&dir, b"png").unwrap();
        let path = tmp.0.clone();
        assert!(path.exists());
        drop(tmp);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_errors_map_to_screen_errors() {
        let remote = |code: &str| WorkerError::Remote {
            code: code.into(),
            message: String::new(),
        };
        assert_eq!(
            map_worker_error(&remote("ocr_unavailable")),
            ScreenOcrError::OcrUnavailable
        );
        assert_eq!(
            map_worker_error(&remote("limit_pixels")),
            ScreenOcrError::InvalidSelection
        );
        assert_eq!(
            map_worker_error(&remote("limit_lines")),
            ScreenOcrError::InvalidSelection
        );
        assert!(matches!(
            map_worker_error(&remote("bad_input")),
            ScreenOcrError::Capture(_)
        ));
        assert_eq!(map_worker_error(&remote("internal")), ScreenOcrError::OcrUnavailable);
        assert_eq!(map_worker_error(&WorkerError::Timeout), ScreenOcrError::OcrUnavailable);
        assert_eq!(map_worker_error(&WorkerError::Crashed), ScreenOcrError::OcrUnavailable);
    }

    #[test]
    fn screen_errors_map_to_screen_errors() {
        assert_eq!(
            ScreenOcrError::from(ScreenError::NoMonitors),
            ScreenOcrError::NoMonitors
        );
        assert_eq!(
            ScreenOcrError::from(ScreenError::Invalid("x".into())),
            ScreenOcrError::InvalidSelection
        );
    }

    #[test]
    fn ocr_reply_text_and_empty_result() {
        let ok =
            parse_ocr_reply(&json!({"text": "  Hola \n", "engine": "paddle", "lines": [{"text": "Hola"}]})).unwrap();
        assert_eq!(ok.text, "Hola");
        assert_eq!(ok.engine, "paddle");
        assert_eq!(ok.lines.as_array().map(Vec::len), Some(1));
        assert_eq!(
            parse_ocr_reply(&json!({"text": " \n ", "engine": "windows"})),
            Err(ScreenOcrError::EmptyResult)
        );
        assert_eq!(
            parse_ocr_reply(&json!({"engine": "paddle"})),
            Err(ScreenOcrError::OcrUnavailable)
        );
    }

    #[test]
    fn errors_serialize_with_camel_case_kind() {
        assert_eq!(
            serde_json::to_value(ScreenOcrError::NoMonitors).unwrap(),
            json!({"kind": "noMonitors"})
        );
        assert_eq!(
            serde_json::to_value(ScreenOcrError::SessionExpired).unwrap(),
            json!({"kind": "sessionExpired"})
        );
        assert_eq!(
            serde_json::to_value(ScreenOcrError::Capture("x".into())).unwrap(),
            json!({"kind": "capture", "detail": "x"})
        );
    }

    #[test]
    fn encode_png_produces_png_signature() {
        let png = encode_png(&capture()).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
