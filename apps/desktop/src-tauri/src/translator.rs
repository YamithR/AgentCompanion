//! Traductor en la bandeja: cadena de motores, worker `mt`, historial, ventana y captura de la selección.
//!
//! - **Cadena** (`ac_translate::EngineChain`): motor online opcional (DeepL/Azure, clave del Administrador
//!   de credenciales) → [`OfflineEngine`]. Se reconstruye al cambiar la configuración relevante o una clave;
//!   la vieja se **retira** (`EngineChain::retire`): cancela lo que tenga en vuelo y rechaza toda petición
//!   posterior, así ningún texto llega a un motor online que el usuario acaba de desactivar. Desactivar el
//!   motor online instala la cadena solo-offline de forma síncrona (antes de que `save_settings` responda),
//!   y `translator_set_key`/`translator_clear_key` esperan a la reconstrucción antes de devolver.
//! - **Generación**: la asigna el backend (`EngineChain::next_generation`) y se compone con la *época* de la
//!   cadena (`época << 32 | generación`), así sigue siendo única y creciente aunque la cadena se reconstruya.
//!   La UI solo muestra resultados cuya generación coincide con su última petición.
//! - **Claves**: van **solo** al Administrador de credenciales (`ac_translate::secrets`), nunca a
//!   `settings.json`, a los registros ni de vuelta a la UI: la UI solo sabe si hay clave guardada.
//! - **Worker**: un `WorkerHandle` (rol `mt`) compartido; el modelo se precarga (`mt_load`) al mostrar la
//!   ventana; su estado se emite a todas las ventanas ([`WORKER_STATUS`]); se apaga al salir. Si queda
//!   deshabilitado (circuit breaker / exe ausente) solo se rearma por acción del usuario:
//!   `translator_worker_reset` («Reiniciar motor offline») o «Probar motor offline».
//! - **Ocultar** la ventana emite [`TRANSLATOR_HIDDEN`]: la UI cancela la traducción en curso (su
//!   resultado ya no se muestra ni se copia al portapapeles).
//! - **Ventana**: precreada oculta; su tamaño se guarda solo al ocultarla y solo si cambió (como ClipNotes).
//! - **Traducir la selección**: `ac_selection::capture_selection` en un hilo de bloqueo **antes** de mostrar
//!   ninguna ventana propia; luego la ventana aparece junto a la ventana/caret de origen y traduce.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use ac_core::settings::{OnlineEngine, TranslatorSettings, UiLanguage};
use ac_selection::{CaptureOptions, Method, Rect, SelectionError};
use ac_translate::online::{AzureEngine, DeepLEngine};
use ac_translate::secrets::{self, SecretError};
use ac_translate::{
    EngineChain, EngineId, History, HistoryEntry, Lang, SegmentBatch, TermProtector, TranslateEngine, TranslateError,
    TranslateOutcome, TranslateRequest, warnings,
};
use ac_workerhost::{WorkerHandle, WorkerStatus};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, State, WebviewWindow};
use tokio_util::sync::CancellationToken;

use crate::clipnotes::{SizeMemory, clamp_size};
use crate::offline::{self, DISABLED_PREFIX, ENGINE_PREFIX, OfflineEngine};
use crate::state::AppState;
use crate::windows::{self, WindowKind};

/// La ventana del traductor se mostró (foco en el texto de origen).
pub const TRANSLATOR_SHOWN: &str = "translator-shown";
/// La ventana del traductor se ocultó (Esc, cerrar, atajo): la UI cancela la petición en curso.
pub const TRANSLATOR_HIDDEN: &str = "translator-hidden";
/// Hay una captura de la selección pendiente: la UI la recoge con `translator_take_selection`.
pub const SELECTION_READY: &str = "translator-selection-ready";
/// Cambio de estado del worker `mt` (payload: [`WorkerInfo`]).
pub const WORKER_STATUS: &str = "translator-worker-status";

/// Máximo de caracteres por traducción.
pub const MAX_INPUT_CHARS: usize = 20_000;
/// Máximo de entradas de historial devueltas a la UI.
const MAX_HISTORY_PAGE: usize = 1000;
/// Debounce de la escritura del tamaño de la ventana.
const SIZE_PERSIST_DEBOUNCE: Duration = Duration::from_millis(600);
/// Timeouts de «Probar motor».
const TEST_ONLINE_TIMEOUT: Duration = Duration::from_secs(10);
const TEST_OFFLINE_TIMEOUT: Duration = Duration::from_secs(120);
/// Margen alrededor del caret/ventana de origen y del borde del área de trabajo (lógicos).
const PLACE_MARGIN: f64 = 8.0;
/// Tras una captura, las pulsaciones del atajo se ignoran durante este tiempo (autorrepetición al
/// mantener el atajo, dobles pulsaciones): si no, la segunda capturaría la propia ventana del traductor.
const CAPTURE_COOLDOWN: Duration = Duration::from_millis(600);
/// Aviso propio: hay motor online configurado pero sin clave (`onlineNoKey:<motor>`).
const ONLINE_NO_KEY: &str = "onlineNoKey";

// ---------------------------------------------------------------------------------------------
// Generación compuesta
// ---------------------------------------------------------------------------------------------

/// `época << 32 | generación de la cadena` (seguro en JS mientras la época < 2^21).
pub fn compose_generation(epoch: u64, generation: u64) -> u64 {
    (epoch << 32) | (generation & 0xFFFF_FFFF)
}

pub fn split_generation(composite: u64) -> (u64, u64) {
    (composite >> 32, composite & 0xFFFF_FFFF)
}

// ---------------------------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------------------------

struct ChainSlot {
    epoch: u64,
    chain: Arc<EngineChain>,
    /// Motor online configurado que no se pudo usar por falta de clave (o clave/URL inválida).
    missing_primary: Option<EngineId>,
}

/// Estado del traductor (gestionado por Tauri; se crea en `setup`).
pub struct TranslatorState {
    worker: WorkerHandle,
    offline: Arc<OfflineEngine>,
    slot: RwLock<ChainSlot>,
    rebuild_seq: AtomicU64,
    history: Arc<History>,
    capturing: AtomicBool,
    capture_done_at: Mutex<Option<Instant>>,
    pending_selection: Mutex<Option<SelectionPayload>>,
    size: Mutex<SizeMemory>,
    preloading: AtomicBool,
}

