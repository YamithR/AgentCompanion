//! ac-convert: convierte documentos con texto nativo a Markdown (GFM), sin red y sin OCR.
//!
//! Flujo: un lector por formato produce un [`Doc`] intermedio; [`render_markdown`] lo convierte
//! de forma determinista (mismo archivo, mismos bytes). Cada conversión devuelve un
//! [`FileReport`] con avisos, salida vacía, imágenes encontradas y páginas sin texto.
//!
//! Seguridad: toda entrada es no confiable. Se aplican [`Limits`] (tamaño, entradas de ZIP,
//! bytes descomprimidos, tamaño de XML), se rechaza cualquier DTD (sin expansión de entidades),
//! no hay red y un `panic` interno se convierte en `Corrupt`.
//!
//! PDF: este crate no depende de pdfium. El llamante implementa [`PdfTextSource`] para el archivo
//! que va a convertir (en la app, a través del worker `ocr`).

mod ctx;
mod encoding;
mod error;
mod formats;
mod limits;
mod markdown;
mod model;
mod naming;
mod xmldom;
mod zipio;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

pub use error::ConvertError;
pub use limits::Limits;
pub use markdown::render_markdown;
pub use model::{Block, Doc};
pub use naming::output_name;

use ctx::Ctx;

/// Fuente de texto de un PDF con capa de texto, ya abierta sobre el archivo a convertir.
/// Los índices de página son base 0. Una página sin texto puede devolver `""`.
pub trait PdfTextSource {
    /// Número de páginas del documento.
    fn page_count(&self) -> Result<u32, ConvertError>;
    /// Texto de la página `index` (base 0).
    fn page_text(&self, index: u32) -> Result<String, ConvertError>;
}

/// Opciones de una conversión.
#[derive(Clone, Copy, Default)]
pub struct ConvertOptions<'a> {
    pub limits: Limits,
    /// Necesario solo para PDF. Sin fuente, un PDF devuelve `Unsupported("pdf")`.
    pub pdf: Option<&'a dyn PdfTextSource>,
}

/// Informe de una conversión.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReport {
    /// Códigos de aviso legibles por máquina (p. ej. `encodingLossy`, `sheetUnreadable:Hoja1`).
    pub warnings: Vec<String>,
    /// `true` si el Markdown quedó vacío (sin texto nativo).
    pub empty_output: bool,
    /// Imágenes embebidas encontradas (media de DOCX/PPTX/XLSX/ODS o imágenes de correo).
    pub images_found: u32,
    /// Páginas PDF sin texto nativo, numeradas desde 1. Candidatas a OCR (fase 5).
    pub pages_without_text: Vec<u32>,
}

/// Resultado de una conversión correcta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedFile {
    pub markdown: String,
    pub report: FileReport,
}

/// Extensiones (en minúsculas, sin punto) que tienen lector.
pub fn supported_extensions() -> &'static [&'static str] {
    formats::SUPPORTED
}

/// Convierte `path` a Markdown. No escribe nada en disco.
///
/// `cancel` se comprueba entre unidades de trabajo (hojas, diapositivas, páginas, entradas ZIP).
pub fn convert_file(
    path: &Path,
    opts: &ConvertOptions<'_>,
    cancel: &AtomicBool,
) -> Result<ConvertedFile, ConvertError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ConvertError::Cancelled);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let reader = formats::reader_for(&ext).ok_or_else(|| ConvertError::Unsupported(ext.clone()))?;

    let size = std::fs::metadata(path)?;
    if !size.is_file() {
        return Err(ConvertError::Io("no es un archivo regular".to_owned()));
    }
    if size.len() > opts.limits.max_input_bytes {
        return Err(ConvertError::TooLarge);
    }

    let mut ctx = Ctx::new(opts.limits, opts.pdf, cancel);
    // Red de seguridad: una biblioteca de terceros que entre en pánico con datos hostiles no
    // debe tumbar al proceso que llama.
    let doc = catch_unwind(AssertUnwindSafe(|| reader.read(path, &mut ctx)))
        .unwrap_or_else(|_| Err(ConvertError::Corrupt("error interno al leer".to_owned())))?;
    let markdown = render_markdown(&doc);
    ctx.report.empty_output = markdown.trim().is_empty();
    Ok(ConvertedFile {
        markdown,
        report: ctx.report,
    })
}
