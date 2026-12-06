//! Correo `.eml` (RFC 5322 / MIME): tabla de cabeceras, cuerpo en texto (o HTML convertido) y
//! lista de adjuntos por nombre. Los adjuntos no se extraen.

use std::path::Path;

use mail_parser::{AddressList, MessageParser};

use super::html::html_to_markdown;
use super::{FormatReader, push_paragraphs, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::error::corrupt;
use crate::model::{Block, Builder, Doc};

pub(crate) struct Eml;

impl FormatReader for Eml {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        ctx.check()?;
        let message = MessageParser::default()
            .parse(&bytes)
            .ok_or_else(|| corrupt("eml: no es un mensaje"))?;

        let mut out = Builder::default();
        let subject = message
            .subject()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("(sin asunto)");
        out.block(Block::Heading {
            level: 1,
            text: subject.to_owned(),
        });

        let mut rows = vec![vec!["Campo".to_owned(), "Valor".to_owned()]];
        for (label, value) in [
            ("De", address_text(message.from())),
            ("Para", address_text(message.to())),
            ("CC", address_text(message.cc())),
            ("Fecha", message.date().map(|d| d.to_rfc3339()).unwrap_or_default()),
        ] {
            if !value.is_empty() {
                rows.push(vec![label.to_owned(), value]);
            }
        }
        if rows.len() > 1 {
            out.block(Block::Table { rows });
        }

        // Texto plano si existe; si no, el HTML convertido (ya es Markdown, no se vuelve a escapar).
        let (body, is_markdown) = match message.body_text(0) {
            Some(text) => (text.into_owned(), false),
            None => match message.body_html(0) {
                Some(html) => match html_to_markdown(html.as_ref()) {
                    Ok(markdown) => (markdown, true),
                    Err(ConvertError::Limit(name)) => return Err(ConvertError::Limit(name)),
                    Err(_) => {
                        ctx.warn("emlHtmlFailed");
                        (String::new(), true)
                    }
                },
                None => (String::new(), false),
            },
        };
        if body.trim().is_empty() {
            ctx.warn("emlNoBody");
        } else if is_markdown {
            out.block(Block::Markdown { text: body });
        } else {
            let mut blocks = Vec::new();
            push_paragraphs(&mut blocks, &body);
            for block in blocks {
                out.block(block);
            }
        }

        let mut names = Vec::new();
        for part in message.attachments() {
            let name = part.attachment_name().unwrap_or("(sin nombre)").to_owned();
            if part
                .content_type()
                .is_some_and(|ct| ct.ctype().eq_ignore_ascii_case("image"))
            {
                ctx.report.images_found = ctx.report.images_found.saturating_add(1);
            }
            names.push(name);
        }
        if !names.is_empty() {
            out.block(Block::Heading {
                level: 2,
                text: "Adjuntos".to_owned(),
            });
            out.block(Block::List {
                ordered: false,
                items: names,
            });
        }
        Ok(out.finish())
    }
}

/// "Nombre <correo>" separados por comas. Vacío si no hay direcciones.
fn address_text(list: Option<AddressList<'_>>) -> String {
    let Some(list) = list else {
        return String::new();
    };
    list.mailboxes()
        .map(|addr| match (addr.name(), addr.address()) {
            (Some(name), Some(address)) => format!("{name} <{address}>"),
            (None, Some(address)) => address.to_owned(),
            (Some(name), None) => name.to_owned(),
            (None, None) => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}
