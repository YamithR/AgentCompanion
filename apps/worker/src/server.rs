//! Servidor JSONL de un rol (`ocr` o `mt`). Procesa una petición a la vez en el hilo principal
//! (pdfium no es thread-safe; cancelar = matar el proceso). Las respuestas salen por el hilo escritor.
//!
//! Comandos:
//! - todos: `ping` → `{pong, version, role, mt_available, mt_models}`, donde
//!   `mt_models = {"es-en": {installed, loaded}, "en-es": {..}}` (`installed`: los archivos del modelo
//!   están en disco; `loaded`: ya está cargado en este proceso). Un par está listo para traducir sin
//!   error si `mt_available && installed`. `shutdown` → `{}` y termina.
//! - `ocr` (contrato C2; claves en snake_case):
//!   - `image_info {path}` → `{frames, width, height, bytes}`. `frames` = páginas de un TIFF; 1 en el resto.
//!     `width`/`height` son del primer fotograma; `bytes` es el tamaño del fichero.
//!   - `ocr_image {path, frame?: u32 = 0, force?: bool = false, engine?: "fast"|"accurate"|"paddle"|"windows"}` →
//!     `{skipped, skip_reason?: "small", frame, width, height, lines, text, engine, ms}`.
//!     Sin `force` se aplica `ac_ocr::should_ocr_image(width, height, bytes_del_fichero)`; si no pasa,
//!     `skipped = true`, `skip_reason = "small"`, `lines = []`, `text = ""` y `engine = null` (no hay OCR).
//!     Con `force = true` siempre hay OCR. `lines` van en orden de lectura: `{text, bbox:[x0,y0,x1,y1], confidence}`
//!     con `confidence` en 0..=1 (0.0 cuando el motor no la informa, en el respaldo `windows`). `text` es
//!     `ac_ocr::normalize_text` sobre esas líneas. `engine` es `"paddle"` o `"windows"`.
//!   - `pdf_text {path, page?}` → `{pages:[{index, width_pt, height_pt, image_area_pt2, text}]}`.
//!     `image_area_pt2` es la suma de áreas de los objetos imagen de la página, acotada a la caja de página
//!     (no recorre imágenes dentro de formularios). Límites: `limit_pages` sin `page` si hay más de
//!     `pdf::MAX_PAGES_PER_REQUEST` páginas; `limit_lines` / `limit_bytes` si el texto supera
//!     `pdf::MAX_TEXT_LINES_PER_REQUEST` / `pdf::MAX_TEXT_BYTES_PER_REQUEST`.
//!   - `pdf_ocr_page {path, page? (base 0) = 0, dpi?: 300}` → `{text, lines, width, height, engine, ms}`.
//!     Rasteriza con pdfium a `dpi` (72..=600, si no `bad_request`) y reconoce con `force = true`.
//!     Una página fuera de rango responde `frame_out_of_range`.
//!   - `pdf_render {path, page?, dpi?, out}` → `{out, width, height}` (PNG). Mismo `dpi` y mismas
//!     validaciones que `pdf_ocr_page`.
//!   - Límite de píxeles: antes de rasterizar se calcula el tamaño (caja de página en pt × `dpi` / 72) y, si
//!     supera `imaging::MAX_DECODED_PIXELS` (150 Mpx), responde `limit_pixels` sin rasterizar. El bitmap de
//!     pdfium se vuelve a comprobar antes de convertirlo a imagen.
//!   - Errores: `ocr_unavailable` (no carga ORT ni los modelos y no hay respaldo de Windows con idioma),
//!     `bad_input` (fichero ilegible, formato no soportado o corrupto), `bad_request` (argumentos),
//!     `limit_pages`, `limit_lines`, `limit_bytes`, `limit_pixels`, `frame_out_of_range`, `internal`.
//!   - Parámetro `engine` (opcional; ausente o `null` = `accurate`; otro valor = `bad_request`, se valida
//!     antes de leer la imagen). Solo elige el motor; la política `force`/`small` no cambia.
//!     - `accurate` (y `paddle`, alias): PaddleOCR (PP-OCRv6 Small); si no se puede crear, respaldo
//!       `ac_winocr` (solo Windows).
//!     - `fast`: `ac_winocr` (Windows.Media.Ocr); si no se puede crear, PaddleOCR.
//!     - `windows`: solo `ac_winocr`, sin respaldo.
//!
//!     El respaldo de Windows elige el primer idioma instalado `es*`, luego `en*`, luego el primero. Solo un
//!     fallo al crear un motor pasa al siguiente; un error del reconocimiento se devuelve tal cual. `engine`
//!     de la respuesta es el motor que reconoció (`"paddle"` | `"windows"`). Si ninguno sirve,
//!     `ocr_unavailable` con el motivo de cada uno.
//!   - Los timeouts por petición (60 s imagen, 120 s página PDF) los aplica el cliente: el worker es
//!     secuencial y cancelar significa matar el proceso.
//! - `mt`: `translate {text, src, tgt}` → `{text, ms}`;
//!   `translate_batch {segments:[..], src, tgt}` → `{translations:[..], ms}` (mismo orden y longitud;
//!   cada segmento conserva sus saltos de línea; todas las líneas van juntas al modelo);
//!   `mt_load {src, tgt}` → `{loaded:true, ms}` (precarga el modelo).
//! - Solo con la variable de entorno `AC_WORKER_DEBUG_CMDS=1` (pruebas del gestor de workers):
//!   `debug_sleep {ms}` → `{slept_ms}` y `debug_exit {code?}` (termina el proceso sin responder).

