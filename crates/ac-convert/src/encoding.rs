//! Detección de codificación de textos: UTF-8 (con o sin BOM), UTF-16 LE/BE con BOM y
//! Windows-1252 como respaldo cuando el UTF-8 no es válido. Adaptado de `ac-clipnotes`.

/// Texto decodificado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub(crate) text: String,
    /// `true` si hubo bytes sin representación (U+FFFD o UTF-16 truncado).
    pub(crate) lossy: bool,
}

/// Decodifica los bytes de un archivo de texto.
pub(crate) fn decode(bytes: &[u8]) -> Decoded {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(s) => Decoded {
                text: s.to_owned(),
                lossy: false,
            },
            Err(_) => Decoded {
                text: String::from_utf8_lossy(rest).into_owned(),
                lossy: true,
            },
        };
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Decoded {
            text: s.to_owned(),
            lossy: false,
        },
        Err(_) => {
            // Windows-1252 asigna un carácter a cada byte: sin pérdida.
            let (s, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
            Decoded {
                text: s.into_owned(),
                lossy: false,
            }
        }
    }
}

fn decode_utf16(rest: &[u8], unit: fn([u8; 2]) -> u16) -> Decoded {
    let (chunks, tail) = rest.as_chunks::<2>();
    let units: Vec<u16> = chunks.iter().map(|c| unit(*c)).collect();
    match String::from_utf16(&units) {
        Ok(text) => Decoded {
            text,
            lossy: !tail.is_empty(),
        },
        Err(_) => Decoded {
            text: String::from_utf16_lossy(&units),
            lossy: true,
        },
    }
}

/// Texto UTF-16LE de un flujo de Outlook (sin el NUL final).
pub(crate) fn utf16le_to_string(bytes: &[u8]) -> String {
    let (chunks, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = chunks.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_bom_is_stripped() {
        let d = decode(&[0xEF, 0xBB, 0xBF, b'h', b'i']);
        assert_eq!(
            d,
            Decoded {
                text: "hi".into(),
                lossy: false
            }
        );
    }

    #[test]
    fn utf16_le_and_be_round_trip() {
        let text = "Año ✓";
        let mut le = vec![0xFF, 0xFE];
        let mut be = vec![0xFE, 0xFF];
        for u in text.encode_utf16() {
            le.extend_from_slice(&u.to_le_bytes());
            be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode(&le).text, text);
        assert_eq!(decode(&be).text, text);
        assert!(!decode(&le).lossy);
    }

    #[test]
    fn windows_1252_fallback_keeps_accents() {
        let d = decode(&[b'a', 0xF1, b'o', 0x80]);
        assert_eq!(d.text, "año€");
        assert!(!d.lossy);
    }
}
