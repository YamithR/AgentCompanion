//! Motor de traducción **offline** sobre el worker `ac-worker --role mt` y resolución del sidecar.
//!
//! - [`OfflineEngine`] implementa `ac_translate::TranslateEngine` con `translate_batch`. Cancelar usa
//!   `WorkerHandle::request_until`: el proceso (serie y compartido entre generaciones) solo se mata si la
//!   petición cancelada es la única en curso; nunca `cancel_all`.
//! - Los errores del worker se traducen a `TranslateError`; los `Unavailable` llevan un prefijo estable
//!   (`engine:` = motor/modelo no disponible, `disabled:` = worker deshabilitado por el circuit breaker o
//!   por faltar el exe, `worker:` = fallo del proceso) que [`crate::translator`]
//!   usa para clasificar el aviso de la UI.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ac_translate::{EngineId, SegmentBatch, TranslateEngine, TranslateError};
use ac_workerhost::{Role, WorkerError, WorkerHandle, WorkerSpec};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Nombre del sidecar instalado junto a `agentcompanion.exe`.
pub const SIDECAR_EXE: &str = "ac-worker.exe";
/// Sidecar de desarrollo que genera `cargo xtask build-worker` (con la feature `mt-ct2`).
pub const DEV_SIDECAR: &str = "ac-worker-x86_64-pc-windows-msvc.exe";
/// Timeout de cada `translate_batch` (incluye cargar el modelo la primera vez). Menor que la
/// salvaguarda offline de la cadena (120 s) para que el error sea el del worker (`Timeout`).
pub const BATCH_TIMEOUT: Duration = Duration::from_secs(90);
/// Segmentos por petición (el worker acepta hasta 4096; lotes menores acotan cada respuesta).
const MAX_SEGMENTS_PER_REQUEST: usize = 512;
/// Prefijo de `TranslateError::Unavailable` cuando el motor/modelo offline no está disponible.
pub const ENGINE_PREFIX: &str = "engine:";
/// Prefijo de `TranslateError::Unavailable` cuando el worker está deshabilitado (`WorkerStatus::Disabled`:
/// exe ausente o demasiadas caídas): no se relanza hasta `WorkerHandle::reset`.
pub const DISABLED_PREFIX: &str = "disabled:";
/// Prefijo de `TranslateError::Unavailable` cuando falla el proceso worker.
pub const WORKER_PREFIX: &str = "worker:";

/// Especificación del worker `mt`.
///
/// - Instalado: `ac-worker.exe` junto al ejecutable y `--resources` = carpeta de recursos de Tauri
///   (DLL y `models\` junto al exe).
/// - Solo en compilaciones debug: si existen `src-tauri/binaries/ac-worker-x86_64-pc-windows-msvc.exe`
///   y `vendor/`, se usan esos. En `target/debug` el `ac-worker.exe` puede ser el de `cargo build`
///   (sin CTranslate2), que respondería `mt_unavailable`.
pub fn worker_spec(resource_dir: Option<PathBuf>) -> WorkerSpec {
    let (exe, resources) = resolve_worker(resource_dir);
    let mut spec = WorkerSpec::new(exe, Role::Mt, resources);
    spec.request_timeout = BATCH_TIMEOUT;
    spec
}

/// Especificación del worker `ocr` (texto nativo de PDF con pdfium) para el convertidor. Mismo
/// ejecutable y resolución que [`worker_spec`]; el proceso no arranca hasta la primera petición.
pub fn ocr_worker_spec(resource_dir: Option<PathBuf>) -> WorkerSpec {
    let (exe, resources) = resolve_worker(resource_dir);
    WorkerSpec::new(exe, Role::Ocr, resources)
}

fn resolve_worker(resource_dir: Option<PathBuf>) -> (PathBuf, PathBuf) {
    #[cfg(debug_assertions)]
    if let Some(dev) = dev_worker() {
        return dev;
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let resources = resource_dir.unwrap_or_else(|| exe_dir.clone());
    (exe_dir.join(SIDECAR_EXE), resources)
}

#[cfg(debug_assertions)]
fn dev_worker() -> Option<(PathBuf, PathBuf)> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let exe = manifest.join("binaries").join(DEV_SIDECAR);
    let vendor = manifest.ancestors().nth(3)?.join("vendor");
    (exe.is_file() && vendor.is_dir()).then_some((exe, vendor))
}

/// Carpeta del modelo `src-tgt` dentro de los recursos (`models\mt\es-en`).
pub fn model_dir(resources: &Path, src: &str, tgt: &str) -> PathBuf {
    resources.join("models").join("mt").join(format!("{src}-{tgt}"))
}

/// `true` si la carpeta del modelo tiene los archivos de CTranslate2 (no lo carga).
pub fn model_installed(resources: &Path, src: &str, tgt: &str) -> bool {
    let dir = model_dir(resources, src, tgt);
    ["model.bin", "source.spm", "target.spm"]
        .iter()
        .all(|f| dir.join(f).is_file())
}