use std::collections::HashMap;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use image::DynamicImage;
use serde_json::{Map, Value, json};

use crate::imaging::{self, OcrDecision};
use crate::ocr::{OcrEngine, OcrPage, PaddleEngine};
use crate::pdf::{self, PdfEngine};
use crate::protocol::{ProtoError, Request, Writer, error_response, ok_response};
use crate::resources::Resources;
use crate::{mt, ocr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Ocr,
    Mt,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ocr" => Some(Self::Ocr),
            "mt" => Some(Self::Mt),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::Mt => "mt",
        }
    }
}

/// Variable de entorno que habilita los comandos `debug_*` (solo pruebas).
pub const DEBUG_CMDS_ENV: &str = "AC_WORKER_DEBUG_CMDS";

/// Máximo de segmentos por `translate_batch` (el cliente parte lotes mayores).
pub const MAX_BATCH_SEGMENTS: usize = 4096;

/// `page` opcional (índice desde 0). Un valor fuera del rango de `i32` es `bad_request`, no se trunca.
fn optional_page_arg(req: &Request) -> Result<Option<i32>, ProtoError> {
    match req.args.get("page") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => page_arg(req).map(Some),
    }
}

/// `page` obligatorio con valor por defecto 0 (índice desde 0, rango `i32`).
fn page_arg(req: &Request) -> Result<i32, ProtoError> {
    let p = req.u64_arg("page", 0)?;
    i32::try_from(p).map_err(|_| ProtoError::new("bad_request", "'page' fuera de rango"))
}

/// Convierte un error de PDF: los límites conservan su código (`limit_pages`, `limit_lines`).
fn pdf_error(e: anyhow::Error) -> ProtoError {
    match e.downcast::<pdf::LimitExceeded>() {
        Ok(l) => ProtoError::new(l.code, l.message),
        Err(e) => ProtoError::internal(e),
    }
}

/// `frame` opcional (base 0, rango `u32`).
fn frame_arg(req: &Request) -> Result<u32, ProtoError> {
    let f = req.u64_arg("frame", 0)?;
    u32::try_from(f).map_err(|_| ProtoError::new("bad_request", "'frame' fuera de rango"))
}

/// `force` opcional (booleano, por defecto `false`).
fn force_arg(req: &Request) -> Result<bool, ProtoError> {
    match req.args.get("force") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(ProtoError::new("bad_request", "'force' debe ser booleano")),
    }
}

/// Error de reconocimiento: las imágenes que el motor no admite son `bad_input`; el resto, `internal`.
fn ocr_error(e: anyhow::Error) -> ProtoError {
    match e.downcast_ref::<ac_winocr::WinOcrError>() {
        Some(ac_winocr::WinOcrError::ImageTooLarge { .. } | ac_winocr::WinOcrError::InvalidImage(_)) => {
            ProtoError::new("bad_input", format!("{e:#}"))
        }
        _ => ProtoError::internal(e),
    }
}

/// Motor pedido por el cliente en `ocr_image` (`engine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnginePref {
    /// `accurate` (defecto; alias `paddle`): PaddleOCR y, si no se puede crear, respaldo de Windows.
    Accurate,
    /// `fast`: Windows.Media.Ocr y, si no se puede crear, PaddleOCR.
    Fast,
    /// `windows`: solo Windows.Media.Ocr, sin respaldo.
    Windows,
}

/// Motor concreto que reconoce; su nombre es el `engine` de la respuesta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Paddle,
    Windows,
}

impl EnginePref {
    /// Valor del argumento `engine`: ausente o `null` = `accurate`; texto desconocido = `bad_request`.
    pub fn parse(v: Option<&Value>) -> Result<Self, ProtoError> {
        match v {
            None | Some(Value::Null) => Ok(Self::Accurate),
            Some(Value::String(s)) => match s.as_str() {
                "accurate" | "paddle" => Ok(Self::Accurate),
                "fast" => Ok(Self::Fast),
                "windows" => Ok(Self::Windows),
                other => Err(ProtoError::new("bad_request", format!("'engine' desconocido: {other}"))),
            },
            Some(_) => Err(ProtoError::new("bad_request", "'engine' debe ser texto")),
        }
    }

