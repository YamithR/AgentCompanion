//! Un lector por formato. Cada uno produce un [`Doc`] a partir del archivo.

mod csv;
mod docx;
mod eml;
mod epub;
mod html;
mod image;
mod json;
mod legacy;
mod msg;
mod pdf;
mod pptx;
mod sheet;
mod txt;
mod xml;

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::ConvertError;
use crate::ctx::Ctx;
use crate::model::{Block, Doc};

pub(crate) const SUPPORTED: &[&str] = &[
    "txt", "csv", "json", "xml", "html", "htm", "docx", "pptx", "xlsx", "xls", "ods", "pdf", "eml", "msg", "epub",
    "doc", "ppt", "jpg", "jpeg", "png", "bmp", "tif", "tiff", "webp", "gif",
];

/// Lector de un formato. Recibe el contexto (límites, cancelación, informe).
pub(crate) trait FormatReader: Sync {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError>;
}

/// Lector para una extensión en minúsculas.
pub(crate) fn reader_for(ext: &str) -> Option<&'static dyn FormatReader> {
    Some(match ext {
        "txt" => &txt::Txt,
        "csv" => &csv::Csv,
        "json" => &json::Json,
        "xml" => &xml::Xml,
        "html" | "htm" => &html::Html,
        "docx" => &docx::Docx,
        "pptx" => &pptx::Pptx,
        "xlsx" | "xls" | "ods" => &sheet::Sheet,
        "pdf" => &pdf::Pdf,
        "eml" => &eml::Eml,
        "epub" => &epub::Epub,
        "doc" => &legacy::Word,
        "ppt" => &legacy::PowerPoint,
        "msg" => &msg::Msg,
        "jpg" | "jpeg" | "png" | "bmp" | "tif" | "tiff" | "webp" | "gif" => &image::Image,
        _ => return None,
    })
}

/// Lee el archivo completo con tope `cap` bytes. Más grande → `TooLarge`.
pub(crate) fn read_capped(path: &Path, cap: u64) -> Result<Vec<u8>, ConvertError> {
    let file = File::open(path)?;
    let mut buf = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        return Err(ConvertError::TooLarge);
    }
    Ok(buf)
}

/// Añade párrafos separados por líneas en blanco.
pub(crate) fn push_paragraphs(blocks: &mut Vec<Block>, text: &str) {
    let mut current: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                blocks.push(Block::Para {
                    text: current.join("\n"),
                });
                current.clear();
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        blocks.push(Block::Para {
            text: current.join("\n"),
        });
    }
}
