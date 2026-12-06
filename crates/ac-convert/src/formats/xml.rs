//! XML: se reescribe con sangría (quick-xml) dentro de un bloque ```xml. Los DTD se rechazan.

use std::path::Path;

use quick_xml::Reader;
use quick_xml::Writer;
use quick_xml::events::Event;

use super::json::cap_output;
use super::{FormatReader, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding;
use crate::error::{corrupt, limit};
use crate::limits::MAX_XML_DEPTH;
use crate::model::{Block, Doc};

pub(crate) struct Xml;

impl FormatReader for Xml {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let cap = ctx.limits.max_xml_bytes;
        let bytes = read_capped(path, cap).map_err(|e| match e {
            ConvertError::TooLarge => limit("xmlBytes"),
            other => other,
        })?;
        let decoded = encoding::decode(&bytes);
        if decoded.lossy {
            ctx.warn("encodingLossy");
        }
        let pretty = pretty_xml(&decoded.text, ctx)?;
        let text = cap_output(pretty, ctx);
        let mut doc = Doc::default();
        doc.push(Block::Code { lang: "xml", text });
        Ok(doc)
    }
}

fn pretty_xml(text: &str, ctx: &Ctx<'_>) -> Result<String, ConvertError> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    let mut depth = 0usize;
    let mut events = 0usize;
    loop {
        events += 1;
        if events.is_multiple_of(4096) {
            ctx.check()?;
        }
        let event = reader.read_event().map_err(|e| corrupt(format_args!("xml: {e}")))?;
        match event {
            Event::Eof => break,
            Event::DocType(_) => return Err(limit("xmlEntities")),
            Event::Start(start) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err(limit("xmlDepth"));
                }
                writer
                    .write_event(Event::Start(start))
                    .map_err(|e| corrupt(format_args!("xml: {e}")))?;
            }
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                writer
                    .write_event(Event::End(end))
                    .map_err(|e| corrupt(format_args!("xml: {e}")))?;
            }
            other => writer
                .write_event(other)
                .map_err(|e| corrupt(format_args!("xml: {e}")))?,
        }
    }
    String::from_utf8(writer.into_inner()).map_err(|_| corrupt("xml: salida no UTF-8"))
}
