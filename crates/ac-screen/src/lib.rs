//! ac-screen: captura de pantalla por monitor y geometría de la selección (fase 6).
//!
//! - Parte pura (`geometry`): unión de monitores, normalización de la selección, recorte y búsqueda
//!   de monitor bajo un punto. Se prueba en cualquier plataforma.
//! - Parte Win32 (`win`, solo Windows): DPI por monitor v2, enumeración de monitores y captura con
//!   BitBlt en píxeles físicos.
//!
//! Sin dependencias de la app: el overlay y el atajo viven en la app (ADR-021).

mod geometry;

#[cfg(windows)]
mod win;

pub use geometry::{bgra_to_rgba, clamp_to_monitor, crop, monitor_at, normalize_selection, scale_from_dpi, union_rect};

#[cfg(windows)]
pub use win::{capture, enable_per_monitor_dpi, monitors};

/// Rectángulo en píxeles físicos. `x` e `y` son de escritorio virtual y pueden ser negativos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PxRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Monitor conectado. `rect` es el área completa y `work` el área de trabajo (sin barra de tareas).
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Nombre de dispositivo del sistema, p. ej. `\\.\DISPLAY1`.
    pub id: String,
    pub rect: PxRect,
    pub work: PxRect,
    /// Escala de DPI: 1.0 equivale a 96 ppp (100 %), 1.25 a 125 %, etc.
    pub scale: f32,
    pub primary: bool,
}

/// Imagen capturada en RGBA de 8 bits por canal, filas de arriba a abajo, sin relleno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScreenError {
    #[error("no hay monitores disponibles")]
    NoMonitors,
    #[error("error del sistema: {0}")]
    Os(String),
    #[error("entrada no válida: {0}")]
    Invalid(String),
}

/// Fuera de Windows no hay captura: no-op para DPI y error para el resto.
#[cfg(not(windows))]
pub fn enable_per_monitor_dpi() {}

#[cfg(not(windows))]
pub fn monitors() -> Result<Vec<Monitor>, ScreenError> {
    Err(ScreenError::Os(
        "la captura de pantalla solo está disponible en Windows".to_string(),
    ))
}

#[cfg(not(windows))]
pub fn capture(_monitor: &Monitor) -> Result<Capture, ScreenError> {
    Err(ScreenError::Os(
        "la captura de pantalla solo está disponible en Windows".to_string(),
    ))
}
