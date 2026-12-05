//! Segmentación que conserva la estructura exacta del texto.
//!
//! Cada [`Segment`] es `pre + body + post`, y la concatenación de todos los segmentos reproduce el texto
//! original **byte a byte** (líneas en blanco, sangrías, viñetas, `\r\n`, espacios entre oraciones).
//! Solo `body` se traduce; `pre`/`post` se copian tal cual al reensamblar.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// Fragmento de texto. `pre`/`post` son verbatim; `body` es lo traducible (si `translate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Sangría + viñeta/numeración (solo en el primer segmento de cada línea).
    pub pre: String,
    pub body: String,
    /// Espacios tras la oración y, en el último segmento de la línea, el salto de línea.
    pub post: String,
    /// `false` para cuerpos vacíos, solo números/puntuación, URL o correos (se copian sin traducir).
    pub translate: bool,
}

/// Viñetas y numeraciones al inicio de línea (siempre seguidas de espacio).
static BULLET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[\s&&[^\r\n]]*(?:(?:[-•*·–—▪◦‣>]|\d{1,3}[.)]|[A-Za-z][.)]|\(\d{1,3}\)|\([A-Za-z]\))[\s&&[^\r\n]]+)?")
        .expect("regex BULLET")
});

static URL_OR_EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\b(?:https?://|www\.)\S+|[\w.+-]+@[\w-]+(?:\.[\w-]+)+)").expect("regex URL_OR_EMAIL")
});

/// Abreviaturas españolas (en minúsculas, sin el punto final) que no cierran oración.
const ABBREVIATIONS_ES: &[&str] = &[
    "sr", "sra", "srta", "sres", "ud", "uds", "dr", "dra", "lic", "ing", "arq", "av", "avda", "cía", "cia", "dpto",
    "depto", "aprox", "etc", "pág", "pag", "núm", "num", "tel", "ref", "atte", "admón", "gral", "prof", "vd", "vds",
    "art", "cap", "fig", "máx", "max", "mín", "min", "ej", "p", "pp", "vol", "ed",
];

/// Abreviaturas inglesas (en minúsculas, sin el punto final) que no cierran oración.
const ABBREVIATIONS_EN: &[&str] = &[
    "mr", "mrs", "ms", "st", "no", "nos", "approx", "e.g", "i.e", "vs", "inc", "ltd", "co", "corp", "jr", "dept",
    "est", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "capt", "messrs",
    "attn", "pcs", "qty", "abt", "al", "gen", "gov", "mt", "mv",
];