    /// Orden de intento. Solo un fallo al crear el motor pasa al siguiente.
    pub fn chain(self) -> &'static [Kind] {
        match self {
            Self::Accurate => &[Kind::Paddle, Kind::Windows],
            Self::Fast => &[Kind::Windows, Kind::Paddle],
            Self::Windows => &[Kind::Windows],
        }
    }
}

impl Kind {
    /// Nombre que recibe el cliente en `engine`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Paddle => "paddle",
            Self::Windows => "windows",
        }
    }

    /// Nombre legible para los mensajes de error.
    fn label(self) -> &'static str {
        match self {
            Self::Paddle => "PaddleOCR",
            Self::Windows => "OCR de Windows",
        }
    }
}

pub struct State {
    role: Role,
    res: Resources,
    /// Motor PaddleOCR cacheado; se crea en la primera petición que lo necesite.
    paddle: Option<Box<dyn OcrEngine>>,
    /// Motor de Windows cacheado; se crea en la primera petición que lo necesite.
    windows: Option<Box<dyn OcrEngine>>,
    pdf: Option<PdfEngine>,
    mt: HashMap<(String, String), mt::Translator>,
    debug_cmds: bool,
    /// Si es `false`, no se intenta el respaldo de Windows (las pruebas lo desactivan).
    windows_fallback: bool,
}

impl State {
    pub fn new(role: Role, res: Resources) -> Self {
        Self {
            role,
            res,
            paddle: None,
            windows: None,
            pdf: None,
            mt: HashMap::new(),
            debug_cmds: std::env::var(DEBUG_CMDS_ENV).is_ok_and(|v| v == "1"),
            windows_fallback: true,
        }
    }

    fn mt_models(&self) -> Value {
        let mut m = Map::new();
        for (src, tgt) in mt::PAIRS {
            let installed = mt::model_installed(&self.res.mt_dir(src, tgt));
            let loaded = self.mt.contains_key(&(src.to_string(), tgt.to_string()));
            m.insert(
                format!("{src}-{tgt}"),
                json!({"installed": installed, "loaded": loaded}),
            );
        }
        Value::Object(m)
    }

    /// PaddleOCR: ORT por ruta absoluta y luego los modelos. El error es texto para la cadena de motores.
    fn init_paddle(&self) -> Result<PaddleEngine, String> {
        ocr::init_ort(&self.res.ort_dll()).map_err(|e| format!("{e:#}"))?;
        let t = Instant::now();
        let eng = PaddleEngine::new(&self.res.ocr_dir()).map_err(|e| format!("{e:#}"))?;
        tracing::info!(ms = t.elapsed().as_millis() as u64, "motor OCR PaddleOCR listo");
        Ok(eng)
    }

    /// Motor de Windows (`Windows.Media.Ocr`) con el idioma `es` > `en` > primero instalado.
    fn init_windows(&self) -> Result<Box<dyn OcrEngine>, String> {
        if !self.windows_fallback {
            return Err("respaldo de Windows desactivado".into());
        }
        match ocr::windows_fallback().map_err(|e| format!("{e:#}"))? {
            Some(eng) => Ok(eng),
            None => Err("sin idioma de OCR de Windows instalado".into()),
        }
    }

    /// Motor `kind`, creándolo si hace falta. Un error no se cachea: se reintenta en la siguiente petición.
    fn engine_mut(&mut self, kind: Kind) -> Result<&mut dyn OcrEngine, String> {
        match kind {
            Kind::Paddle => {
                if self.paddle.is_none() {
                    let eng = self.init_paddle()?;
                    self.paddle = Some(Box::new(eng));
                }
                Ok(self.paddle.as_deref_mut().expect("inicializado"))
            }
            Kind::Windows => {
                if self.windows.is_none() {
                    self.windows = Some(self.init_windows()?);
                }
                Ok(self.windows.as_deref_mut().expect("inicializado"))
            }
        }
    }

    /// Reconoce con la cadena del motor pedido. Solo un fallo al crear un motor pasa al siguiente; un error
    /// del reconocimiento se devuelve tal cual. Si ningún motor se crea, `ocr_unavailable` con cada motivo.
    fn recognize(&mut self, img: &DynamicImage, pref: EnginePref) -> Result<(Kind, OcrPage), ProtoError> {
        let mut motivos = Vec::new();
        for (i, &kind) in pref.chain().iter().enumerate() {
            match self.engine_mut(kind) {
                Ok(eng) => {
                    if i > 0 {
                        tracing::warn!(motor = kind.name(), "motor OCR de respaldo usado");
                    }
                    let page = eng.recognize(img).map_err(ocr_error)?;
                    return Ok((kind, page));
                }
                Err(e) => motivos.push(format!("{} no disponible ({e})", kind.label())),
            }
        }
        Err(ProtoError::new("ocr_unavailable", motivos.join("; ")))
    }