/// Traduce un error del worker. `cancelled`: el token de esta petición se disparó.
pub fn map_worker_error(e: WorkerError, cancelled: bool) -> TranslateError {
    match e {
        WorkerError::Cancelled if cancelled => TranslateError::Cancelled,
        // Cancelada por otro (cancel_all/shutdown): no es «obsoleta» para esta generación.
        WorkerError::Cancelled => TranslateError::Unavailable(format!("{WORKER_PREFIX}cancelled")),
        WorkerError::Timeout => TranslateError::Timeout,
        WorkerError::Aborted => TranslateError::Unavailable(format!("{WORKER_PREFIX}aborted")),
        WorkerError::Crashed => TranslateError::Unavailable(format!("{WORKER_PREFIX}crashed")),
        WorkerError::Io(m) => TranslateError::Unavailable(format!("{WORKER_PREFIX}io: {m}")),
        WorkerError::Protocol(m) => TranslateError::BadResponse(format!("worker: {m}")),
        // Exe ausente o deshabilitado por el circuit breaker: solo se rearma con `WorkerHandle::reset`.
        WorkerError::Unavailable(m) => TranslateError::Unavailable(format!("{DISABLED_PREFIX}{m}")),
        WorkerError::Remote { code, message } => match code.as_str() {
            "mt_unavailable" | "unsupported_pair" => {
                TranslateError::Unavailable(format!("{ENGINE_PREFIX}{code}: {message}"))
            }
            "bad_request" => TranslateError::Internal(format!("{code}: {message}")),
            _ => TranslateError::Unavailable(format!("{WORKER_PREFIX}{code}: {message}")),
        },
    }
}

/// `{"translations": [..]}` con exactamente `expected` textos.
fn parse_translations(v: &Value, expected: usize) -> Result<Vec<String>, TranslateError> {
    let arr = v
        .get("translations")
        .and_then(Value::as_array)
        .ok_or_else(|| TranslateError::BadResponse("worker: falta 'translations'".into()))?;
    if arr.len() != expected {
        return Err(TranslateError::BadResponse(format!(
            "worker: {} traducciones para {expected} segmentos",
            arr.len()
        )));
    }
    arr.iter()
        .map(|x| {
            x.as_str()
                .map(str::to_string)
                .ok_or_else(|| TranslateError::BadResponse("worker: traducción no textual".into()))
        })
        .collect()
}

/// Motor offline (OPUS-MT en CTranslate2) a través del worker `mt`.
#[derive(Debug, Clone)]
pub struct OfflineEngine {
    worker: WorkerHandle,
}

impl OfflineEngine {
    pub fn new(worker: WorkerHandle) -> Self {
        Self { worker }
    }
}

#[async_trait]
impl TranslateEngine for OfflineEngine {
    fn id(&self) -> EngineId {
        EngineId::Offline
    }

    async fn translate(&self, req: &SegmentBatch, cancel: CancellationToken) -> Result<Vec<String>, TranslateError> {
        let mut out = Vec::with_capacity(req.segments.len());
        for chunk in req.segments.chunks(MAX_SEGMENTS_PER_REQUEST) {
            let cmd = json!({
                "cmd": "translate_batch",
                "segments": chunk,
                "src": req.src.code(),
                "tgt": req.tgt.code(),
            });
            let mut retried = false;
            let v = loop {
                match self
                    .worker
                    .request_until(cmd.clone(), BATCH_TIMEOUT, cancel.cancelled())
                    .await
                {
                    Ok(v) => break v,
                    // Abortada por otra petición (p. ej. el timeout de otra mató el proceso): reintentable.
                    Err(WorkerError::Aborted) if !retried && !cancel.is_cancelled() => {
                        tracing::info!("petición mt abortada por otra; se reintenta una vez");
                        retried = true;
                    }
                    Err(e) => return Err(map_worker_error(e, cancel.is_cancelled())),
                }
            };
            out.extend(parse_translations(&v, chunk.len())?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_errors_are_classified() {
        assert_eq!(
            map_worker_error(WorkerError::Cancelled, true),
            TranslateError::Cancelled
        );
        assert!(matches!(
            map_worker_error(WorkerError::Cancelled, false),
            TranslateError::Unavailable(d) if d.starts_with(WORKER_PREFIX)
        ));
        assert_eq!(map_worker_error(WorkerError::Timeout, false), TranslateError::Timeout);
        assert!(matches!(
            map_worker_error(WorkerError::Crashed, false),
            TranslateError::Unavailable(d) if d == "worker:crashed"
        ));
        assert!(matches!(
            map_worker_error(WorkerError::Unavailable("exe ausente".into()), false),
            TranslateError::Unavailable(d) if d.starts_with(DISABLED_PREFIX)
        ));
        let remote = |code: &str| WorkerError::Remote {
            code: code.into(),
            message: "m".into(),
        };
        assert!(matches!(
            map_worker_error(remote("mt_unavailable"), false),
            TranslateError::Unavailable(d) if d.starts_with("engine:mt_unavailable")
        ));
        assert!(matches!(
            map_worker_error(remote("bad_request"), false),
            TranslateError::Internal(_)
        ));
        assert!(matches!(
            map_worker_error(WorkerError::Protocol("x".into()), false),
            TranslateError::BadResponse(_)
        ));
    }

    #[test]
    fn translations_are_validated() {
        let v = json!({"translations": ["a", "b"], "ms": 3});
        assert_eq!(parse_translations(&v, 2).unwrap(), vec!["a", "b"]);
        assert!(matches!(parse_translations(&v, 3), Err(TranslateError::BadResponse(_))));
        assert!(parse_translations(&json!({"translations": [1]}), 1).is_err());
        assert!(parse_translations(&json!({}), 0).is_err());
    }

    #[test]
    fn model_paths() {
        let d = tempfile::tempdir().unwrap();
        assert!(!model_installed(d.path(), "es", "en"));
        let m = model_dir(d.path(), "es", "en");
        std::fs::create_dir_all(&m).unwrap();
        for f in ["model.bin", "source.spm", "target.spm"] {
            std::fs::write(m.join(f), b"x").unwrap();
        }
        assert!(model_installed(d.path(), "es", "en"));
        assert!(!model_installed(d.path(), "en", "es"));
    }
}