/// `true` si `body` debe traducirse.
pub fn is_translatable(body: &str) -> bool {
    let without_links = URL_OR_EMAIL.replace_all(body, " ");
    // Al menos una palabra con dos letras seguidas.
    let mut run = 0usize;
    for ch in without_links.chars() {
        if ch.is_alphabetic() {
            run += 1;
            if run >= 2 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// Divide `text` en segmentos (ver documentación del módulo).
pub fn segment(text: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    for line in text.split_inclusive('\n') {
        let (content, ending) = if let Some(c) = line.strip_suffix("\r\n") {
            (c, "\r\n")
        } else if let Some(c) = line.strip_suffix('\n') {
            (c, "\n")
        } else {
            (line, "")
        };
        let lead_len = BULLET.find(content).map(|m| m.end()).unwrap_or(0);
        let (lead, rest) = content.split_at(lead_len);
        let core = rest.trim_end();
        let trail = &rest[core.len()..];
        if core.is_empty() {
            // Línea vacía o solo con viñeta/espacios.
            out.push(Segment {
                pre: content.to_string(),
                body: String::new(),
                post: ending.to_string(),
                translate: false,
            });
            continue;
        }
        let sentences = split_sentences(core);
        let n = sentences.len();
        for (i, (body, gap)) in sentences.into_iter().enumerate() {
            let pre = if i == 0 { lead.to_string() } else { String::new() };
            let post = if i + 1 == n {
                format!("{gap}{trail}{ending}")
            } else {
                gap.to_string()
            };
            out.push(Segment {
                pre,
                translate: is_translatable(body),
                body: body.to_string(),
                post,
            });
        }
    }
    out
}

/// Cuerpos traducibles, en orden.
pub fn translatable_bodies(segments: &[Segment]) -> Vec<&str> {
    segments
        .iter()
        .filter(|s| s.translate)
        .map(|s| s.body.as_str())
        .collect()
}

/// Reensambla el texto: cada segmento traducible toma la siguiente traducción (o su cuerpo original si
/// faltan traducciones); `pre`/`post` se copian verbatim.
pub fn reassemble(segments: &[Segment], translations: &[String]) -> String {
    let mut it = translations.iter();
    let mut out = String::with_capacity(segments.iter().map(|s| s.pre.len() + s.body.len() + s.post.len()).sum());
    for s in segments {
        out.push_str(&s.pre);
        if s.translate {
            match it.next() {
                Some(t) => out.push_str(t),
                None => out.push_str(&s.body),
            }
        } else {
            out.push_str(&s.body);
        }
        out.push_str(&s.post);
    }
    out
}

/// Divide una línea (sin espacios al final) en `(oración, espacios_siguientes)`.
fn split_sentences(line: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut start = 0usize; // byte
    let mut i = 0usize; // índice en chars
    while i < chars.len() {
        let (_, c) = chars[i];
        if matches!(c, '.' | '!' | '?' | '…') {
            // Agrupa terminadores y cierres: "?!", "...", ".)", ".»", ".\""
            let mut j = i + 1;
            while j < chars.len() && matches!(chars[j].1, '.' | '!' | '?' | '…') {
                j += 1;
            }
            while j < chars.len() && matches!(chars[j].1, '"' | '\'' | '”' | '’' | ')' | ']' | '»') {
                j += 1;
            }
            // Debe seguir espacio y luego un inicio de oración plausible.
            let mut k = j;
            while k < chars.len() && chars[k].1.is_whitespace() {
                k += 1;
            }
            let has_space = k > j;
            let starts_sentence = k < chars.len() && {
                let n = chars[k].1;
                n.is_uppercase() || n.is_ascii_digit() || matches!(n, '¿' | '¡' | '"' | '“' | '«' | '(' | '\'')
            };
            if has_space && starts_sentence && !(c == '.' && j == i + 1 && is_abbreviation(line, chars[i].0)) {
                let end_b = if j < chars.len() { chars[j].0 } else { line.len() };
                let next_b = chars[k].0;
                out.push((&line[start..end_b], &line[end_b..next_b]));
                start = next_b;
                i = k;
                continue;
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    out.push((&line[start..], ""));
    out
}

/// `true` si el punto en `dot` (byte) cierra una abreviatura o una inicial.
fn is_abbreviation(line: &str, dot: usize) -> bool {
    let before = &line[..dot];
    let word_start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace() || matches!(c, '(' | '"' | '“' | '«' | '¿' | '¡'))
        .map(|(b, c)| b + c.len_utf8())
        .unwrap_or(0);
    let word = &before[word_start..];
    if word.is_empty() {
        return false;
    }
    // Inicial ("J. Pérez") o abreviatura con puntos internos ("e.g", "U.S").
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    if letters == 1 && word.chars().all(|c| c.is_alphabetic()) && word.chars().all(char::is_uppercase) {
        return true;
    }
    if word.contains('.') && word.chars().all(|c| c.is_alphabetic() || c == '.') {
        return true;
    }
    let lower = word.to_lowercase();
    ABBREVIATIONS_ES.contains(&lower.as_str()) || ABBREVIATIONS_EN.contains(&lower.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn concat(segs: &[Segment]) -> String {
        segs.iter().map(|s| format!("{}{}{}", s.pre, s.body, s.post)).collect()
    }

    fn bodies(segs: &[Segment]) -> Vec<&str> {
        segs.iter()
            .filter(|s| !s.body.is_empty())
            .map(|s| s.body.as_str())
            .collect()
    }

    #[test]
    fn keeps_structure_and_bullets() {
        let t = "Estimado capitán:\r\n\r\n  - Primer punto.\n  • Segundo punto\n1. Tercero\n\n\tFin.   \n";
        let segs = segment(t);
        assert_eq!(concat(&segs), t);
        assert_eq!(
            bodies(&segs),
            vec!["Estimado capitán:", "Primer punto.", "Segundo punto", "Tercero", "Fin."]
        );
        let bullet = segs.iter().find(|s| s.body == "Primer punto.").unwrap();
        assert_eq!(bullet.pre, "  - ");
        let numbered = segs.iter().find(|s| s.body == "Tercero").unwrap();
        assert_eq!(numbered.pre, "1. ");
    }

    #[test]
    fn splits_sentences_but_not_abbreviations_or_numbers() {
        let t = "El Sr. Pérez llegó a las 06:00. La carga es de aprox. 1.5 toneladas. ¿Confirma? Sí.";
        let segs = segment(t);
        assert_eq!(concat(&segs), t);
        assert_eq!(
            bodies(&segs),
            vec![
                "El Sr. Pérez llegó a las 06:00.",
                "La carga es de aprox. 1.5 toneladas.",
                "¿Confirma?",
                "Sí."
            ]
        );
        let t = "Please see No. 5 and e.g. Ud. Smith. Vessel ETA 12.5 hrs. Thanks!";
        let segs = segment(t);
        assert_eq!(concat(&segs), t);
        assert_eq!(
            bodies(&segs),
            vec![
                "Please see No. 5 and e.g. Ud. Smith.",
                "Vessel ETA 12.5 hrs.",
                "Thanks!"
            ]
        );
        // Inicial de nombre.
        let segs = segment("Contact J. Smith today. Done.");
        assert_eq!(bodies(&segs), vec!["Contact J. Smith today.", "Done."]);
    }

    #[test]
    fn non_translatable_bodies() {
        assert!(!is_translatable("12:00 / 1.500,00"));
        assert!(!is_translatable("https://example.com/a?b=c"));
        assert!(!is_translatable("ops@example.com"));
        assert!(!is_translatable("- - -"));
        assert!(is_translatable("Hola"));
        let segs = segment("Hola.\n12345\nhttps://example.com\n");
        assert_eq!(segs.iter().filter(|s| s.translate).count(), 1);
    }

    #[test]
    fn reassemble_replaces_only_translatable() {
        let t = "  - Hola mundo.  Adiós.\n\n42\n";
        let segs = segment(t);
        let n = translatable_bodies(&segs).len();
        assert_eq!(n, 2);
        let out = reassemble(&segs, &["Hello world.".into(), "Bye.".into()]);
        assert_eq!(out, "  - Hello world.  Bye.\n\n42\n");
        // Faltan traducciones: se conserva el original.
        assert_eq!(reassemble(&segs, &[]), t);
    }

    fn piece() -> impl Strategy<Value = String> {
        prop_oneof![
            Just(" ".to_string()),
            Just("  ".to_string()),
            Just("\t".to_string()),
            Just("\n".to_string()),
            Just("\r\n".to_string()),
            Just("\n\n".to_string()),
            Just("- ".to_string()),
            Just("• ".to_string()),
            Just("1. ".to_string()),
            Just("12) ".to_string()),
            Just(". ".to_string()),
            Just("? ".to_string()),
            Just("Sr. ".to_string()),
            Just("06:00".to_string()),
            Just("1.5".to_string()),
            Just("IMO 1234567".to_string()),
            Just("https://x.y/z".to_string()),
            "[A-Za-zñáéíóú]{1,8}",
            "[0-9]{1,4}",
            "[.,;:!?¿¡()\"«»…-]{1,2}",
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

        #[test]
        fn roundtrip_is_exact(parts in proptest::collection::vec(piece(), 0..40)) {
            let text: String = parts.concat();
            let segs = segment(&text);
            prop_assert_eq!(concat(&segs), text.clone());
            prop_assert_eq!(reassemble(&segs, &[]), text.clone());
            // Identidad con traducciones = cuerpos.
            let ids: Vec<String> = translatable_bodies(&segs).iter().map(|s| s.to_string()).collect();
            prop_assert_eq!(reassemble(&segs, &ids), text.clone());
            // Sustituir cuerpos conserva exactamente el esqueleto de espacios/saltos/viñetas.
            let xs: Vec<String> = ids.iter().map(|_| "X".to_string()).collect();
            let out = reassemble(&segs, &xs);
            let skel = |s: &[Segment], body: &dyn Fn(&Segment) -> String| -> String {
                s.iter().map(|g| format!("{}{}{}", g.pre, body(g), g.post)).collect()
            };
            prop_assert_eq!(out, skel(&segs, &|g: &Segment| if g.translate { "X".into() } else { g.body.clone() }));
            for s in &segs {
                prop_assert!(s.body.trim() == s.body, "body con espacios: {:?}", s.body);
                prop_assert!(!s.body.contains('\n'));
            }
        }
    }
}