impl TranslatorState {
    pub fn new(worker: WorkerHandle, history: History, cfg: &TranslatorSettings) -> Self {
        let offline = Arc::new(OfflineEngine::new(worker.clone()));
        let chain = EngineChain::new(offline.clone()).with_protector(TermProtector::new(&cfg.protected_terms));
        Self {
            worker,
            offline,
            slot: RwLock::new(ChainSlot {
                epoch: 1,
                chain: Arc::new(chain),
                missing_primary: None,
            }),
            rebuild_seq: AtomicU64::new(0),
            history: Arc::new(history),
            capturing: AtomicBool::new(false),
            capture_done_at: Mutex::new(None),
            pending_selection: Mutex::new(None),
            size: Mutex::new(SizeMemory::new((cfg.window_width, cfg.window_height))),
            preloading: AtomicBool::new(false),
        }
    }

    pub fn worker(&self) -> &WorkerHandle {
        &self.worker
    }

    fn current(&self) -> (u64, Arc<EngineChain>, Option<EngineId>) {
        let s = self.slot.read().unwrap_or_else(|e| e.into_inner());
        (s.epoch, s.chain.clone(), s.missing_primary)
    }

    /// Último tamaño conocido de la ventana (puede no estar aún en disco).
    pub fn effective_size(&self) -> (u32, u32) {
        self.size.lock().unwrap_or_else(|e| e.into_inner()).effective()
    }
}

/// Crea y registra el estado del traductor y el reenvío del estado del worker a la UI.
pub fn init(app: &AppHandle) {
    let cfg = app.state::<AppState>().store.get().translator;
    let spec = offline::worker_spec(crate::system::resource_dir(app));
    tracing::info!(exe = %spec.exe.display(), resources = %spec.resources_dir.display(), "worker mt configurado");
    let worker = WorkerHandle::new(spec);
    let history = History::new(&app.state::<AppState>().paths, cfg.history_size);
    app.manage(TranslatorState::new(worker.clone(), history, &cfg));
    if cfg.online_engine != OnlineEngine::None {
        rebuild_chain(app);
    }
    let app = app.clone();
    let mut rx = worker.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            let st = rx.borrow_and_update().clone();
            tracing::debug!(status = ?st, "estado del worker mt");
            if let Some(info) = worker_info(&app) {
                let _ = app.emit(WORKER_STATUS, &info);
            }
            if rx.changed().await.is_err() {
                break;
            }
        }
    });
}

