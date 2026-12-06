//! PDF con capa de texto y OCR por página. El texto lo dan el llamante a través de
//! [`crate::PdfTextSource`]. Cada página se clasifica con `ac_ocr::classify_page`:
//! - `Native`: texto nativo.
//! - `Ocr`: página sin texto suficiente; OCR de la página si hay [`crate::OcrSource`].
//! - `Mixed`: texto nativo y OCR; gana el OCR si reconoce al menos tantos caracteres.
//!
//! Las páginas que quedan sin texto se registran en `pages_without_text`.

use std::io::Read;
use std::path::Path;

use ac_ocr::{PageDecision, classify_page, normalize_text};

use super::{FormatReader, push_paragraphs};
use crate::ConvertError;
use crate::PageGeometry;
use crate::PdfTextSource;
use crate::ctx::Ctx;
use crate::error::corrupt;
use crate::limits::MAX_PDF_PAGES;
use crate::model::{Block, Doc};

pub(crate) struct Pdf;

impl FormatReader for Pdf {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let Some(source) = ctx.pdf else {
            return Err(ConvertError::Unsupported("pdf".to_owned()));
        };
        let mut head = Vec::new();
        std::fs::File::open(path)?.take(1024).read_to_end(&mut head)?;
        if !head.windows(5).any(|w| w == b"%PDF-") {
            return Err(corrupt("pdf: falta la cabecera %PDF"));
        }
        let count = source.page_count()?;
        if count > MAX_PDF_PAGES {
            return Err(crate::error::limit("pdfPages"));
        }
        let mut doc = Doc::default();
        // Tras un `OcrUnavailable` del documento no se vuelve a pedir OCR de las páginas siguientes.
        let mut ocr_unavailable = false;
        for index in 0..count {
            ctx.check()?;
            let page = index + 1;
            let native = native_text(source, ctx, index)?;
            let decision = match ctx.ocr {
                Some(_) if !ocr_unavailable => {
                    let geometry = page_geometry(source, index)?;
                    Some(classify_page(&native, geometry.area_pt2, geometry.image_area_pt2))
                }
                _ => None,
            };
            let text = match decision {
                None | Some(PageDecision::Native) => native,
                // Página sin texto suficiente: OCR de la página. Un fallo conserva el nativo (y la página
                // queda vacía solo si el nativo también lo está); el aviso `ocrPageError:<n>` ya se emitió.
                Some(PageDecision::Ocr) => match run_ocr(source, ctx, index)? {
                    OcrOutcome::Text(text) => {
                        ctx.report.ocr_pages.push(page);
                        text
                    }
                    OcrOutcome::Unavailable => {
                        ocr_unavailable = true;
                        native
                    }
                    OcrOutcome::Empty | OcrOutcome::Failed => native,
                },
                // Texto nativo abundante con imágenes grandes: el OCR de la página solo sustituye al
                // nativo si reconoce al menos tantos caracteres (si no, la capa nativa es la mejor fuente).
                Some(PageDecision::Mixed) => match run_ocr(source, ctx, index)? {
                    OcrOutcome::Text(text) if significant_chars(&text) >= significant_chars(&native) => {
                        ctx.report.ocr_pages.push(page);
                        ctx.warn(format!("ocrPageFallback:{page}"));
                        text
                    }
                    OcrOutcome::Unavailable => {
                        ocr_unavailable = true;
                        native
                    }
                    _ => native,
                },
            };
            if text.trim().is_empty() {
                ctx.report.pages_without_text.push(page);
                continue;
            }
            if !doc.blocks.is_empty() {
                doc.push(Block::PageBreak);
            }
            let mut blocks = Vec::new();
            push_paragraphs(&mut blocks, &text);
            doc.blocks.extend(blocks);
        }
        Ok(doc)
    }
}

/// Resultado del OCR de una página.
enum OcrOutcome {
    /// Texto reconocido, normalizado y no vacío.
    Text(String),
    /// El OCR no reconoció nada.
    Empty,
    /// La fuente no tiene OCR (`OcrUnavailable`).
    Unavailable,
    /// Error de OCR de la página (ya registrado como `ocrPageError:<n>`).
    Failed,
}

/// Texto nativo de la página. Un error de lectura es aviso `pdfPageError:<n>` y la página queda vacía.
fn native_text(source: &dyn PdfTextSource, ctx: &mut Ctx<'_>, index: u32) -> Result<String, ConvertError> {
    match source.page_text(index) {
        Ok(text) => Ok(text),
        Err(ConvertError::Cancelled) => Err(ConvertError::Cancelled),
        Err(_) => {
            ctx.warn(format!("pdfPageError:{}", index + 1));
            Ok(String::new())
        }
    }
}

/// Geometría de la página. Un error se trata como geometría desconocida (área cero).
fn page_geometry(source: &dyn PdfTextSource, index: u32) -> Result<PageGeometry, ConvertError> {
    match source.page_geometry(index) {
        Ok(geometry) => Ok(geometry),
        Err(ConvertError::Cancelled) => Err(ConvertError::Cancelled),
        Err(_) => Ok(PageGeometry::default()),
    }
}

/// Pide a la fuente el OCR de la página `index`. Un error distinto de `OcrUnavailable` emite
/// `ocrPageError:<n>`.
fn run_ocr(source: &dyn PdfTextSource, ctx: &mut Ctx<'_>, index: u32) -> Result<OcrOutcome, ConvertError> {
    match source.page_ocr_text(index) {
        Ok(text) => {
            let text = normalize_text(&text);
            Ok(if text.is_empty() {
                OcrOutcome::Empty
            } else {
                OcrOutcome::Text(text)
            })
        }
        Err(ConvertError::Cancelled) => Err(ConvertError::Cancelled),
        Err(ConvertError::OcrUnavailable) => Ok(OcrOutcome::Unavailable),
        Err(_) => {
            ctx.warn(format!("ocrPageError:{}", index + 1));
            Ok(OcrOutcome::Failed)
        }
    }
}

/// Caracteres que no son espacios en blanco.
fn significant_chars(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

#[cfg(test)]
mod tests {
    use super::significant_chars;

    #[test]
    fn whitespace_is_not_counted() {
        assert_eq!(significant_chars(" a b\n\tc "), 3);
        assert_eq!(significant_chars("   "), 0);
    }
}
