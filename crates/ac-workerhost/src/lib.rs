//! Supervisor de procesos `ac-worker` (roles `ocr` y `mt`) para la bandeja de AgentCompanion.
//!
//! - **Arranque perezoso**: el proceso se lanza en la primera petición (`CREATE_NO_WINDOW`, stdin/stdout
//!   por tubería, stderr drenado a `tracing`) y se asigna a un **Job Object** con
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (uno por proceso anfitrión): si la bandeja muere, mueren sus workers.
//!   Tras lanzarlo se hace un `ping` de saludo; el estado pasa de `Starting` a `Ready`.
//! - **JSONL**: una tarea escritora (peticiones con `id` creciente) y una lectora que empareja respuestas por
//!   `id`. Las líneas de stdout que no son JSON se registran y se ignoran.
//! - **Caídas**: las peticiones pendientes fallan con [`WorkerError::Crashed`]; el siguiente arranque espera un
//!   *backoff* exponencial (250 ms → 4 s) y, si hay más de N caídas en la ventana, el worker queda
//!   [`WorkerStatus::Disabled`] hasta reiniciar la app o llamar a [`WorkerHandle::reset`].
//! - **Timeout por petición**: [`WorkerError::Timeout`] y el proceso se mata (se relanza en la siguiente
//!   petición): un modelo colgado no bloquea a las demás. Las otras pendientes de ese proceso fallan con
//!   [`WorkerError::Aborted`] (reintentable; no lo pidieron ellas).
//! - **Cancelar todo = matar y relanzar** ([`WorkerHandle::cancel_all`]): las pendientes fallan con
//!   [`WorkerError::Cancelled`].
//! - **Cancelar una petición** ([`WorkerHandle::request_until`]): solo mata el proceso si es la única en
//!   curso; si hay otras, abandona su respuesta sin abortarlas.
//! - **Inactividad**: tras `idle_timeout` sin peticiones se envía `{"cmd":"shutdown"}` y, si no sale en 2 s,
//!   se mata.
//!
//! Requiere un runtime de Tokio (el de Tauri sirve) para `request`/`ping`/`shutdown`; `status`,
//! `cancel_all` y `reset` son síncronos y se pueden llamar desde cualquier hilo.

mod error;
mod host;
mod job;

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use error::WorkerError;
pub use host::WorkerHandle;

/// Rol del worker (`--role`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Ocr,
    Mt,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::Mt => "mt",
        }
    }
}

/// Cómo lanzar y supervisar un worker.
#[derive(Debug, Clone)]
pub struct WorkerSpec {
    /// Ruta absoluta de `ac-worker.exe`.
    pub exe: PathBuf,
    pub role: Role,
    /// Se pasa como `--resources <dir>` (raíz con las DLL y `models\`).
    pub resources_dir: PathBuf,
    /// Cierre ordenado tras este tiempo sin peticiones.
    pub idle_timeout: Duration,
    /// Timeout por defecto de cada petición (ver [`WorkerHandle::request_with_timeout`]).
    pub request_timeout: Duration,
    /// Circuit breaker: más de `.0` caídas dentro de `.1` → [`WorkerStatus::Disabled`].
    pub max_restarts_window: (u32, Duration),
    /// Variables de entorno extra para el proceso hijo (p. ej. `AC_WORKER_DEBUG_CMDS=1` en pruebas).
    pub env: Vec<(OsString, OsString)>,
}

impl WorkerSpec {
    /// Valores por defecto: inactividad 5 min, timeout 60 s, 5 caídas por minuto.
    pub fn new(exe: impl Into<PathBuf>, role: Role, resources_dir: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            role,
            resources_dir: resources_dir.into(),
            idle_timeout: Duration::from_secs(5 * 60),
            request_timeout: Duration::from_secs(60),
            max_restarts_window: (5, Duration::from_secs(60)),
            env: Vec::new(),
        }
    }
}

/// Estado observable del worker. Serializa como `{"state": "...", "detail": ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "camelCase")]
pub enum WorkerStatus {
    /// Sin proceso (aún no usado, cerrado por inactividad, cancelado o apagado).
    Stopped,
    /// Proceso lanzado, esperando el `ping` de saludo.
    Starting,
    /// Proceso vivo y respondiendo.
    Ready,
    /// El último proceso se cayó; `count` = caídas dentro de la ventana. Se relanza en la próxima petición.
    Crashed { count: u32 },
    /// No se lanzará hasta [`WorkerHandle::reset`] o reiniciar la app (exe ausente, demasiadas caídas).
    Disabled(DisabledReason),
}

/// Por qué el worker quedó [`WorkerStatus::Disabled`]. Legible por máquina para que la UI lo traduzca
/// (`{"kind": "exeMissing", "path"}` / `{"kind": "tooManyCrashes", "count", "windowS"}`); `Display` da
/// el texto en español para los registros y [`WorkerError::Unavailable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DisabledReason {
    /// No existe el ejecutable del worker (`path`).
    ExeMissing { path: String },
    /// Más de N caídas dentro de la ventana del circuit breaker.
    TooManyCrashes { count: u32, window_s: u64 },
}

impl std::fmt::Display for DisabledReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExeMissing { path } => write!(f, "no existe el ejecutable del worker: {path}"),
            Self::TooManyCrashes { count, window_s } => {
                write!(f, "{count} caídas en {window_s} s; deshabilitado hasta reiniciar")
            }
        }
    }
}
