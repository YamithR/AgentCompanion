//! Texto: detección/conversión de codificación, finales de línea, plegado de
//! mayúsculas y diacríticos, orden natural y fragmentos de búsqueda.

use std::cmp::Ordering;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Familia de codificación detectada en un archivo de texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// UTF-8 inválido: se interpreta como Windows-1252.
    Windows1252,
}

/// Final de línea dominante de un texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEnding {
    Lf,
    CrLf,
    /// Sin saltos de línea: se respeta el texto tal cual llega.
    None,
}

/// Resultado de [`decode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub text: String,
    pub enc: TextEncoding,
    /// `true` si algún byte no se pudo representar (se sustituyó por U+FFFD): volver a codificar
    /// el texto **no** reproduciría el archivo original.
    pub lossy: bool,
}

/// Decodifica bytes de un archivo de texto: UTF-8 (quita BOM), UTF-16 LE/BE con BOM y,
/// si el UTF-8 sin BOM no es válido, Windows-1252 (sin pérdida). Informa si la conversión
/// tuvo pérdidas (UTF-8 con BOM inválido, UTF-16 con suplentes sueltos o longitud impar).
pub(crate) fn decode(bytes: &[u8]) -> Decoded {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(s) => Decoded {
                text: s.to_owned(),
                enc: TextEncoding::Utf8Bom,
                lossy: false,
            },
            Err(_) => Decoded {
                text: String::from_utf8_lossy(rest).into_owned(),
                enc: TextEncoding::Utf8Bom,
                lossy: true,
            },
        };
    }
    let utf16 = |rest: &[u8], enc: TextEncoding, unit: fn([u8; 2]) -> u16| {
        let (chunks, tail) = rest.as_chunks::<2>();
        let units: Vec<u16> = chunks.iter().map(|c| unit(*c)).collect();
        match String::from_utf16(&units) {
            Ok(text) => Decoded {
                text,
                enc,
                lossy: !tail.is_empty(),
            },
            Err(_) => Decoded {
                text: String::from_utf16_lossy(&units),
                enc,
                lossy: true,
            },
        }
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, TextEncoding::Utf16Le, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, TextEncoding::Utf16Be, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Decoded {
            text: s.to_owned(),
            enc: TextEncoding::Utf8,
            lossy: false,
        },
        Err(_) => {
            // Windows-1252 (WHATWG) asigna un carácter a cada byte: sin pérdida.
            let (s, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
            Decoded {
                text: s.into_owned(),
                enc: TextEncoding::Windows1252,
                lossy: false,
            }
        }
    }
}

/// Codifica `text` en la familia indicada. Si un texto no cabe en Windows-1252 se escribe
/// como UTF-8 con BOM (para que los editores lo detecten) en lugar de perder caracteres.
pub(crate) fn encode(text: &str, enc: TextEncoding) -> Vec<u8> {
    match enc {
        TextEncoding::Utf8 => text.as_bytes().to_vec(),
        TextEncoding::Utf8Bom => {
            let mut v = Vec::with_capacity(text.len() + 3);
            v.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            v.extend_from_slice(text.as_bytes());
            v
        }
        TextEncoding::Utf16Le => {
            let mut v = vec![0xFF, 0xFE];
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_le_bytes());
            }
            v
        }
        TextEncoding::Utf16Be => {
            let mut v = vec![0xFE, 0xFF];
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_be_bytes());
            }
            v
        }
        TextEncoding::Windows1252 => {
            let (bytes, _, had_errors) = encoding_rs::WINDOWS_1252.encode(text);
            if had_errors {
                encode(text, TextEncoding::Utf8Bom)
            } else {
                bytes.into_owned()
            }
        }
    }
}

/// Final de línea dominante (CRLF frente a LF sueltos).
pub(crate) fn detect_line_ending(text: &str) -> LineEnding {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    match (crlf, lf) {
        (0, 0) => LineEnding::None,
        (c, l) if c >= l => LineEnding::CrLf,
        _ => LineEnding::Lf,
    }
}

/// Normaliza los finales de línea de `text` al estilo indicado.
pub(crate) fn apply_line_ending(text: &str, le: LineEnding) -> String {
    match le {
        LineEnding::None => text.to_owned(),
        LineEnding::Lf => text.replace("\r\n", "\n"),
        LineEnding::CrLf => text.replace("\r\n", "\n").replace('\n', "\r\n"),
    }
}

/// Pliega un carácter: minúsculas + descomposición NFD sin marcas combinantes.
fn fold_char(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    for l in c.to_lowercase() {
        for d in std::iter::once(l).nfd() {
            if !is_combining_mark(d) {
                out.push(d);
            }
        }
    }
}

/// Texto plegado (insensible a mayúsculas y diacríticos): "Nominación" -> "nominacion".
pub(crate) fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        fold_char(c, &mut out);
    }
    out
}