    fn pdf_engine(&mut self) -> Result<&PdfEngine, ProtoError> {
        if self.pdf.is_none() {
            let eng = PdfEngine::new(&self.res.pdfium_dll())
                .map_err(|e| ProtoError::new("pdf_unavailable", format!("{e:#}")))?;
            self.pdf = Some(eng);
        }
        Ok(self.pdf.as_ref().expect("inicializado"))
    }

    fn translator(&mut self, src: &str, tgt: &str) -> Result<&mt::Translator, ProtoError> {
        if !mt::is_supported(src, tgt) {
            return Err(ProtoError::new(
                "unsupported_pair",
                format!("par no soportado: {src}->{tgt}"),
            ));
        }
        let key = (src.to_string(), tgt.to_string());
        if !self.mt.contains_key(&key) {
            let dir = self.res.mt_dir(src, tgt);
            let t = Instant::now();
            let tr = mt::Translator::new(&dir).map_err(|e| ProtoError::new("mt_unavailable", format!("{e:#}")))?;
            tracing::info!(pair = %format!("{src}-{tgt}"), ms = t.elapsed().as_millis() as u64, "modelo MT cargado");
            self.mt.insert(key.clone(), tr);
        }
        Ok(&self.mt[&key])
    }

    /// Ejecuta una petición (el bucle termina tras responder a `shutdown`).
    pub fn handle(&mut self, req: &Request) -> Result<Map<String, Value>, ProtoError> {
        let mut out = Map::new();
        match (self.role, req.cmd.as_str()) {
            (_, "ping") => {
                out.insert("pong".into(), json!(true));
                out.insert("version".into(), json!(ac_core::VERSION));
                out.insert("role".into(), json!(self.role.as_str()));
                out.insert("mt_available".into(), json!(mt::AVAILABLE));
                out.insert("mt_models".into(), self.mt_models());
            }
            (_, "shutdown") => {}
            (_, "debug_sleep") if self.debug_cmds => {
                let ms = req.u64_arg("ms", 0)?;
                std::thread::sleep(std::time::Duration::from_millis(ms));
                out.insert("slept_ms".into(), json!(ms));
            }
            (_, "debug_exit") if self.debug_cmds => {
                let code = req.u64_arg("code", 3)?;
                tracing::warn!(code, "debug_exit: saliendo sin responder");
                std::process::exit(code as i32);
            }
            (Role::Ocr, "image_info") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let info = imaging::info(&path)?;
                out.insert("frames".into(), json!(info.frames));
                out.insert("width".into(), json!(info.width));
                out.insert("height".into(), json!(info.height));
                out.insert("bytes".into(), json!(info.bytes));
            }
            (Role::Ocr, "ocr_image") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let frame = frame_arg(req)?;
                let force = force_arg(req)?;
                let pref = EnginePref::parse(req.args.get("engine"))?;
                let (img, bytes) = imaging::load_frame(&path, frame)?;
                out.insert("frame".into(), json!(frame));
                self.ocr_into(&img, bytes, force, pref, &mut out)?;
            }
            (Role::Ocr, "pdf_text") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let page = optional_page_arg(req)?;
                let pages = self.pdf_engine()?.extract_text(&path, page).map_err(pdf_error)?;
                out.insert(
                    "pages".into(),
                    serde_json::to_value(pages).map_err(anyhow::Error::from)?,
                );
            }
            (Role::Ocr, "pdf_render") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let dst = PathBuf::from(req.str_arg("out")?);
                let page = page_arg(req)?;
                let dpi = imaging::dpi_arg(req.args.get("dpi"))?;
                let img = self.pdf_engine()?.render_page(&path, page, dpi).map_err(pdf_error)?;
                img.save(&dst)
                    .map_err(|e| ProtoError::new("io", format!("{}: {e}", dst.display())))?;
                out.insert("out".into(), json!(dst));
                out.insert("width".into(), json!(img.width()));
                out.insert("height".into(), json!(img.height()));
            }
            (Role::Ocr, "pdf_ocr_page") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let page = optional_page_arg(req)?.unwrap_or(0);
                let dpi = imaging::dpi_arg(req.args.get("dpi"))?;
                let pdf = self.pdf_engine()?;
                let count = pdf.page_count(&path).map_err(pdf_error)?;
                if u32::try_from(page).unwrap_or(u32::MAX) >= count {
                    return Err(ProtoError::new(
                        "frame_out_of_range",
                        format!("página {page} fuera de rango (hay {count})"),
                    ));
                }
                let img = pdf.render_page(&path, page, dpi).map_err(pdf_error)?;
                out.insert("page".into(), json!(page));
                // Una página rasterizada para OCR se reconoce siempre (force = true).
                self.ocr_into(&img, 0, true, EnginePref::Accurate, &mut out)?;
            }
            (Role::Mt, "translate") => {
                let text = req.str_arg("text")?.to_string();
                let src = req.str_arg("src")?.to_string();
                let tgt = req.str_arg("tgt")?.to_string();
                let t = Instant::now();
                let translated = self.translator(&src, &tgt)?.translate(&text)?;
                out.insert("text".into(), json!(translated));
                out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
            }
            (Role::Mt, "translate_batch") => {
                let segments = segments_arg(req)?;
                let src = req.str_arg("src")?.to_string();
                let tgt = req.str_arg("tgt")?.to_string();
                let t = Instant::now();
                // Se valida el par (y se carga el modelo) aunque el lote venga vacío.
                let tr = self.translator(&src, &tgt)?;
                let translations = if segments.is_empty() {
                    Vec::new()
                } else {
                    tr.translate_batch(&segments)?
                };
                tracing::debug!(
                    segments = segments.len(),
                    ms = t.elapsed().as_millis() as u64,
                    "lote MT"
                );
                out.insert("translations".into(), json!(translations));
                out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
            }
            (Role::Mt, "mt_load") => {
                let src = req.str_arg("src")?.to_string();
                let tgt = req.str_arg("tgt")?.to_string();
                let t = Instant::now();
                self.translator(&src, &tgt)?;
                out.insert("loaded".into(), json!(true));
                out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
            }
            (role, cmd) => {
                return Err(ProtoError::new(
                    "unknown_cmd",
                    format!("comando '{cmd}' no disponible en el rol {}", role.as_str()),
                ));
            }
        }
        Ok(out)
    }

    /// Política de OCR (`force` la salta) y, si procede, reconocimiento con el motor `pref`.
    /// Rellena `out` con el contrato C2.
    fn ocr_into(
        &mut self,
        img: &DynamicImage,
        bytes: u64,
        force: bool,
        pref: EnginePref,
        out: &mut Map<String, Value>,
    ) -> Result<(), ProtoError> {
        let t = Instant::now();
        let (w, h) = (img.width(), img.height());
        out.insert("width".into(), json!(w));
        out.insert("height".into(), json!(h));
        match imaging::decide(force, w, h, bytes) {
            OcrDecision::Skip { reason } => {
                out.insert("skipped".into(), json!(true));
                out.insert("skip_reason".into(), json!(reason));
                out.insert("lines".into(), json!([]));
                out.insert("text".into(), json!(""));
                out.insert("engine".into(), Value::Null);
            }
            OcrDecision::Run => {
                let (kind, page) = self.recognize(img, pref)?;
                imaging::check_ocr_lines(page.lines.len())?;
                let (lines, text) = ocr::reading_output(page.lines);
                out.insert("skipped".into(), json!(false));
                out.insert(
                    "lines".into(),
                    serde_json::to_value(&lines).map_err(anyhow::Error::from)?,
                );
                out.insert("text".into(), json!(text));
                out.insert("engine".into(), json!(kind.name()));
            }
        }
        out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
        Ok(())
    }
}