/// Apaga el worker (al salir de la app). Acotado a 3 s.
pub fn shutdown(app: &AppHandle) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    let worker = state.worker.clone();
    tauri::async_runtime::block_on(async move {
        if tokio::time::timeout(Duration::from_secs(3), worker.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("el worker mt no se cerró a tiempo");
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Cadena de motores
// ---------------------------------------------------------------------------------------------

fn engine_for(online: OnlineEngine) -> Option<EngineId> {
    match online {
        OnlineEngine::None => None,
        OnlineEngine::Deepl => Some(EngineId::Deepl),
        OnlineEngine::Azure => Some(EngineId::Azure),
    }
}

/// URL base de pruebas (solo debug): `AC_DEBUG_DEEPL_URL` / `AC_DEBUG_AZURE_URL`, p. ej. un servidor
/// simulado en `http://127.0.0.1:<puerto>` (`ac_translate` solo acepta `http://` hacia loopback).
#[cfg(debug_assertions)]
fn debug_base_url(engine: EngineId) -> Option<String> {
    let var = match engine {
        EngineId::Deepl => "AC_DEBUG_DEEPL_URL",
        EngineId::Azure => "AC_DEBUG_AZURE_URL",
        EngineId::Offline => return None,
    };
    std::env::var(var).ok().filter(|v| !v.trim().is_empty())
}

/// Construye el motor online con su clave.
fn make_online(engine: EngineId, key: String, region: &str) -> Result<Arc<dyn TranslateEngine>, TranslateError> {
    #[cfg(debug_assertions)]
    if let Some(url) = debug_base_url(engine) {
        tracing::warn!(%engine, %url, "motor online con URL de depuración");
        return match engine {
            EngineId::Deepl => Ok(Arc::new(DeepLEngine::with_base_url(key, url)?)),
            EngineId::Azure => Ok(Arc::new(AzureEngine::with_base_url(key, region, url)?)),
            EngineId::Offline => Err(TranslateError::Internal("el motor offline no usa clave".into())),
        };
    }
    match engine {
        EngineId::Deepl => Ok(Arc::new(DeepLEngine::new(key)?)),
        EngineId::Azure => Ok(Arc::new(AzureEngine::new(key, region)?)),
        EngineId::Offline => Err(TranslateError::Internal("el motor offline no usa clave".into())),
    }
}

/// Construye la cadena (bloqueante: lee el Administrador de credenciales).
fn build_chain(cfg: &TranslatorSettings, offline: Arc<OfflineEngine>) -> (EngineChain, Option<EngineId>) {
    let mut missing = None;
    let primary = engine_for(cfg.online_engine).and_then(|engine| match secrets::get_key(engine) {
        None => {
            missing = Some(engine);
            None
        }
        Some(key) => match make_online(engine, key, &cfg.azure_region) {
            Ok(e) => Some(e),
            Err(e) => {
                tracing::warn!(%engine, error = e.code(), "no se pudo crear el motor online");
                missing = Some(engine);
                None
            }
        },
    });
    let chain = EngineChain::new(offline)
        .with_primary(primary)
        .with_protector(TermProtector::new(&cfg.protected_terms));
    (chain, missing)
}

/// Cadena solo-offline (no lee el Administrador de credenciales: barata y síncrona).
fn offline_only_chain(cfg: &TranslatorSettings, offline: Arc<OfflineEngine>) -> EngineChain {
    EngineChain::new(offline).with_protector(TermProtector::new(&cfg.protected_terms))
}

impl TranslatorState {
    /// Instala `chain` (nueva época) y **retira** la anterior: lo que tuviera en vuelo se cancela y toda
    /// petición que aún la tenga en la mano recibe `Cancelled` sin llegar a ningún motor (la UI reintenta
    /// una vez y cae en la nueva).
    fn install_chain(&self, chain: EngineChain, missing: Option<EngineId>) {
        let old = {
            let mut s = self.slot.write().unwrap_or_else(|e| e.into_inner());
            s.epoch += 1;
            s.missing_primary = missing;
            std::mem::replace(&mut s.chain, Arc::new(chain))
        };
        old.retire();
    }

    /// Cancela cualquier reconstrucción en curso (no se instalará) e instala ya la cadena solo-offline.
    fn install_offline_only(&self, cfg: &TranslatorSettings) {
        self.rebuild_seq.fetch_add(1, Ordering::SeqCst);
        self.install_chain(offline_only_chain(cfg, self.offline.clone()), None);
        tracing::info!("cadena del traductor: solo offline");
    }
}

/// Reconstruye la cadena con la configuración guardada y **espera** a instalarla. Si llegan varias
/// reconstrucciones seguidas, solo se instala la última.
pub async fn rebuild_chain_now(app: &AppHandle) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    let seq = state.rebuild_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let cfg = app.state::<AppState>().store.get().translator;
    let offline = state.offline.clone();
    let Ok((chain, missing)) = tauri::async_runtime::spawn_blocking(move || build_chain(&cfg, offline)).await else {
        tracing::error!("no se pudo reconstruir la cadena del traductor");
        return;
    };
    if state.rebuild_seq.load(Ordering::SeqCst) != seq {
        return; // hay una reconstrucción más nueva en curso
    }
    let primary = chain.primary_id();
    state.install_chain(chain, missing);
    tracing::info!(primary = ?primary, missing = ?missing, "cadena del traductor reconstruida");
}

/// Como [`rebuild_chain_now`], en segundo plano (desde código síncrono).
pub fn rebuild_chain(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { rebuild_chain_now(&app).await });
}

/// `true` si el motor online cambió (desactivado o sustituido por otro): hasta tener la cadena nueva se
/// traduce solo offline, nunca con el motor anterior.
fn needs_interim_offline_chain(previous: &TranslatorSettings, saved: &TranslatorSettings) -> bool {
    previous.online_engine != saved.online_engine
}

/// Aplica una configuración recién guardada (desde `save_settings`).
pub fn apply_settings(app: &AppHandle, previous: &TranslatorSettings, saved: &TranslatorSettings) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    if let Ok(mut size) = state.size.lock() {
        size.sync_persisted((saved.window_width, saved.window_height));
    }
    if previous.history_size != saved.history_size {
        let history = state.history.clone();
        let cap = saved.history_size;
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = history.set_capacity(cap) {
                tracing::warn!(error = %format!("{e:#}"), "no se pudo ajustar el historial");
            }
        });
    }
    if previous.online_engine != saved.online_engine
        || previous.azure_region != saved.azure_region
        || previous.protected_terms != saved.protected_terms
    {
        if needs_interim_offline_chain(previous, saved) {
            // Síncrono, antes de que `save_settings` responda: ninguna petición posterior llega al motor
            // online anterior (desactivado o sustituido) mientras se lee la clave del nuevo.
            state.install_offline_only(saved);
        }
        if saved.online_engine != OnlineEngine::None {
            rebuild_chain(app);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Errores para la UI
// ---------------------------------------------------------------------------------------------

/// Clase de error que la UI traduce (banner con «Reintentar»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureKind {
    Cancelled,
    /// Sin conexión.
    Offline,
    Timeout,
    RateLimited,
    Quota,
    /// Clave inválida.
    Auth,
    /// Motor/modelo offline no disponible.
    OfflineUnavailable,
    /// Worker offline deshabilitado (demasiadas caídas o exe ausente): hace falta «Reiniciar motor».
    WorkerDisabled,
    /// Fallo del proceso worker (caída, E/S…).
    Worker,
    /// Servicio online no disponible (5xx).
    ServiceUnavailable,
    BadResponse,
    /// Motor online sin clave guardada («Probar»).
    NoKey,
    TooLong,
    Internal,
}

/// Clasifica un error. `online`: el error es de un motor online (no de la cadena con offline).
pub fn classify(e: &TranslateError, online: bool) -> FailureKind {
    match e {
        TranslateError::Cancelled => FailureKind::Cancelled,
        TranslateError::Offline => FailureKind::Offline,
        TranslateError::Timeout => FailureKind::Timeout,
        TranslateError::RateLimited { .. } => FailureKind::RateLimited,
        TranslateError::Quota => FailureKind::Quota,
        TranslateError::Auth => FailureKind::Auth,
        TranslateError::BadResponse(_) => FailureKind::BadResponse,
        TranslateError::Unavailable(_) if online => FailureKind::ServiceUnavailable,
        TranslateError::Unavailable(d) if d.starts_with(DISABLED_PREFIX) => FailureKind::WorkerDisabled,
        TranslateError::Unavailable(d) if d.starts_with(ENGINE_PREFIX) => FailureKind::OfflineUnavailable,
        TranslateError::Unavailable(_) => FailureKind::Worker,
        TranslateError::Internal(_) => FailureKind::Internal,
    }
}

/// Error de `translate` / `translator_test_engine`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateFailure {
    /// Generación a la que corresponde (0 en «Probar motor»).
    pub generation: u64,
    pub kind: FailureKind,
    /// Código de `TranslateError` (`timeout`, `unavailable`…), para diagnóstico.
    pub code: String,
    pub retry_after_s: Option<u64>,
    /// Detalle técnico (nunca contiene el texto del usuario ni claves).
    pub detail: Option<String>,
}

impl TranslateFailure {
    fn from_error(generation: u64, e: &TranslateError, online: bool) -> Self {
        let detail = match e {
            TranslateError::BadResponse(d) | TranslateError::Unavailable(d) | TranslateError::Internal(d) => {
                Some(d.clone())
            }
            _ => None,
        };
        let retry_after_s = match e {
            TranslateError::RateLimited { retry_after_s } => *retry_after_s,
            _ => None,
        };
        Self {
            generation,
            kind: classify(e, online),
            code: e.code().to_string(),
            retry_after_s,
            detail,
        }
    }