/// Busca `folded_query` (ya plegada) en `text` sin distinguir mayúsculas ni diacríticos y
/// devuelve el índice de byte en `text` del carácter donde empieza la coincidencia.
pub(crate) fn find_folded(text: &str, folded_query: &str) -> Option<usize> {
    if folded_query.is_empty() {
        return None;
    }
    let mut folded = String::with_capacity(text.len());
    // Para cada byte de `folded`, byte de inicio del carácter original.
    let mut origin: Vec<usize> = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let before = folded.len();
        fold_char(c, &mut folded);
        origin.extend(std::iter::repeat_n(i, folded.len() - before));
    }
    folded.find(folded_query).map(|pos| origin[pos])
}

/// Fragmento de una sola línea (~80 caracteres) alrededor de `byte_pos` en `text`.
pub(crate) fn snippet(text: &str, byte_pos: usize) -> String {
    const BEFORE: usize = 30;
    const TOTAL: usize = 80;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let idx = chars.partition_point(|(b, _)| *b < byte_pos);
    let start = idx.saturating_sub(BEFORE);
    let end = (start + TOTAL).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let mut last_space = false;
    for &(_, c) in &chars[start..end] {
        if c.is_whitespace() || c.is_control() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    if end < chars.len() {
        out.push('…');
    }
    out.trim().to_owned()
}

/// Comparación natural, insensible a mayúsculas y diacríticos: "nota 2" < "nota 10".
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    natural_cmp_folded(&fold(a), &fold(b)).then_with(|| a.cmp(b))
}

fn natural_cmp_folded(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = take_digits(&mut ai);
                let nb = take_digits(&mut bi);
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| na.len().cmp(&nb.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut s = String::new();
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            s.push(c);
            it.next();
        } else {
            break;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_case_and_diacritics() {
        assert_eq!(fold("Nominación ÑANDÚ"), "nominacion nandu");
        assert_eq!(find_folded("La NOMINACIÓN final", "nominacion"), Some(3));
        let t = "ñu Nominación";
        let pos = find_folded(t, "nominacion").unwrap();
        assert_eq!(&t[pos..], "Nominación");
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["nota 10", "Nota 2", "nota 1", "árbol", "Zeta", "abeja"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["abeja", "árbol", "nota 1", "Nota 2", "nota 10", "Zeta"]);
    }

    #[test]
    fn line_endings() {
        assert_eq!(detect_line_ending("a\r\nb\r\nc\n"), LineEnding::CrLf);
        assert_eq!(detect_line_ending("a\nb\nc\r\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending("abc"), LineEnding::None);
        assert_eq!(apply_line_ending("a\nb\r\nc", LineEnding::CrLf), "a\r\nb\r\nc");
        assert_eq!(apply_line_ending("a\r\nb", LineEnding::Lf), "a\nb");
    }

    #[test]
    fn snippet_is_single_line() {
        let text = format!("{}\nlínea con PALABRA clave\r\n{}", "x".repeat(100), "y".repeat(100));
        let pos = find_folded(&text, "palabra").unwrap();
        let s = snippet(&text, pos);
        assert!(s.contains("PALABRA"));
        assert!(!s.contains('\n') && !s.contains('\r'));
        assert!(s.chars().count() <= 82);
    }

    #[test]
    fn cp1252_fallback_and_roundtrip() {
        let bytes = [b'c', b'a', b'f', 0xE9]; // "café" en Windows-1252
        let Decoded { text: s, enc, lossy } = decode(&bytes);
        assert_eq!(s, "café");
        assert_eq!(enc, TextEncoding::Windows1252);
        assert!(!lossy);
        assert_eq!(encode("café", enc), bytes);
        // Carácter no representable -> UTF-8 con BOM.
        assert_eq!(encode("日本", enc)[..3], [0xEF, 0xBB, 0xBF]);
    }

    #[test]
    fn lossy_decoding_is_reported() {
        // UTF-8 con BOM y un byte inválido.
        let d = decode(b"\xEF\xBB\xBFabc\xFFdef");
        assert_eq!((d.enc, d.lossy), (TextEncoding::Utf8Bom, true));
        assert!(!decode(b"\xEF\xBB\xBFabc").lossy);
        // UTF-16 LE: longitud impar (último byte suelto).
        let d = decode(&[0xFF, 0xFE, b'a', 0, b'b']);
        assert_eq!((d.text.as_str(), d.lossy), ("a", true));
        // UTF-16 LE: suplente alto sin pareja.
        let d = decode(&[0xFF, 0xFE, 0x3D, 0xD8, b'a', 0]);
        assert_eq!((d.enc, d.lossy), (TextEncoding::Utf16Le, true));
        // UTF-16 BE válido.
        assert!(!decode(&[0xFE, 0xFF, 0, b'a']).lossy);
        // Windows-1252 cubre todos los bytes, incluidos los no asignados (0x81, 0x8D…).
        let bytes = [b'x', 0x81, 0x8D, 0x8F, 0x90, 0x9D, 0xFF];
        let d = decode(&bytes);
        assert_eq!((d.enc, d.lossy), (TextEncoding::Windows1252, false));
        assert_eq!(encode(&d.text, d.enc), bytes, "ida y vuelta exacta");
    }
}
