//! ac-ocr: lógica de OCR de AgentCompanion sin dependencias nativas.
//!
//! Contiene el trait [`OcrEngine`] (el motor PaddleOCR vive en el worker, no aquí), la clasificación por página
//! de los PDF ([`classify_page`]), la política de imágenes embebidas ([`should_ocr_image`]), el orden de lectura
//! ([`reading_order`]), el preprocesado de imágenes y la normalización del texto reconocido.
//!
//! Todo es puro y determinista, así que se prueba sin ONNX Runtime ni pdfium.

mod classify;
mod embedded;
mod engine;
mod order;
mod preprocess;
mod text;
mod types;

pub use classify::{PageDecision, Thresholds, classify_page, classify_page_with};
pub use embedded::{ImagePolicy, should_ocr_image};
pub use engine::{MockEngine, OcrEngine};
pub use order::{MIN_COLUMN_LINES, ordered_texts, reading_order};
pub use preprocess::{
    MAX_LONG_SIDE_PX, Orientation, SMALL_TEXT_FACTOR, SMALL_TEXT_PX, apply_orientation, to_grayscale, upscale,
    upscale_factor,
};
pub use text::{collapse_spaces, join_hyphenated, normalize_text, page_text};
pub use types::{GrayImage, ImageRgb, OcrError, OcrLine, OcrPage, Rect};