    fn simple(generation: u64, kind: FailureKind, detail: Option<String>) -> Self {
        Self {
            generation,
            kind,
            code: format!("{kind:?}"),
            retry_after_s: None,
            detail,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Comandos de traducción
// ---------------------------------------------------------------------------------------------

/// Resultado de `translate`: el de la cadena (con la generación compuesta) más los avisos ya
/// traducidos al idioma de la UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateResult {
    #[serde(flatten)]
    pub outcome: TranslateOutcome,
    pub warning_texts: Vec<String>,
}

fn describe_warning(code: &str, ui: UiLanguage) -> String {
    let mut parts = code.split(':');
    if parts.next() == Some(ONLINE_NO_KEY) {
        let name = match parts.next() {
            Some("deepl") => "DeepL",
            Some("azure") => "Azure Translator",
            Some(other) => other,
            None => "",
        };
        return match ui {
            UiLanguage::Es => format!("No hay una clave válida de {name}; se usó el traductor sin conexión."),
            UiLanguage::En => format!("There is no valid {name} key; the offline translator was used."),
        };
    }
    warnings::describe(code, ui)
}

fn valid_src(s: &str) -> bool {
    matches!(s, "auto" | "es" | "en")
}

/// Reserva la siguiente generación (la UI la guarda como «última petición» antes de traducir).
#[tauri::command]
pub fn translator_next_generation(state: State<'_, TranslatorState>) -> u64 {
    let (epoch, chain, _) = state.current();
    compose_generation(epoch, chain.next_generation())
}

/// Traduce `text`. `generation`: la reservada con `translator_next_generation` (si falta, se asigna
/// aquí). Siempre termina: éxito, error clasificado o `cancelled` (sustituida por otra petición).
#[tauri::command]
pub async fn translate(
    app: AppHandle,
    state: State<'_, TranslatorState>,
    text: String,
    src: String,
    tgt: String,
    generation: Option<u64>,
) -> Result<TranslateResult, TranslateFailure> {
    let (epoch, chain, missing) = state.current();
    let generation = generation.unwrap_or_else(|| compose_generation(epoch, chain.next_generation()));
    let (gen_epoch, chain_gen) = split_generation(generation);
    if gen_epoch != epoch {
        // La cadena se reconstruyó entre la reserva y la petición.
        return Err(TranslateFailure::simple(generation, FailureKind::Cancelled, None));
    }
    let src = src.trim().to_ascii_lowercase();
    let tgt = tgt.trim().to_ascii_lowercase();
    if !valid_src(&src) || Lang::parse(&tgt).is_none() {
        return Err(TranslateFailure::simple(
            generation,
            FailureKind::Internal,
            Some("idioma no válido".into()),
        ));
    }
    if text.chars().count() > MAX_INPUT_CHARS {
        return Err(TranslateFailure::simple(generation, FailureKind::TooLong, None));
    }
    let started = Instant::now();
    let result = chain
        .translate(TranslateRequest {
            text: text.clone(),
            src,
            tgt,
            generation: chain_gen,
        })
        .await;
    match result {
        Ok(mut outcome) => {
            outcome.generation = generation;
            if let Some(engine) = missing.filter(|_| outcome.engine == EngineId::Offline) {
                outcome.warnings.insert(0, format!("{ONLINE_NO_KEY}:{engine}"));
            }
            let ui = app.state::<AppState>().store.get().general.ui_language;
            let warning_texts = outcome.warnings.iter().map(|w| describe_warning(w, ui)).collect();
            tracing::info!(
                engine = %outcome.engine,
                src = %outcome.src,
                tgt = %outcome.tgt,
                chars = text.chars().count(),
                ms = started.elapsed().as_millis() as u64,
                warnings = ?outcome.warnings,
                "traducción completada"
            );
            if !outcome.text.trim().is_empty() {
                let entry = HistoryEntry::now(outcome.src, outcome.tgt, outcome.engine, &text, &outcome.text);
                let history = state.history.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(e) = history.append(&entry) {
                        tracing::warn!(error = %format!("{e:#}"), "no se pudo guardar el historial");
                    }
                });
            }
            Ok(TranslateResult { outcome, warning_texts })
        }
        Err(e) => {
            if e == TranslateError::Cancelled {
                tracing::debug!(generation, "traducción sustituida/cancelada");
            } else {
                tracing::warn!(error = e.code(), detail = %e, "traducción fallida");
            }
            Err(TranslateFailure::from_error(generation, &e, false))
        }
    }
}

/// Cancela la traducción en curso (su resultado nunca se entrega).
#[tauri::command]
pub fn translate_cancel(state: State<'_, TranslatorState>) {
    state.current().1.cancel_in_flight();
}

