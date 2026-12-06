//! Correo de Outlook `.msg` (OLE/CFB): asunto, remitente, destinatarios, cuerpo y nombres de
//! adjuntos. Un archivo que no se puede leer da un aviso y ninguna salida; nunca un pánico.
//!
//! Cuerpo: texto plano (UTF-16 o ANSI); si no existe, el HTML del propio mensaje (mismo conversor
//! que `.html` y `.eml`). Un cuerpo solo en RTF se avisa (`msgBodyRtfOnly`) porque no se convierte.
//! Un flujo que supera `max_xml_bytes` se trunca con el aviso `msgStreamTruncated`.
//!
//! Adjuntos: los `.msg` (por valor) y los mensajes incrustados se convierten recursivamente, con el
//! mismo contexto (límites y avisos), hasta la profundidad `MAX_MAIL_DEPTH`. Los `.eml` y el resto
//! de adjuntos solo se listan. Un `.msg` que no es OLE da `msgAttachmentUnreadable`.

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
const ATTACH_DATA: &str = "__substg1.0_37010102";
/// Almacenamiento de un mensaje incrustado (adjunto de tipo `afEmbeddedMessage`).
const ATTACH_EMBEDDED: &str = "__substg1.0_3701000D";
const ATTACH_PREFIX: &str = "__attach_";

/// Profundidad máxima de correos anidados: el principal es 0; sus adjuntos `.msg` o incrustados
/// se convierten hasta el nivel 3. Más allá se listan sin convertir (`msgAttachmentDepth`).
const MAX_MAIL_DEPTH: u32 = 3;

impl FormatReader for Msg {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        ctx.check()?;
        let Ok(mut file) = CompoundFile::open(Cursor::new(bytes)) else {
            ctx.warn("msgUnreadable");
            return Ok(Doc::default());
        };
        mail(&mut file, "", ctx, 0)
    }
}

/// Adjunto: nombre visible y almacenamiento (`__attach_*`) donde viven sus flujos.
struct Attachment {
    name: String,
    storage: String,
}

