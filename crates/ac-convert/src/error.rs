//! Errores tipados del convertidor. Se serializan con `kind` (camelCase) para la UI.

use serde::{Deserialize, Serialize};

/// Motivo por el que un archivo no se pudo convertir.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum ConvertError {
    /// Extensión sin lector (detalle: extensión sin punto, en minúsculas).
    #[error("formato no soportado: {0}")]
    Unsupported(String),
    /// El archivo supera `Limits::max_input_bytes`.
    #[error("archivo demasiado grande")]
    TooLarge,
    /// Estructura inválida o truncada (detalle: qué parte).
    #[error("archivo corrupto: {0}")]
    Corrupt(String),
    /// Se supera un límite de seguridad (detalle: nombre del límite).
    #[error("límite superado: {0}")]
    Limit(String),
    /// Documento protegido con contraseña o cifrado.
    #[error("archivo cifrado o protegido con contraseña")]
    Encrypted,
    /// Error de E/S (detalle: mensaje del sistema).
    #[error("error de E/S: {0}")]
    Io(String),
    /// Cancelado por el llamante.
    #[error("cancelado")]
    Cancelled,
    /// Hace falta OCR (imagen suelta o página escaneada) y no hay motor disponible o está desactivado.
    #[error("OCR no disponible")]
    OcrUnavailable,
}

impl From<std::io::Error> for ConvertError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Atajo para `ConvertError::Corrupt`.
pub(crate) fn corrupt(detail: impl std::fmt::Display) -> ConvertError {
    ConvertError::Corrupt(detail.to_string())
}

/// Atajo para `ConvertError::Limit`.
pub(crate) fn limit(name: &'static str) -> ConvertError {
    ConvertError::Limit(name.to_owned())
}