/// Las `n` traducciones más recientes (la más nueva primero).
#[tauri::command]
pub async fn translator_history(state: State<'_, TranslatorState>, n: usize) -> Result<Vec<HistoryEntry>, String> {
    let history = state.history.clone();
    tauri::async_runtime::spawn_blocking(move || history.load_recent(n.min(MAX_HISTORY_PAGE)))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn translator_history_clear(state: State<'_, TranslatorState>) -> Result<(), String> {
    let history = state.history.clone();
    tauri::async_runtime::spawn_blocking(move || history.clear())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

/// Resultado de «Probar motor».
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineTest {
    pub engine: EngineId,
    pub elapsed_ms: u64,
    pub sample: String,
}

/// Prueba un motor con una frase corta (es→en). Los online usan la clave guardada; `region` permite
/// probar la región de Azure aún no guardada.
#[tauri::command]
pub async fn translator_test_engine(
    app: AppHandle,
    state: State<'_, TranslatorState>,
    engine: EngineId,
    region: Option<String>,
) -> Result<EngineTest, TranslateFailure> {
    let engine_obj: Arc<dyn TranslateEngine> = if engine == EngineId::Offline {
        // «Probar motor offline» es una acción explícita del usuario: rearma un worker deshabilitado.
        reset_worker_if_disabled(&state.worker);
        state.offline.clone()
    } else {
        let key = tauri::async_runtime::spawn_blocking(move || secrets::try_get_key(engine))
            .await
            .map_err(|e| TranslateFailure::simple(0, FailureKind::Internal, Some(e.to_string())))?
            .map_err(|e| TranslateFailure::simple(0, FailureKind::Internal, Some(e.to_string())))?;
        let Some(key) = key else {
            return Err(TranslateFailure::simple(0, FailureKind::NoKey, None));
        };
        let region = region
            .map(|r| r.trim().to_string())
            .unwrap_or_else(|| app.state::<AppState>().store.get().translator.azure_region);
        make_online(engine, key, &region).map_err(|e| TranslateFailure::from_error(0, &e, true))?
    };
    let batch = SegmentBatch {
        src: Lang::Es,
        tgt: Lang::En,
        segments: vec!["Buenos días, el buque llega mañana.".into()],
    };
    let timeout = if engine.is_online() {
        TEST_ONLINE_TIMEOUT
    } else {
        TEST_OFFLINE_TIMEOUT
    };
    let token = CancellationToken::new();
    let started = Instant::now();
    let r = tokio::time::timeout(timeout, engine_obj.translate(&batch, token.clone())).await;
    let r = match r {
        Ok(r) => r,
        Err(_) => {
            token.cancel();
            Err(TranslateError::Timeout)
        }
    };
    match r {
        Ok(v) => {
            tracing::info!(%engine, ms = started.elapsed().as_millis() as u64, "prueba de motor correcta");
            Ok(EngineTest {
                engine,
                elapsed_ms: started.elapsed().as_millis() as u64,
                sample: v.into_iter().next().unwrap_or_default(),
            })
        }
        Err(e) => {
            tracing::warn!(%engine, error = e.code(), "prueba de motor fallida");
            Err(TranslateFailure::from_error(0, &e, engine.is_online()))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Estado del worker
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsInfo {
    pub es_en: bool,
    pub en_es: bool,
}

/// Estado del worker `mt` para Configuración, Acerca de y la ventana del traductor.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerInfo {
    pub status: WorkerStatus,
    pub pid: Option<u32>,
    pub exe: String,
    pub exe_found: bool,
    pub resources_dir: String,
    pub models: ModelsInfo,
}

pub fn worker_info(app: &AppHandle) -> Option<WorkerInfo> {
    let state = app.try_state::<TranslatorState>()?;
    let spec = state.worker.spec();
    let res = &spec.resources_dir;
    Some(WorkerInfo {
        status: state.worker.status(),
        pid: state.worker.pid(),
        exe: spec.exe.display().to_string(),
        exe_found: spec.exe.is_file(),
        resources_dir: res.display().to_string(),
        models: ModelsInfo {
            es_en: offline::model_installed(res, "es", "en"),
            en_es: offline::model_installed(res, "en", "es"),
        },
    })
}

/// Rearma el circuit breaker si el worker está deshabilitado. Devuelve `true` si lo rearmó.
fn reset_worker_if_disabled(worker: &WorkerHandle) -> bool {
    if let WorkerStatus::Disabled(reason) = worker.status() {
        tracing::info!(%reason, "se rearma el worker mt deshabilitado (acción del usuario)");
        worker.reset();
        true
    } else {
        false
    }
}

/// «Reiniciar motor offline»: rearma el worker (circuit breaker y comprobación del exe); la próxima
/// traducción lo vuelve a lanzar. Devuelve el estado nuevo.
#[tauri::command]
pub async fn translator_worker_reset(app: AppHandle, state: State<'_, TranslatorState>) -> Result<WorkerInfo, String> {
    reset_worker_if_disabled(&state.worker);
    translator_worker_status(app).await
}

#[tauri::command]
pub async fn translator_worker_status(app: AppHandle) -> Result<WorkerInfo, String> {
    tauri::async_runtime::spawn_blocking(move || worker_info(&app))
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "traductor no inicializado".to_string())
}

/// Línea de diagnóstico (Acerca de → «Copiar diagnóstico»).
pub fn diagnostics_line(app: &AppHandle) -> String {
    match worker_info(app) {
        None => "Worker mt: no inicializado".into(),
        Some(i) => format!(
            "Worker mt: {:?} · pid {} · exe {} [{}] · recursos {} · modelos es-en={} en-es={}",
            i.status,
            i.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
            i.exe,
            if i.exe_found { "ok" } else { "NO encontrado" },
            i.resources_dir,
            i.models.es_en,
            i.models.en_es
        ),
    }
}

/// Precarga el modelo del par por defecto (sin bloquear; una sola precarga a la vez).
fn preload(app: &AppHandle) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    if matches!(state.worker.status(), WorkerStatus::Disabled(_)) || state.preloading.swap(true, Ordering::SeqCst) {
        return;
    }
    let cfg = app.state::<AppState>().store.get().translator;
    let tgt = Lang::parse(&cfg.target_lang).unwrap_or(Lang::En);
    let src = Lang::parse(&cfg.source_lang)
        .filter(|s| *s != tgt)
        .unwrap_or(tgt.other());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<TranslatorState>();
        let started = Instant::now();
        let r = state
            .worker
            .request(json!({"cmd": "mt_load", "src": src.code(), "tgt": tgt.code()}))
            .await;
        match r {
            Ok(_) => {
                tracing::info!(pair = %format!("{src}-{tgt}"), ms = started.elapsed().as_millis() as u64, "modelo mt precargado")
            }
            Err(e) => tracing::warn!(pair = %format!("{src}-{tgt}"), error = %e, "no se pudo precargar el modelo mt"),
        }
        state.preloading.store(false, Ordering::SeqCst);
    });
}

// ---------------------------------------------------------------------------------------------
// Ventana: mostrar, ocultar, tamaño
// ---------------------------------------------------------------------------------------------

/// Muestra y enfoca la ventana del traductor, avisa a la UI y precarga el modelo.
pub fn show(app: &AppHandle) {
    let w = match windows::get_or_create(app, WindowKind::Translator) {
        Ok(w) => w,
        Err(e) => {
            tracing::error!(error = %e, "no se pudo crear la ventana del traductor");
            return;
        }
    };
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    let _ = app.emit_to(WindowKind::Translator.label(), TRANSLATOR_SHOWN, ());
    preload(app);
}

/// Atajo «Abrir el traductor»: oculta si está visible y enfocada; si no, la muestra al frente.
pub fn toggle(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(WindowKind::Translator.label())
        && w.is_visible().unwrap_or(false)
        && w.is_focused().unwrap_or(false)
    {
        hide(app, &w);
        return;
    }
    show(app);
}

