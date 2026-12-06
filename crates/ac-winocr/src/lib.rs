//! OCR de respaldo con `Windows.Media.Ocr` (solo Windows).
//!
//! Funciones principales:
//! - [`available_languages`]: etiquetas BCP-47 de los paquetes de OCR instalados.
//! - [`engine_for`]: motor para un idioma concreto; error tipado si el paquete falta.
//! - [`recognize_rgba`]: reconoce una imagen RGBA con los idiomas del perfil de usuario.
//! - [`WinOcr::recognize_rgba`]: reconoce con un motor ya creado.
//!
//! Las funciones son bloqueantes (la espera al motor es un sondeo acotado de 10 s). Llámalas
//! desde un hilo de bloqueo, p. ej. `tauri::async_runtime::spawn_blocking`.
//!
//! Forma de los resultados, igual que `OcrLine` del OCR principal: `bbox` es
//! `[x_min, y_min, x_max, y_max]` en píxeles de la imagen de entrada. Windows OCR no expone
//! confianza por línea, así que no se informa.

pub mod pixels;

#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::{WinOcr, available_languages, engine_for, recognize_rgba};

/// Una línea reconocida. `bbox` es `[x_min, y_min, x_max, y_max]` en píxeles.
///
/// Centinela: `[0.0, 0.0, 0.0, 0.0]` significa "sin geometría", no una caja real en el origen. Ocurre solo si
/// Windows devuelve una línea con texto y sin palabras con cuadro delimitador. Quien necesite la posición
/// debe comprobarlo antes de usar la caja.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub bbox: [f32; 4],
}

/// Resultado de reconocer una imagen completa.
#[derive(Debug, Clone, PartialEq)]
pub struct WinOcrPage {
    pub lines: Vec<OcrLine>,
    pub width: u32,
    pub height: u32,
}

/// Errores tipados. El `Display` es técnico (en inglés); la interfaz debe traducir las variantes.
#[derive(Debug, thiserror::Error)]
pub enum WinOcrError {
    /// Esta plataforma no es Windows.
    #[error("Windows.Media.Ocr is only available on Windows")]
    Unsupported,
    /// La etiqueta de idioma está vacía o Windows no la reconoce.
    #[error("invalid OCR language tag: {0:?}")]
    InvalidLanguageTag(String),
    /// El paquete de OCR de ese idioma no está instalado. `installed` lista los disponibles.
    #[error("OCR language pack {requested:?} is not installed (installed: {installed:?})")]
    LanguageNotInstalled { requested: String, installed: Vec<String> },
    /// Ningún idioma del perfil de usuario tiene motor de OCR.
    #[error("no OCR engine is available for the user profile languages")]
    NoUserProfileEngine,
    /// El motor no pudo crearse para un idioma instalado.
    #[error("could not create the OCR engine for {language:?}")]
    EngineUnavailable { language: String },
    /// Dimensiones o tamaño de búfer no válidos.
    #[error("invalid image: {0}")]
    InvalidImage(String),
    /// La imagen supera el lado máximo que admite el motor.
    #[error("image {width}x{height} exceeds the OCR engine limit of {max} px per side")]
    ImageTooLarge { width: u32, height: u32, max: u32 },
    /// El reconocimiento no terminó dentro del plazo (se cancela la operación).
    #[error("OCR did not finish within {0:?}")]
    Timeout(std::time::Duration),
    /// Error de WinRT en una llamada concreta.
    #[error("WinRT error in {context}: {message}")]
    WinRt { context: &'static str, message: String },
}
