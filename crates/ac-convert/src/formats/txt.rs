//! TXT: UTF-8 (con o sin BOM), UTF-16 con BOM o Windows-1252. Los párrafos se separan por líneas en blanco.

use std::path::Path;

use super::{FormatReader, push_paragraphs, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding;
use crate::model::Doc;

pub(crate) struct Txt;

impl FormatReader for Txt {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        ctx.check()?;
        let decoded = encoding::decode(&bytes);
        if decoded.lossy {
            ctx.warn("encodingLossy");
        }
        let mut doc = Doc::default();
        push_paragraphs(&mut doc.blocks, &decoded.text);
        Ok(doc)
    }
}
