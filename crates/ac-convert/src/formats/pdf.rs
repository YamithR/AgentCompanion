//! PDF con capa de texto. El texto lo da el llamante a través de [`crate::PdfTextSource`].
//! Las páginas sin texto se registran en `pages_without_text` (candidatas a OCR, fase 5).

use std::io::Read;
use std::path::Path;

use super::{FormatReader, push_paragraphs};
use crate::ConvertError;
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
        for index in 0..count {
            ctx.check()?;
            let page = index + 1;
            let text = match source.page_text(index) {
                Ok(text) => text,
                Err(ConvertError::Cancelled) => return Err(ConvertError::Cancelled),
                Err(_) => {
                    ctx.warn(format!("pdfPageError:{page}"));
                    String::new()
                }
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
