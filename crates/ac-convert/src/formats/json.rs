//! JSON: se muestra con sangría dentro de un bloque ```json. Salida limitada en tamaño.
//!
//! El orden de las claves es el del archivo (`preserve_order`) y los números se escriben tal cual
//! aparecen (`arbitrary_precision`: `1.10` sigue siendo `1.10`, no `1.1`). Las claves repetidas
//! en un mismo objeto avisan con `duplicateKeys`; como en el resto de parsers habituales, gana
//! el último valor.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};

use super::{FormatReader, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding;
use crate::error::corrupt;
use crate::limits::MAX_STRUCTURED_OUTPUT;
use crate::model::{Block, Doc};

pub(crate) struct Json;

impl FormatReader for Json {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        let decoded = encoding::decode(&bytes);
        if decoded.lossy {
            ctx.warn("encodingLossy");
        }
        let value: serde_json::Value =
            serde_json::from_str(&decoded.text).map_err(|e| corrupt(format_args!("json: {e}")))?;
        let mut duplicate = false;
        let mut de = serde_json::Deserializer::from_str(&decoded.text);
        Scan {
            duplicate: &mut duplicate,
        }
        .deserialize(&mut de)
        .map_err(|e| corrupt(format_args!("json: {e}")))?;
        if duplicate {
            ctx.warn("duplicateKeys");
        }
        ctx.check()?;
        let pretty = serde_json::to_string_pretty(&value).map_err(|e| corrupt(format_args!("json: {e}")))?;
        let text = cap_output(pretty, ctx);
        let mut doc = Doc::default();
        doc.push(Block::Code { lang: "json", text });
        Ok(doc)
    }
}

/// Recorre un JSON sin construir valores y marca `duplicate` si algún objeto repite una clave.
struct Scan<'a> {
    duplicate: &'a mut bool,
}

impl<'de> DeserializeSeed<'de> for Scan<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Scan<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("un valor JSON")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                *self.duplicate = true;
            }
            map.next_value_seed(Scan {
                duplicate: self.duplicate,
            })?;
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq
            .next_element_seed(Scan {
                duplicate: self.duplicate,
            })?
            .is_some()
        {}
        Ok(())
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
}

/// Recorta a un límite de caracteres válido y avisa si hubo recorte.
pub(crate) fn cap_output(mut text: String, ctx: &mut Ctx<'_>) -> String {
    if text.len() > MAX_STRUCTURED_OUTPUT {
        let mut cut = MAX_STRUCTURED_OUTPUT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        ctx.warn("outputTruncated");
    }
    text
}