/// Oculta la ventana guardando antes su tamaño (si cambió) y avisa a la UI para que cancele la
/// traducción en curso (un resultado tardío no debe copiarse al portapapeles con la ventana oculta).
pub fn hide(app: &AppHandle, w: &WebviewWindow) {
    if let (Ok(inner), Ok(scale)) = (w.inner_size(), w.scale_factor()) {
        remember_size(app, inner, scale);
    }
    let _ = w.hide();
    notify_hidden(app);
}

/// Avisa a la UI del traductor de que su ventana se ocultó ([`TRANSLATOR_HIDDEN`]).
pub fn notify_hidden(app: &AppHandle) {
    let _ = app.emit_to(WindowKind::Translator.label(), TRANSLATOR_HIDDEN, ());
}

fn logical_size(size: PhysicalSize<u32>, scale: f64) -> (u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    clamp_size(size.width as f64 / scale, size.height as f64 / scale)
}

/// Registra el tamaño actual y programa su guardado con debounce si cambió.
pub fn remember_size(app: &AppHandle, inner: PhysicalSize<u32>, scale: f64) {
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    let generation = {
        let Ok(mut mem) = state.size.lock() else { return };
        mem.observe(logical_size(inner, scale));
        mem.schedule()
    };
    let Some(generation) = generation else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(SIZE_PERSIST_DEBOUNCE).await;
        persist_size(&app, generation);
    });
}

fn persist_size(app: &AppHandle, generation: u64) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    let Some((w, h)) = state.size.lock().ok().and_then(|mut m| m.commit(generation)) else {
        return;
    };
    match app.state::<AppState>().store.update(|s| {
        s.translator.window_width = w;
        s.translator.window_height = h;
    }) {
        Ok(saved) => {
            tracing::debug!(w, h, "tamaño del traductor guardado");
            let _ = app.emit(crate::commands::SETTINGS_CHANGED, &saved);
        }
        Err(e) => tracing::warn!(error = %format!("{e:#}"), "no se pudo guardar el tamaño del traductor"),
    }
}

/// Guarda ya el tamaño pendiente (al salir de la app).
pub fn flush_size(app: &AppHandle) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    if let Some(w) = app.get_webview_window(WindowKind::Translator.label())
        && w.is_visible().unwrap_or(false)
        && let (Ok(inner), Ok(scale)) = (w.inner_size(), w.scale_factor())
        && inner.width > 0
        && let Ok(mut mem) = state.size.lock()
    {
        mem.observe(logical_size(inner, scale));
    }
    let generation = state.size.lock().ok().and_then(|mut m| m.schedule());
    if let Some(generation) = generation {
        persist_size(app, generation);
    }
}

// ---------------------------------------------------------------------------------------------
// Traducir la selección
// ---------------------------------------------------------------------------------------------

/// Captura pendiente de entregar a la UI.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SelectionPayload {
    Captured {
        text: String,
        method: Method,
        source_process: Option<String>,
    },
    Failed {
        error: SelectionError,
    },
}

/// Suelta la bandera «captura en curso» aunque la tarea termine de forma inesperada.
struct CaptureGuard(AppHandle);

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        if let Some(state) = self.0.try_state::<TranslatorState>() {
            if let Ok(mut t) = state.capture_done_at.lock() {
                *t = Some(Instant::now());
            }
            state.capturing.store(false, Ordering::SeqCst);
        }
    }
}

/// Atajo «Traducir la selección»: captura (hilo de bloqueo) **antes** de mostrar ninguna ventana
/// propia, coloca el traductor junto al origen y deja la captura para la UI. Las pulsaciones
/// repetidas mientras hay una captura en curso (o justo después, [`CAPTURE_COOLDOWN`]) se ignoran.
pub fn translate_selection(app: &AppHandle) {
    let Some(state) = app.try_state::<TranslatorState>() else {
        return;
    };
    if state.capturing.swap(true, Ordering::SeqCst) {
        tracing::info!("captura de la selección en curso: pulsación ignorada");
        return;
    }
    let done_at = state.capture_done_at.lock().ok().and_then(|t| *t);
    if in_cooldown(done_at, Instant::now()) {
        state.capturing.store(false, Ordering::SeqCst);
        tracing::info!("captura de la selección recién terminada: pulsación ignorada");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _guard = CaptureGuard(app.clone());
        let started = Instant::now();
        let joined = tauri::async_runtime::spawn_blocking(|| {
            let rect = ac_selection::foreground_window_rect();
            let captured = ac_selection::capture_selection(&CaptureOptions::default());
            (rect, captured)
        })
        .await;
        let (rect, captured) =
            joined.unwrap_or_else(|e| (None, Err(SelectionError::Internal(format!("hilo de captura: {e}")))));
        let payload = match captured {
            Ok(c) => {
                tracing::info!(
                    method = ?c.method,
                    source = c.source_process.as_deref().unwrap_or("?"),
                    chars = c.text.chars().count(),
                    ms = started.elapsed().as_millis() as u64,
                    "selección capturada"
                );
                SelectionPayload::Captured {
                    text: c.text,
                    method: c.method,
                    source_process: c.source_process,
                }
            }
            Err(error) => {
                tracing::info!(error = %error, ms = started.elapsed().as_millis() as u64, "no se pudo capturar la selección");
                SelectionPayload::Failed { error }
            }
        };
        if let Some(state) = app.try_state::<TranslatorState>()
            && let Ok(mut p) = state.pending_selection.lock()
        {
            *p = Some(payload);
        }
        if let Some(r) = rect {
            position_near(&app, r);
        }
        show(&app);
        let _ = app.emit_to(WindowKind::Translator.label(), SELECTION_READY, ());
    });
}

/// `true` si la última captura terminó hace menos de [`CAPTURE_COOLDOWN`].
fn in_cooldown(done_at: Option<Instant>, now: Instant) -> bool {
    done_at.is_some_and(|t| now.saturating_duration_since(t) < CAPTURE_COOLDOWN)
}

/// La UI recoge (y consume) la captura pendiente, si la hay.
#[tauri::command]
pub fn translator_take_selection(state: State<'_, TranslatorState>) -> Option<SelectionPayload> {
    state.pending_selection.lock().ok().and_then(|mut p| p.take())
}

