use serde::{Deserialize, Serialize};

/// Error de una petición al worker. Serializa como `{"kind": "...", "detail": ...}`
/// (mismo formato que `ClipError`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum WorkerError {
    /// El worker no se puede usar: exe ausente o deshabilitado por el circuit breaker.
    #[error("worker no disponible: {0}")]
    Unavailable(String),
    /// El proceso terminó (o no pudo arrancar) mientras la petición estaba pendiente.
    #[error("el worker se cerró inesperadamente")]
    Crashed,
    /// La petición superó su timeout; el proceso se mató y se relanzará.
    #[error("el worker no respondió a tiempo")]
    Timeout,
    /// Cancelada a petición del llamador: su propio `cancel` de [`WorkerHandle::request_until`],
    /// `cancel_all` o `shutdown`.
    ///
    /// [`WorkerHandle::request_until`]: crate::WorkerHandle::request_until
    #[error("petición cancelada")]
    Cancelled,
    /// Abortada por un motivo **ajeno** a esta petición: el proceso se mató por el timeout de otra
    /// petición, o se cerraba y no se pudo reenviar. Es reintentable: no significa que el llamador ya no
    /// quiera el resultado.
    #[error("petición abortada por otra petición; reintentar")]
    Aborted,
    /// El worker respondió `{"ok": false, "error": {"code", "message"}}`.
    #[error("{code}: {message}")]
    Remote { code: String, message: String },
    /// Petición o respuesta mal formada.
    #[error("protocolo: {0}")]
    Protocol(String),
    /// Error de E/S al lanzar o hablar con el proceso.
    #[error("E/S: {0}")]
    Io(String),
}

impl WorkerError {
    /// Código remoto, si lo hay (`unsupported_pair`, `mt_unavailable`, …).
    pub fn remote_code(&self) -> Option<&str> {
        match self {
            Self::Remote { code, .. } => Some(code),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_with_kind_tag() {
        assert_eq!(
            serde_json::to_value(WorkerError::Timeout).unwrap(),
            json!({"kind": "timeout"})
        );
        assert_eq!(
            serde_json::to_value(WorkerError::Aborted).unwrap(),
            json!({"kind": "aborted"})
        );
        assert_eq!(
            serde_json::to_value(WorkerError::Unavailable("x".into())).unwrap(),
            json!({"kind": "unavailable", "detail": "x"})
        );
        let r = WorkerError::Remote {
            code: "c".into(),
            message: "m".into(),
        };
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({"kind": "remote", "detail": {"code": "c", "message": "m"}})
        );
        assert_eq!(r.remote_code(), Some("c"));
        let back: WorkerError = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn status_serialization() {
        use crate::{DisabledReason, WorkerStatus};
        assert_eq!(
            serde_json::to_value(WorkerStatus::Ready).unwrap(),
            json!({"state": "ready"})
        );
        assert_eq!(
            serde_json::to_value(WorkerStatus::Crashed { count: 2 }).unwrap(),
            json!({"state": "crashed", "detail": {"count": 2}})
        );
        assert_eq!(
            serde_json::to_value(WorkerStatus::Disabled(DisabledReason::TooManyCrashes {
                count: 6,
                window_s: 60
            }))
            .unwrap(),
            json!({"state": "disabled", "detail": {"kind": "tooManyCrashes", "count": 6, "windowS": 60}})
        );
        assert_eq!(
            serde_json::to_value(WorkerStatus::Disabled(DisabledReason::ExeMissing {
                path: "C:/x.exe".into()
            }))
            .unwrap(),
            json!({"state": "disabled", "detail": {"kind": "exeMissing", "path": "C:/x.exe"}})
        );
    }
}
