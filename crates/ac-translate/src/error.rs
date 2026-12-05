//! Identificadores de motor y errores tipados de traducción.

use serde::{Deserialize, Serialize};

/// Motor que produjo (o intentó producir) una traducción.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EngineId {
    /// Motor local (OPUS-MT en el worker `mt`).
    Offline,
    /// DeepL API.
    Deepl,
    /// Azure Translator v3.
    Azure,
}

impl EngineId {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineId::Offline => "offline",
            EngineId::Deepl => "deepl",
            EngineId::Azure => "azure",
        }
    }

    pub fn is_online(self) -> bool {
        !matches!(self, EngineId::Offline)
    }
}

impl std::fmt::Display for EngineId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error clasificado. Todo fallo de red, de cuerpo, de parseo o de motor acaba en una de estas variantes
/// (regla NT-1: nunca una excepción/panic sin capturar).
///
/// Serializado como `{"kind": "...", "detail": ...}` (mismo estilo que `ClipError`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(
    tag = "kind",
    content = "detail",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TranslateError {
    /// Sin red (fallo de conexión / DNS).
    #[error("sin conexión")]
    Offline,
    /// Se agotó el tiempo total (conexión + cabeceras + cuerpo).
    #[error("tiempo de espera agotado")]
    Timeout,
    /// Límite de peticiones (HTTP 429 / 529).
    #[error("límite de peticiones (reintentar en {retry_after_s:?} s)")]
    RateLimited { retry_after_s: Option<u64> },
    /// Cuota de caracteres agotada (DeepL 456, Azure 403001).
    #[error("cuota agotada")]
    Quota,
    /// Clave inválida o sin permisos.
    #[error("autenticación rechazada")]
    Auth,
    /// Respuesta inesperada (estado 4xx no clasificado, JSON inválido, número de textos distinto…).
    #[error("respuesta inválida: {0}")]
    BadResponse(String),
    /// Motor no utilizable (worker ausente, servicio 5xx, sin clave…).
    #[error("motor no disponible: {0}")]
    Unavailable(String),
    /// Petición cancelada o sustituida por una generación más nueva.
    #[error("cancelada")]
    Cancelled,
    /// Error interno inesperado.
    #[error("error interno: {0}")]
    Internal(String),
}

impl TranslateError {
    /// Código corto estable (`offline`, `timeout`, `rateLimited`…), útil para logs y la UI.
    pub fn code(&self) -> &'static str {
        match self {
            TranslateError::Offline => "offline",
            TranslateError::Timeout => "timeout",
            TranslateError::RateLimited { .. } => "rateLimited",
            TranslateError::Quota => "quota",
            TranslateError::Auth => "auth",
            TranslateError::BadResponse(_) => "badResponse",
            TranslateError::Unavailable(_) => "unavailable",
            TranslateError::Cancelled => "cancelled",
            TranslateError::Internal(_) => "internal",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serde_shapes() {
        assert_eq!(serde_json::to_value(EngineId::Deepl).unwrap(), json!("deepl"));
        assert_eq!(
            serde_json::to_value(TranslateError::Timeout).unwrap(),
            json!({"kind": "timeout"})
        );
        assert_eq!(
            serde_json::to_value(TranslateError::RateLimited { retry_after_s: Some(3) }).unwrap(),
            json!({"kind": "rateLimited", "detail": {"retryAfterS": 3}})
        );
        assert_eq!(
            serde_json::to_value(TranslateError::BadResponse("x".into())).unwrap(),
            json!({"kind": "badResponse", "detail": "x"})
        );
        let back: TranslateError = serde_json::from_value(json!({"kind": "quota"})).unwrap();
        assert_eq!(back, TranslateError::Quota);
        assert_eq!(TranslateError::Auth.code(), "auth");
    }
}