/// Área en píxeles físicos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Posición (física) de una ventana de tamaño `size` junto a `target`, dentro de `work`:
/// bajo el caret (o encima si no cabe), o centrada sobre la ventana de origen.
pub fn place_near(target: Rect, work: Area, size: (i32, i32), margin: i32) -> (i32, i32) {
    let (w, h) = size;
    let (x, y) = if target.is_caret {
        let below = target.y + target.height + margin;
        let y = if below + h <= work.y + work.h {
            below
        } else {
            target.y - h - margin
        };
        (target.x, y)
    } else {
        (target.x + (target.width - w) / 2, target.y + (target.height - h) / 2)
    };
    let clamp = |v: i32, start: i32, len: i32, size: i32| {
        let lo = start + margin;
        let hi = (start + len - size - margin).max(lo);
        v.clamp(lo, hi)
    };
    (clamp(x, work.x, work.w, w), clamp(y, work.y, work.h, h))
}

fn position_near(app: &AppHandle, target: Rect) {
    let Ok(w) = windows::get_or_create(app, WindowKind::Translator) else {
        return;
    };
    let (cx, cy) = (
        target.x as f64 + target.width as f64 / 2.0,
        target.y as f64 + target.height as f64 / 2.0,
    );
    let monitor = app
        .monitor_from_point(cx, cy)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(m) = monitor else { return };
    let wa = *m.work_area();
    let scale = m.scale_factor();
    let work = Area {
        x: wa.position.x,
        y: wa.position.y,
        w: wa.size.width as i32,
        h: wa.size.height as i32,
    };
    let (lw, lh) = app
        .try_state::<TranslatorState>()
        .map(|s| s.effective_size())
        .unwrap_or((560, 440));
    // Primero al monitor destino (Windows reescala si cambia el DPI), luego el tamaño, luego la posición.
    let _ = w.set_position(PhysicalPosition::new(work.x, work.y));
    let _ = w.set_size(LogicalSize::new(lw as f64, lh as f64));
    let size = ((lw as f64 * scale).round() as i32, (lh as f64 * scale).round() as i32);
    let margin = (PLACE_MARGIN * scale).round() as i32;
    let (x, y) = place_near(target, work, size, margin);
    let _ = w.set_position(PhysicalPosition::new(x, y));
}

// ---------------------------------------------------------------------------------------------
// Claves de los motores online
// ---------------------------------------------------------------------------------------------

/// Qué motores online tienen clave guardada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyStatus {
    pub deepl: bool,
    pub azure: bool,
}

fn online(engine: EngineId) -> Result<EngineId, SecretError> {
    match engine {
        EngineId::Deepl | EngineId::Azure => Ok(engine),
        EngineId::Offline => Err(SecretError::NoKeyForEngine),
    }
}

/// Estado de las claves (sin revelarlas).
#[tauri::command]
pub async fn translator_key_status() -> KeyStatus {
    tauri::async_runtime::spawn_blocking(|| KeyStatus {
        deepl: secrets::has_key(EngineId::Deepl),
        azure: secrets::has_key(EngineId::Azure),
    })
    .await
    .unwrap_or(KeyStatus {
        deepl: false,
        azure: false,
    })
}

/// Guarda (o reemplaza) la clave de `engine` (`deepl` | `azure`) y reconstruye la cadena.
#[tauri::command]
pub async fn translator_set_key(app: AppHandle, engine: EngineId, key: String) -> Result<KeyStatus, SecretError> {
    let engine = online(engine)?;
    tauri::async_runtime::spawn_blocking(move || secrets::set_key(engine, &key))
        .await
        .map_err(|e| SecretError::Store(e.to_string()))??;
    tracing::info!(%engine, "clave del motor online guardada");
    rebuild_chain_now(&app).await;
    Ok(translator_key_status().await)
}