/// `segments`: lista de textos (como mucho [`MAX_BATCH_SEGMENTS`]).
fn segments_arg(req: &Request) -> Result<Vec<String>, ProtoError> {
    let arr = req
        .args
        .get("segments")
        .and_then(Value::as_array)
        .ok_or_else(|| ProtoError::new("bad_request", "falta la lista 'segments'"))?;
    if arr.len() > MAX_BATCH_SEGMENTS {
        return Err(ProtoError::new(
            "bad_request",
            format!("demasiados segmentos ({} > {MAX_BATCH_SEGMENTS})", arr.len()),
        ));
    }
    arr.iter()
        .enumerate()
        .map(|(i, v)| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| ProtoError::new("bad_request", format!("segments[{i}] debe ser texto")))
        })
        .collect()
}

/// Bucle principal: lee stdin línea a línea hasta EOF o `shutdown`.
pub fn run(role: Role, res: Resources) -> Result<()> {
    tracing::info!(role = role.as_str(), bin = %res.bin_dir.display(), models = %res.models_dir.display(), "worker iniciado");
    let writer = Writer::spawn();
    let mut state = State::new(role, res);
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("stdin: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let req = match Request::parse(&line) {
            Ok(r) => r,
            Err(resp) => {
                writer.send(resp);
                continue;
            }
        };
        let t = Instant::now();
        let resp = match state.handle(&req) {
            Ok(body) => ok_response(req.id.clone(), body),
            Err(e) => {
                tracing::warn!(cmd = %req.cmd, code = e.code, "error: {}", e.message);
                error_response(req.id.clone(), e.code, &e.message)
            }
        };
        tracing::debug!(cmd = %req.cmd, ms = t.elapsed().as_millis() as u64, "petición");
        writer.send(resp);
        if req.cmd == "shutdown" {
            break;
        }
    }
    writer.finish();
    tracing::info!("worker terminado");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(role: Role) -> State {
        let d = std::env::temp_dir().join("ac-worker-no-existe");
        State::new(
            role,
            Resources {
                bin_dir: d.clone(),
                models_dir: d,
            },
        )
    }

    #[test]
    fn ping_works_without_native_libs() {
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"ping"}"#).unwrap();
        let body = s.handle(&r).unwrap();
        assert_eq!(body["pong"], json!(true));
        assert_eq!(body["role"], json!("ocr"));
        assert_eq!(body["version"], json!(ac_core::VERSION));
    }

    #[test]
    fn role_gates_commands() {
        let mut s = state(Role::Mt);
        let r = Request::parse(r#"{"id":1,"cmd":"ocr_image","path":"x.png"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"translate","text":"a","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
    }

    #[test]
    fn translate_validates_pair_and_args() {
        let mut s = state(Role::Mt);
        let r = Request::parse(r#"{"id":1,"cmd":"translate","text":"a","src":"es","tgt":"fr"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unsupported_pair");
        let r = Request::parse(r#"{"id":1,"cmd":"translate","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "bad_request");
        let r = Request::parse(r#"{"id":1,"cmd":"translate","text":"a","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "mt_unavailable");
    }

    #[test]
    fn ping_reports_mt_models() {
        let mut s = state(Role::Mt);
        let body = s.handle(&Request::parse(r#"{"id":1,"cmd":"ping"}"#).unwrap()).unwrap();
        assert_eq!(body["mt_models"]["es-en"], json!({"installed": false, "loaded": false}));
        assert_eq!(body["mt_models"]["en-es"]["installed"], json!(false));
    }

    #[test]
    fn translate_batch_validates_args() {
        let mut s = state(Role::Mt);
        let bad = [
            r#"{"id":1,"cmd":"translate_batch","src":"es","tgt":"en"}"#,
            r#"{"id":1,"cmd":"translate_batch","segments":"a","src":"es","tgt":"en"}"#,
            r#"{"id":1,"cmd":"translate_batch","segments":["a",2],"src":"es","tgt":"en"}"#,
            r#"{"id":1,"cmd":"translate_batch","segments":["a"],"src":"es"}"#,
        ];
        for b in bad {
            assert_eq!(
                s.handle(&Request::parse(b).unwrap()).unwrap_err().code,
                "bad_request",
                "{b}"
            );
        }
        let r = Request::parse(r#"{"id":1,"cmd":"translate_batch","segments":["a"],"src":"es","tgt":"fr"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unsupported_pair");
        let r = Request::parse(r#"{"id":1,"cmd":"translate_batch","segments":[],"src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "mt_unavailable");
        let r = Request::parse(r#"{"id":1,"cmd":"mt_load","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "mt_unavailable");
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"translate_batch","segments":[],"src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
    }

    #[test]
    fn too_many_segments_rejected() {
        let mut s = state(Role::Mt);
        let segs = vec![""; MAX_BATCH_SEGMENTS + 1];
        let line = json!({"id":1,"cmd":"translate_batch","segments":segs,"src":"es","tgt":"en"}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
            "bad_request"
        );
    }

    #[test]
    fn debug_cmds_are_hidden_by_default() {
        let mut s = state(Role::Mt);
        s.debug_cmds = false;
        let r = Request::parse(r#"{"id":1,"cmd":"debug_sleep","ms":1}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
        let r = Request::parse(r#"{"id":1,"cmd":"debug_exit"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
        s.debug_cmds = true;
        let r = Request::parse(r#"{"id":1,"cmd":"debug_sleep","ms":1}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap()["slept_ms"], json!(1));
    }

    #[test]
    fn page_argument_is_validated_not_truncated() {
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf","page":4294967296}"#).unwrap();
        assert_eq!(page_arg(&r).unwrap_err().code, "bad_request");
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf","page":"uno"}"#).unwrap();
        assert_eq!(optional_page_arg(&r).unwrap_err().code, "bad_request");
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf"}"#).unwrap();
        assert_eq!(optional_page_arg(&r).unwrap(), None);
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf","page":3}"#).unwrap();
        assert_eq!(optional_page_arg(&r).unwrap(), Some(3));
    }

    #[test]
    fn pdf_limits_keep_their_code_over_the_protocol() {
        let e: anyhow::Error = pdf::check_page_count(u32::MAX).unwrap_err().into();
        assert_eq!(pdf_error(e).code, "limit_pages");
        let e: anyhow::Error = pdf::check_text_lines(usize::MAX).unwrap_err().into();
        assert_eq!(pdf_error(e).code, "limit_lines");
        let e: anyhow::Error = pdf::check_render_pixels(u64::MAX, 1).unwrap_err().into();
        assert_eq!(pdf_error(e).code, "limit_pixels");
        assert_eq!(pdf_error(anyhow::anyhow!("otro")).code, "internal");
    }

    #[test]
    fn missing_dll_is_reported_not_panicking() {
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "pdf_unavailable");
    }

    /// Estado sin respaldo de Windows: el OCR falla de forma determinista en cualquier máquina.
    fn ocr_state() -> State {
        let mut s = state(Role::Ocr);
        s.windows_fallback = false;
        s
    }

    fn tmp_png(w: u32, h: u32) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("img.png");
        image::RgbImage::new(w, h).save(&p).unwrap();
        (d, p)
    }

    #[test]
    fn image_info_reports_size_and_single_frame() {
        let (_d, p) = tmp_png(16, 8);
        let mut s = ocr_state();
        let line = json!({"id":1,"cmd":"image_info","path":p}).to_string();
        let body = s.handle(&Request::parse(&line).unwrap()).unwrap();
        assert_eq!(body["frames"], json!(1));
        assert_eq!(body["width"], json!(16));
        assert_eq!(body["height"], json!(8));
        assert!(body["bytes"].as_u64().unwrap() > 0);
    }

    #[test]
    fn ocr_image_small_image_is_skipped_without_engine() {
        let (_d, p) = tmp_png(16, 16);
        let mut s = ocr_state();
        let line = json!({"id":1,"cmd":"ocr_image","path":p}).to_string();
        let body = s.handle(&Request::parse(&line).unwrap()).unwrap();
        assert_eq!(body["skipped"], json!(true));
        assert_eq!(body["skip_reason"], json!("small"));
        assert_eq!(body["lines"], json!([]));
        assert_eq!(body["text"], json!(""));
        assert_eq!(body["engine"], Value::Null);
        assert!(
            s.paddle.is_none() && s.windows.is_none(),
            "la política no debe arrancar el motor"
        );
    }

    #[test]
    fn ocr_image_forced_without_engine_is_unavailable() {
        let (_d, p) = tmp_png(16, 16);
        let mut s = ocr_state();
        let line = json!({"id":1,"cmd":"ocr_image","path":p,"force":true}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
            "ocr_unavailable"
        );
    }

    #[test]
    fn ocr_image_frame_and_force_args_are_validated() {
        let (_d, p) = tmp_png(16, 16);
        let mut s = ocr_state();
        let frame = json!({"id":1,"cmd":"ocr_image","path":p,"frame":1}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&frame).unwrap()).unwrap_err().code,
            "frame_out_of_range"
        );
        let neg = json!({"id":1,"cmd":"ocr_image","path":p,"frame":-1}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&neg).unwrap()).unwrap_err().code,
            "bad_request"
        );
        let force = json!({"id":1,"cmd":"ocr_image","path":p,"force":"sí"}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&force).unwrap()).unwrap_err().code,
            "bad_request"
        );
    }

    #[test]
    fn engine_arg_defaults_and_aliases() {
        assert_eq!(EnginePref::parse(None).unwrap(), EnginePref::Accurate);
        assert_eq!(EnginePref::parse(Some(&Value::Null)).unwrap(), EnginePref::Accurate);
        assert_eq!(
            EnginePref::parse(Some(&json!("accurate"))).unwrap(),
            EnginePref::Accurate
        );
        assert_eq!(EnginePref::parse(Some(&json!("paddle"))).unwrap(), EnginePref::Accurate);
        assert_eq!(EnginePref::parse(Some(&json!("fast"))).unwrap(), EnginePref::Fast);
        assert_eq!(EnginePref::parse(Some(&json!("windows"))).unwrap(), EnginePref::Windows);
    }

    #[test]
    fn engine_arg_rejects_unknown_values() {
        for bad in [json!("turbo"), json!("FAST"), json!(""), json!(5), json!(true)] {
            assert_eq!(EnginePref::parse(Some(&bad)).unwrap_err().code, "bad_request", "{bad}");
        }
    }

    #[test]
    fn engine_chains_put_the_preferred_engine_first() {
        assert_eq!(EnginePref::Accurate.chain(), &[Kind::Paddle, Kind::Windows]);
        assert_eq!(EnginePref::Fast.chain(), &[Kind::Windows, Kind::Paddle]);
        assert_eq!(EnginePref::Windows.chain(), &[Kind::Windows]);
        assert_eq!(Kind::Paddle.name(), "paddle");
        assert_eq!(Kind::Windows.name(), "windows");
    }

    #[test]
    fn engine_arg_is_validated_before_reading_the_image() {
        // Un fichero inexistente daría `bad_input`; el argumento inválido debe responder antes.
        let mut s = ocr_state();
        let line = json!({"id":1,"cmd":"ocr_image","path":"C:\\ac-no-existe\\x.png","engine":"turbo"}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
            "bad_request"
        );
    }

    #[test]
    fn engine_choice_does_not_change_the_small_image_policy() {
        // Con `fast` una imagen pequeña también se salta y no arranca ningún motor.
        let (_d, p) = tmp_png(16, 16);
        let mut s = ocr_state();
        let line = json!({"id":1,"cmd":"ocr_image","path":p,"engine":"fast"}).to_string();
        let body = s.handle(&Request::parse(&line).unwrap()).unwrap();
        assert_eq!(body["skipped"], json!(true));
        assert_eq!(body["engine"], Value::Null);
        assert!(s.paddle.is_none() && s.windows.is_none());
    }

    #[test]
    fn forced_engine_without_any_backend_reports_each_reason() {
        let (_d, p) = tmp_png(16, 16);
        let mut s = ocr_state();
        // Sin respaldo de Windows y sin ORT: `accurate` y `fast` fallan con los dos motivos.
        for engine in ["accurate", "fast"] {
            let line = json!({"id":1,"cmd":"ocr_image","path":p,"force":true,"engine":engine}).to_string();
            let err = s.handle(&Request::parse(&line).unwrap()).unwrap_err();
            assert_eq!(err.code, "ocr_unavailable", "{engine}");
            assert!(err.message.contains("PaddleOCR"), "{engine}: {}", err.message);
            assert!(err.message.contains("OCR de Windows"), "{engine}: {}", err.message);
        }
        // `windows` no prueba PaddleOCR: solo informa el motivo de Windows.
        let line = json!({"id":1,"cmd":"ocr_image","path":p,"force":true,"engine":"windows"}).to_string();
        let err = s.handle(&Request::parse(&line).unwrap()).unwrap_err();
        assert_eq!(err.code, "ocr_unavailable");
        assert!(err.message.contains("OCR de Windows"));
        assert!(!err.message.contains("PaddleOCR"), "{}", err.message);
        assert!(s.paddle.is_none() && s.windows.is_none());
    }

    #[test]
    fn missing_image_is_bad_input_for_both_commands() {
        let mut s = ocr_state();
        for cmd in ["image_info", "ocr_image"] {
            let line = json!({"id":1,"cmd":cmd,"path":"C:\\ac-no-existe\\x.png"}).to_string();
            assert_eq!(
                s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
                "bad_input",
                "{cmd}"
            );
        }
    }

    #[test]
    fn pdf_ocr_page_validates_dpi_before_loading_pdfium() {
        let mut s = ocr_state();
        for dpi in [71, 601] {
            let line = json!({"id":1,"cmd":"pdf_ocr_page","path":"x.pdf","dpi":dpi}).to_string();
            assert_eq!(
                s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
                "bad_request"
            );
        }
        // Con un dpi válido sí se intenta cargar pdfium, que no existe en este estado.
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_ocr_page","path":"x.pdf","dpi":300}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "pdf_unavailable");
    }

    #[test]
    fn pdf_render_validates_dpi_like_pdf_ocr_page() {
        let mut s = ocr_state();
        for dpi in [71, 601] {
            let line = json!({"id":1,"cmd":"pdf_render","path":"x.pdf","out":"y.png","dpi":dpi}).to_string();
            assert_eq!(
                s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
                "bad_request"
            );
        }
    }

    #[test]
    fn ocr_commands_are_ocr_role_only() {
        let mut s = state(Role::Mt);
        for cmd in ["image_info", "pdf_ocr_page"] {
            let line = json!({"id":1,"cmd":cmd,"path":"x"}).to_string();
            assert_eq!(
                s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
                "unknown_cmd",
                "{cmd}"
            );
        }
    }

    #[test]
    fn recognition_errors_map_to_protocol_codes() {
        let too_big = anyhow::Error::from(ac_winocr::WinOcrError::ImageTooLarge {
            width: 1,
            height: 1,
            max: 0,
        });
        assert_eq!(ocr_error(too_big).code, "bad_input");
        let other = anyhow::Error::from(ac_winocr::WinOcrError::Unsupported);
        assert_eq!(ocr_error(other).code, "internal");
        assert_eq!(ocr_error(anyhow::anyhow!("motor caído")).code, "internal");
    }
}
