//! Correo de Outlook `.msg` (OLE/CFB): asunto, remitente, destinatarios, cuerpo y nombres de
//! adjuntos. Un archivo que no se puede leer da un aviso y ninguna salida; nunca un pánico.
//!
//! Cuerpo: texto plano (UTF-16 o ANSI); si no existe, el HTML del propio mensaje (mismo conversor
//! que `.html` y `.eml`). Un cuerpo solo en RTF se avisa (`msgBodyRtfOnly`) porque no se convierte.
//! Un flujo que supera `max_xml_bytes` se trunca con el aviso `msgStreamTruncated`.

use std::io::{Cursor, Read};
use std::path::Path;

use cfb::CompoundFile;

use super::html::html_to_markdown;
use super::{FormatReader, push_paragraphs, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding::{self, utf16le_to_string};
use crate::model::{Block, Builder, Doc};

pub(crate) struct Msg;

type Cfb = CompoundFile<Cursor<Vec<u8>>>;

const SUBJECT: &str = "__substg1.0_0037001F";
const SENDER: &str = "__substg1.0_0C1A001F";
const TO: &str = "__substg1.0_0E04001F";
const CC: &str = "__substg1.0_0E03001F";
const BODY_UNICODE: &str = "__substg1.0_1000001F";
const BODY_ANSI: &str = "__substg1.0_1000001E";
const BODY_RTF: &str = "__substg1.0_10090102";
const BODY_HTML: &str = "__substg1.0_10130102";
const ATTACH_LONG_NAME: &str = "__substg1.0_3707001F";
const ATTACH_DISPLAY_NAME: &str = "__substg1.0_3001001F";

impl FormatReader for Msg {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        ctx.check()?;
        let Ok(mut file) = CompoundFile::open(Cursor::new(bytes)) else {
            ctx.warn("msgUnreadable");
            return Ok(Doc::default());
        };

        let subject = text_stream(&mut file, SUBJECT, ctx);
        let sender = text_stream(&mut file, SENDER, ctx);
        let to = text_stream(&mut file, TO, ctx);
        let cc = text_stream(&mut file, CC, ctx);
        let plain = text_stream(&mut file, BODY_UNICODE, ctx).or_else(|| ansi_stream(&mut file, BODY_ANSI, ctx));
        let attachments = attachment_names(&mut file, ctx);

        if subject.is_none() && sender.is_none() && plain.is_none() {
            ctx.warn("msgUnreadable");
            return Ok(Doc::default());
        }

        // Texto plano si existe; si no, el HTML del mensaje (Markdown ya convertido).
        let (body, is_markdown) = match plain.filter(|b| !b.trim().is_empty()) {
            Some(text) => (Some(text), false),
            None => (html_body(&mut file, ctx)?, true),
        };
        if body.is_none() && has_stream(&file, BODY_RTF) {
            ctx.warn("msgBodyRtfOnly");
        }

        let mut out = Builder::default();
        let title = subject
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("(sin asunto)");
        out.block(Block::Heading {
            level: 1,
            text: title.to_owned(),
        });

        let mut rows = vec![vec!["Campo".to_owned(), "Valor".to_owned()]];
        for (label, value) in [("De", sender), ("Para", to), ("CC", cc)] {
            if let Some(value) = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) {
                rows.push(vec![label.to_owned(), value]);
            }
        }
        if rows.len() > 1 {
            out.block(Block::Table { rows });
        }

        match body.filter(|b| !b.trim().is_empty()) {
            Some(body) if is_markdown => out.block(Block::Markdown { text: body }),
            Some(body) => {
                let mut blocks = Vec::new();
                push_paragraphs(&mut blocks, &body);
                for block in blocks {
                    out.block(block);
                }
            }
            None => ctx.warn("emlNoBody"),
        }

        if !attachments.is_empty() {
            for name in &attachments {
                if is_image_name(name) {
                    ctx.report.images_found = ctx.report.images_found.saturating_add(1);
                }
            }
            out.block(Block::Heading {
                level: 2,
                text: "Adjuntos".to_owned(),
            });
            out.block(Block::List {
                ordered: false,
                items: attachments,
            });
        }
        Ok(out.finish())
    }
}

/// Cuerpo HTML del mensaje convertido a Markdown. Un HTML mal formado da aviso, no error.
fn html_body(file: &mut Cfb, ctx: &mut Ctx<'_>) -> Result<Option<String>, ConvertError> {
    let Some(bytes) = stream_bytes(file, BODY_HTML, ctx) else {
        return Ok(None);
    };
    let decoded = encoding::decode(&bytes);
    match html_to_markdown(decoded.text.as_str()) {
        Ok(markdown) => Ok((!markdown.trim().is_empty()).then_some(markdown)),
        Err(ConvertError::Limit(name)) => Err(ConvertError::Limit(name)),
        Err(_) => {
            ctx.warn("msgHtmlFailed");
            Ok(None)
        }
    }
}

fn has_stream(file: &Cfb, path: &str) -> bool {
    file.is_stream(path)
}

/// Flujo UTF-16LE de propiedades; `None` si no existe o está vacío.
fn text_stream(file: &mut Cfb, path: &str, ctx: &mut Ctx<'_>) -> Option<String> {
    let bytes = stream_bytes(file, path, ctx)?;
    let text = utf16le_to_string(&bytes);
    (!text.is_empty()).then_some(text)
}

/// Flujo ANSI (Windows-1252) de propiedades.
fn ansi_stream(file: &mut Cfb, path: &str, ctx: &mut Ctx<'_>) -> Option<String> {
    let bytes = stream_bytes(file, path, ctx)?;
    let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&bytes);
    let text = text.trim_end_matches('\0').to_owned();
    (!text.is_empty()).then_some(text)
}

/// Bytes de un flujo, con tope `max_xml_bytes`. Si hay más, se conserva el principio y se avisa.
fn stream_bytes(file: &mut Cfb, path: &str, ctx: &mut Ctx<'_>) -> Option<Vec<u8>> {
    let cap = ctx.limits.max_xml_bytes;
    let mut stream = file.open_stream(path).ok()?;
    let mut buf = Vec::new();
    stream.by_ref().take(cap.saturating_add(1)).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > cap {
        buf.truncate(usize::try_from(cap).unwrap_or(usize::MAX));
        if !ctx.report.warnings.iter().any(|w| w == "msgStreamTruncated") {
            ctx.warn("msgStreamTruncated");
        }
    }
    Some(buf)
}

/// Nombres de los adjuntos: cada almacenamiento `__attach_*` con su nombre largo o visible.
fn attachment_names(file: &mut Cfb, ctx: &mut Ctx<'_>) -> Vec<String> {
    let storages: Vec<String> = file
        .walk()
        .filter(|e| e.is_storage() && e.name().starts_with("__attach_"))
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    let mut names = Vec::new();
    for storage in storages {
        let base = storage.trim_end_matches('/');
        let name = text_stream(file, &format!("{base}/{ATTACH_LONG_NAME}"), ctx)
            .or_else(|| text_stream(file, &format!("{base}/{ATTACH_DISPLAY_NAME}"), ctx))
            .unwrap_or_else(|| "(sin nombre)".to_owned());
        names.push(name);
    }
    names
}

fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}