/// Borra la clave de `engine` (no es error si no había) y reconstruye la cadena.
#[tauri::command]
pub async fn translator_clear_key(app: AppHandle, engine: EngineId) -> Result<KeyStatus, SecretError> {
    let engine = online(engine)?;
    tauri::async_runtime::spawn_blocking(move || secrets::delete_key(engine))
        .await
        .map_err(|e| SecretError::Store(e.to_string()))??;
    tracing::info!(%engine, "clave del motor online borrada");
    // Se espera a la cadena nueva: al responder, ninguna petición puede usar ya la clave borrada.
    rebuild_chain_now(&app).await;
    Ok(translator_key_status().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_has_no_key() {
        assert_eq!(online(EngineId::Offline), Err(SecretError::NoKeyForEngine));
        assert_eq!(online(EngineId::Deepl), Ok(EngineId::Deepl));
        let j = serde_json::to_value(KeyStatus {
            deepl: true,
            azure: false,
        })
        .unwrap();
        assert_eq!(j, serde_json::json!({"deepl": true, "azure": false}));
    }

    #[test]
    fn composite_generation_is_monotonic_across_epochs() {
        let a = compose_generation(1, 57);
        let b = compose_generation(2, 1);
        assert!(b > a, "una cadena nueva nunca produce una generación menor");
        assert_eq!(split_generation(a), (1, 57));
        assert_eq!(split_generation(b), (2, 1));
        // Representable sin pérdida en JavaScript (2^53) para épocas razonables.
        assert!(compose_generation(1 << 20, u32::MAX as u64) < (1u64 << 53));
    }

    #[test]
    fn errors_are_classified_for_the_ui() {
        use FailureKind as K;
        assert_eq!(classify(&TranslateError::Offline, false), K::Offline);
        assert_eq!(classify(&TranslateError::Timeout, false), K::Timeout);
        assert_eq!(
            classify(&TranslateError::RateLimited { retry_after_s: None }, true),
            K::RateLimited
        );
        assert_eq!(classify(&TranslateError::Quota, true), K::Quota);
        assert_eq!(classify(&TranslateError::Auth, true), K::Auth);
        assert_eq!(
            classify(&TranslateError::Unavailable("engine:mt_unavailable: x".into()), false),
            K::OfflineUnavailable
        );
        assert_eq!(
            classify(&TranslateError::Unavailable("worker:crashed".into()), false),
            K::Worker
        );
        // Lo que devuelve la cadena tras abortos repetidos: también es un fallo del worker.
        assert_eq!(
            classify(&TranslateError::Unavailable("el motor offline abortó".into()), false),
            K::Worker
        );
        assert_eq!(
            classify(&TranslateError::Unavailable("503".into()), true),
            K::ServiceUnavailable
        );
        assert_eq!(classify(&TranslateError::Cancelled, false), K::Cancelled);
        // Worker deshabilitado (circuit breaker / exe ausente): se ofrece «Reiniciar motor».
        assert_eq!(
            classify(
                &offline::map_worker_error(ac_workerhost::WorkerError::Unavailable("6 caídas".into()), false),
                false
            ),
            K::WorkerDisabled
        );
        assert_eq!(
            serde_json::to_value(K::WorkerDisabled).unwrap(),
            serde_json::json!("workerDisabled")
        );

        let f = TranslateFailure::from_error(7, &TranslateError::RateLimited { retry_after_s: Some(3) }, true);
        let j = serde_json::to_value(&f).unwrap();
        assert_eq!(j["kind"], "rateLimited");
        assert_eq!(j["retryAfterS"], 3);
        assert_eq!(j["generation"], 7);
        assert_eq!(j["code"], "rateLimited");
    }

    #[test]
    fn changing_the_online_engine_switches_to_offline_immediately() {
        let base = TranslatorSettings::default();
        let with = |e: OnlineEngine| TranslatorSettings {
            online_engine: e,
            ..base.clone()
        };
        // Desactivar o cambiar de motor: cadena solo-offline síncrona hasta tener la nueva.
        assert!(needs_interim_offline_chain(
            &with(OnlineEngine::Deepl),
            &with(OnlineEngine::None)
        ));
        assert!(needs_interim_offline_chain(
            &with(OnlineEngine::Deepl),
            &with(OnlineEngine::Azure)
        ));
        assert!(needs_interim_offline_chain(
            &with(OnlineEngine::None),
            &with(OnlineEngine::Deepl)
        ));
        // Mismo motor (p. ej. solo cambian los términos): se mantiene hasta la reconstrucción.
        assert!(!needs_interim_offline_chain(
            &with(OnlineEngine::Deepl),
            &with(OnlineEngine::Deepl)
        ));
    }

    /// Instalar una cadena nueva retira la anterior: una petición que ya la tenía en la mano (obtenida
    /// antes del cambio) recibe `Cancelled` sin llegar al motor online.
    #[tokio::test]
    async fn installing_a_chain_retires_the_previous_one() {
        let spec = ac_workerhost::WorkerSpec::new(
            std::env::temp_dir().join("no-existe-ac-worker.exe"),
            ac_workerhost::Role::Mt,
            std::env::temp_dir(),
        );
        let worker = WorkerHandle::new(spec);
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(dir.path(), 0);
        let cfg = TranslatorSettings::default();
        let state = TranslatorState::new(worker, history, &cfg);
        let online = Arc::new(ac_translate::MockEngine::tagging(EngineId::Deepl));
        state.install_chain(
            EngineChain::new(state.offline.clone()).with_primary(Some(online.clone())),
            None,
        );
        let (epoch, held, _) = state.current();
        let g = held.next_generation();
        state.install_offline_only(&cfg);
        let (epoch2, now, _) = state.current();
        assert!(epoch2 > epoch);
        assert_eq!(now.primary_id(), None);
        let r = held
            .translate(TranslateRequest {
                text: "Hola.".into(),
                src: "es".into(),
                tgt: "en".into(),
                generation: g,
            })
            .await;
        assert_eq!(r.unwrap_err(), TranslateError::Cancelled);
        assert_eq!(online.calls(), 0, "el texto no debe llegar al motor online retirado");
    }

    #[test]
    fn warnings_are_described_in_both_languages() {
        assert!(describe_warning("onlineNoKey:deepl", UiLanguage::Es).contains("DeepL"));
        assert!(describe_warning("onlineNoKey:azure", UiLanguage::En).starts_with("There is no valid Azure"));
        assert!(describe_warning("placeholderLost:1", UiLanguage::Es).contains("1 término"));
    }

    #[test]
    fn selection_payload_shape() {
        let p = SelectionPayload::Captured {
            text: "hola".into(),
            method: Method::Uia,
            source_process: Some("notepad.exe".into()),
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({"kind": "captured", "text": "hola", "method": "uia", "sourceProcess": "notepad.exe"})
        );
        let p = SelectionPayload::Failed {
            error: SelectionError::ElevatedTarget,
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({"kind": "failed", "error": {"kind": "elevatedTarget"}})
        );
    }

    #[test]
    fn repeated_presses_right_after_a_capture_are_ignored() {
        let t = Instant::now();
        assert!(!in_cooldown(None, t));
        assert!(in_cooldown(Some(t), t + Duration::from_millis(100)));
        assert!(!in_cooldown(Some(t), t + CAPTURE_COOLDOWN));
    }

    fn rect(x: i32, y: i32, width: i32, height: i32, is_caret: bool) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
            is_caret,
        }
    }

    #[test]
    fn placement_stays_inside_the_work_area() {
        let work = Area {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        // Bajo el caret.
        assert_eq!(place_near(rect(300, 200, 2, 20, true), work, (560, 440), 8), (300, 228));
        // Caret cerca del borde inferior: encima.
        assert_eq!(place_near(rect(300, 900, 2, 20, true), work, (560, 440), 8), (300, 452));
        // Caret cerca del borde derecho: se recoloca dentro.
        assert_eq!(
            place_near(rect(1900, 200, 2, 20, true), work, (560, 440), 8),
            (1352, 228)
        );
        // Ventana: centrada sobre ella.
        assert_eq!(
            place_near(rect(100, 100, 1000, 800, false), work, (560, 440), 8),
            (320, 280)
        );
        // Ventana que sobresale por la izquierda/arriba (maximizada con borde negativo).
        assert_eq!(
            place_near(rect(-2000, -8, 100, 100, false), work, (560, 440), 8),
            (8, 8)
        );
        // Segundo monitor a la derecha con origen desplazado.
        let work2 = Area {
            x: 1920,
            y: 0,
            w: 1280,
            h: 1000,
        };
        assert_eq!(
            place_near(rect(3150, 990, 2, 18, true), work2, (840, 660), 12),
            (2348, 318)
        );
        // Área más pequeña que la ventana: esquina superior izquierda con margen.
        let tiny = Area {
            x: 0,
            y: 0,
            w: 400,
            h: 300,
        };
        assert_eq!(place_near(rect(10, 10, 5, 5, true), tiny, (560, 440), 8), (8, 8));
    }
}