/// Convierte el correo cuyos flujos cuelgan de `base` (vacío = raíz del archivo). `depth` es el
/// nivel de anidamiento: 0 para el correo principal, 1 para un adjunto de él, y así sucesivamente.
fn mail(file: &mut Cfb, base: &str, ctx: &mut Ctx<'_>, depth: u32) -> Result<Doc, ConvertError> {
    let subject = text_stream(file, &at(base, SUBJECT), ctx);
    let sender = text_stream(file, &at(base, SENDER), ctx);
    let to = text_stream(file, &at(base, TO), ctx);
    let cc = text_stream(file, &at(base, CC), ctx);
    let plain =
        text_stream(file, &at(base, BODY_UNICODE), ctx).or_else(|| ansi_stream(file, &at(base, BODY_ANSI), ctx));
    let attachments = attachments(file, base, ctx);

    if subject.is_none() && sender.is_none() && plain.is_none() {
        ctx.warn("msgUnreadable");
        return Ok(Doc::default());
    }

    // Texto plano si existe; si no, el HTML del mensaje (Markdown ya convertido).
    let (body, is_markdown) = match plain.filter(|b| !b.trim().is_empty()) {
        Some(text) => (Some(text), false),
        None => (html_body(file, base, ctx)?, true),
    };
    if body.is_none() && has_stream(file, &at(base, BODY_RTF)) {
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

    for att in &attachments {
        if is_image_name(&att.name) {
            ctx.report.images_found = ctx.report.images_found.saturating_add(1);
        }
    }
    if !attachments.is_empty() {
        out.block(Block::Heading {
            level: 2,
            text: "Adjuntos".to_owned(),
        });
        out.block(Block::List {
            ordered: false,
            items: attachments.iter().map(|a| a.name.clone()).collect(),
        });
    }
    // Adjuntos que son correos: se convierten a continuación, cada uno con su propio título.
    for att in &attachments {
        if let Some(inner) = nested_mail(file, att, ctx, depth)? {
            out.block(Block::Heading {
                level: 3,
                text: format!("Adjunto: {}", att.name),
            });
            for block in inner.blocks {
                out.block(block);
            }
        }
    }
    Ok(out.finish())
}

/// Cuerpo HTML del mensaje convertido a Markdown. Un HTML mal formado da aviso, no error.
fn html_body(file: &mut Cfb, base: &str, ctx: &mut Ctx<'_>) -> Result<Option<String>, ConvertError> {
    let Some(bytes) = stream_bytes(file, &at(base, BODY_HTML), ctx) else {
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

/// Ruta de un flujo o almacenamiento dentro de `base` (vacío = raíz del archivo).
fn at(base: &str, name: &str) -> String {
    if base.is_empty() {
        format!("/{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// Adjuntos del correo en `base`: almacenamientos `__attach_*` hijos directos, por orden de nombre.
/// Solo los hijos directos: los adjuntos de un mensaje incrustado pertenecen a ese mensaje.
fn attachments(file: &mut Cfb, base: &str, ctx: &mut Ctx<'_>) -> Vec<Attachment> {
    let children: Vec<(String, bool)> = if base.is_empty() {
        file.read_root_storage()
            .map(|e| (e.name().to_owned(), e.is_storage()))
            .collect()
    } else {
        match file.read_storage(base) {
            Ok(entries) => entries.map(|e| (e.name().to_owned(), e.is_storage())).collect(),
            Err(_) => return Vec::new(),
        }
    };
    let mut storages: Vec<String> = children
        .into_iter()
        .filter(|(name, is_storage)| *is_storage && name.starts_with(ATTACH_PREFIX))
        .map(|(name, _)| name)
        .collect();
    storages.sort();
    storages
        .into_iter()
        .map(|name| {
            let storage = at(base, &name);
            let title = text_stream(file, &at(&storage, ATTACH_LONG_NAME), ctx)
                .or_else(|| text_stream(file, &at(&storage, ATTACH_DISPLAY_NAME), ctx))
                .unwrap_or_else(|| "(sin nombre)".to_owned());
            Attachment { name: title, storage }
        })
        .collect()
}

/// Correo contenido en el adjunto `att`, si lo es: un mensaje incrustado o un `.msg` por valor.
/// `None` para cualquier otro adjunto, que solo se lista. Un `.msg` que no es OLE da aviso.
fn nested_mail(file: &mut Cfb, att: &Attachment, ctx: &mut Ctx<'_>, depth: u32) -> Result<Option<Doc>, ConvertError> {
    let embedded = at(&att.storage, ATTACH_EMBEDDED);
    let is_embedded = file.is_storage(&embedded);
    let is_msg_file = !is_embedded && att.name.to_ascii_lowercase().ends_with(".msg");
    if !is_embedded && !is_msg_file {
        return Ok(None);
    }
    if depth >= MAX_MAIL_DEPTH {
        ctx.warn("msgAttachmentDepth");
        return Ok(None);
    }
    if is_embedded {
        return mail(file, &embedded, ctx, depth + 1).map(Some);
    }
    let Some(data) = stream_bytes(file, &at(&att.storage, ATTACH_DATA), ctx) else {
        return Ok(None);
    };
    ctx.add_bytes(data.len() as u64)?;
    let Ok(mut inner) = CompoundFile::open(Cursor::new(data)) else {
        ctx.warn("msgAttachmentUnreadable");
        return Ok(None);
    };
    mail(&mut inner, "", ctx, depth + 1).map(Some)
}

fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::{ConvertOptions, convert_file};

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn put(comp: &mut Cfb, path: &str, data: &[u8]) {
        let mut s = comp.create_new_stream(path).expect("stream");
        s.write_all(data).expect("write");
    }

    /// Correo mínimo con asunto y cuerpo y, opcionalmente, un adjunto `.msg` por valor.
    fn build_msg(subject: &str, attach: Option<(&str, Vec<u8>)>) -> Vec<u8> {
        let mut comp = CompoundFile::create(Cursor::new(Vec::new())).expect("cfb");
        put(&mut comp, "/__substg1.0_0037001F", &utf16(subject));
        put(
            &mut comp,
            "/__substg1.0_1000001F",
            &utf16(&format!("Cuerpo de {subject}")),
        );
        if let Some((name, data)) = attach {
            comp.create_storage("/__attach_00000000").expect("storage");
            put(&mut comp, "/__attach_00000000/__substg1.0_3707001F", &utf16(name));
            put(
                &mut comp,
                "/__attach_00000000/__substg1.0_37050003",
                &1i32.to_le_bytes(),
            );
            put(&mut comp, "/__attach_00000000/__substg1.0_37010102", &data);
        }
        comp.flush().expect("flush");
        comp.into_inner().into_inner()
    }

    fn convert_bytes(dir: &tempfile::TempDir, bytes: &[u8]) -> Result<crate::ConvertedFile, ConvertError> {
        let path = dir.path().join("correo.msg");
        std::fs::write(&path, bytes).expect("write");
        convert_file(&path, &ConvertOptions::default(), &AtomicBool::new(false))
    }

    #[test]
    fn msg_attached_as_msg_file_is_converted_under_its_own_heading() {
        let d = tempfile::tempdir().expect("tempdir");
        let inner = build_msg("Interno", None);
        let outer = build_msg("Externo", Some(("interno.msg", inner)));
        let out = convert_bytes(&d, &outer).expect("msg");
        assert!(out.markdown.starts_with("# Externo\n"), "{}", out.markdown);
        assert!(
            out.markdown.contains("## Adjuntos\n\n- interno.msg\n"),
            "{}",
            out.markdown
        );
        assert!(out.markdown.contains("### Adjunto: interno.msg"), "{}", out.markdown);
        assert!(out.markdown.contains("# Interno"), "{}", out.markdown);
        assert!(out.markdown.contains("Cuerpo de Interno"), "{}", out.markdown);
    }

    #[test]
    fn embedded_message_storage_is_converted() {
        let d = tempfile::tempdir().expect("tempdir");
        let mut comp = CompoundFile::create(Cursor::new(Vec::new())).expect("cfb");
        put(&mut comp, "/__substg1.0_0037001F", &utf16("Principal"));
        comp.create_storage("/__attach_00000000").expect("storage");
        put(
            &mut comp,
            "/__attach_00000000/__substg1.0_3707001F",
            &utf16("reenviado"),
        );
        comp.create_storage("/__attach_00000000/__substg1.0_3701000D")
            .expect("embedded");
        put(
            &mut comp,
            "/__attach_00000000/__substg1.0_3701000D/__substg1.0_0037001F",
            &utf16("Incrustado"),
        );
        put(
            &mut comp,
            "/__attach_00000000/__substg1.0_3701000D/__substg1.0_1000001F",
            &utf16("Texto incrustado"),
        );
        comp.flush().expect("flush");
        let bytes = comp.into_inner().into_inner();
        let out = convert_bytes(&d, &bytes).expect("msg");
        assert!(out.markdown.contains("### Adjunto: reenviado"), "{}", out.markdown);
        assert!(out.markdown.contains("# Incrustado"), "{}", out.markdown);
        assert!(out.markdown.contains("Texto incrustado"), "{}", out.markdown);
    }

    #[test]
    fn nesting_beyond_depth_limit_is_listed_not_converted() {
        let d = tempfile::tempdir().expect("tempdir");
        // Cinco niveles: Nivel0 ⊃ Nivel1 ⊃ Nivel2 ⊃ Nivel3 ⊃ Nivel4. Se convierten hasta Nivel3.
        let mut current = build_msg("Nivel4", None);
        for level in (0..4).rev() {
            current = build_msg(&format!("Nivel{level}"), Some(("siguiente.msg", current)));
        }
        let out = convert_bytes(&d, &current).expect("msg");
        assert!(out.markdown.contains("# Nivel3"), "{}", out.markdown);
        assert!(!out.markdown.contains("# Nivel4"), "{}", out.markdown);
        assert!(!out.markdown.contains("Cuerpo de Nivel4"), "{}", out.markdown);
        assert!(out.report.warnings.iter().any(|w| w == "msgAttachmentDepth"));
    }

    #[test]
    fn invalid_msg_attachment_is_listed_with_warning() {
        let d = tempfile::tempdir().expect("tempdir");
        let outer = build_msg("Externo", Some(("falso.msg", b"no es ole".to_vec())));
        let out = convert_bytes(&d, &outer).expect("msg");
        assert!(out.markdown.contains("- falso.msg"), "{}", out.markdown);
        assert!(out.report.warnings.iter().any(|w| w == "msgAttachmentUnreadable"));
    }
}
