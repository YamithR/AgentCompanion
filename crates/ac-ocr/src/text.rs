//! Normalización del texto reconocido.
//!
//! Reglas deterministas: se recortan los extremos de cada línea y se colapsan los espacios repetidos. Los
//! guiones de final de línea NO se eliminan por defecto: un guion puede ser parte del texto (rangos como
//! "enero-" / "junio", compuestos como "ISO-" / "compliant") y no hay forma de distinguirlo de una palabra
//! partida sin diccionario. Los números, los códigos IMO, los números de contenedor y las horas no se tocan.
//! [`join_hyphenated`] une las palabras partidas, pero es una operación con pérdida y se usa solo si el
//! llamador la pide explícitamente.

use crate::order::ordered_texts;
use crate::types::OcrPage;

/// Colapsa los espacios y tabuladores repetidos de una línea en uno solo y recorta sus extremos.
pub fn collapse_spaces(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Une palabras partidas con guion al final de línea. **Operación con pérdida**: el guion desaparece también
/// cuando era real, por ejemplo en un rango (`"de enero-" + "junio"` → `"de enerojunio"`) o en un compuesto
/// (`"ISO-" + "compliant"` → `"ISOcompliant"`). Por eso no la usan [`normalize_text`] ni [`page_text`].
///
/// Se une cuando la línea termina en `-` precedido de una letra y la siguiente empieza por una letra
/// minúscula: `"docu-"` + `"mento"` → `"documento"`. No se une si la siguiente empieza en mayúscula, en dígito
/// o en signo (`"IMO-"` + `"9321483"` queda intacto), ni si el guion va tras espacio o tras dígito.
pub fn join_hyphenated(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for line in lines {
        match out.last_mut() {
            Some(prev) if should_join(prev, line) => {
                prev.pop(); // quita el guion
                prev.push_str(line);
            }
            _ => out.push(line.clone()),
        }
    }
    out
}

fn should_join(prev: &str, next: &str) -> bool {
    let Some(stem) = prev.strip_suffix('-') else {
        return false;
    };
    let letter_before = stem.chars().last().is_some_and(char::is_alphabetic);
    let lower_after = next.chars().next().is_some_and(char::is_lowercase);
    letter_before && lower_after
}

/// Normaliza un bloque de texto: una entrada por línea y espacios colapsados. Las líneas vacías se eliminan.
/// No une palabras partidas con guion (ver el módulo).
pub fn normalize_text(text: &str) -> String {
    text.lines()
        .map(collapse_spaces)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Texto de una página en orden de lectura y normalizado, sin unir palabras partidas.
pub fn page_text(page: &OcrPage) -> String {
    ordered_texts(&page.lines)
        .into_iter()
        .map(collapse_spaces)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OcrLine, Rect};

    fn v(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn hyphen_joins_when_next_line_is_lowercase() {
        assert_eq!(join_hyphenated(&v(&["docu-", "mento final"])), v(&["documento final"]));
        // Cadena de tres líneas: cada guion de final de línea se quita al unir.
        assert_eq!(
            join_hyphenated(&v(&["trans-", "porte-", "marítimo"])),
            v(&["transportemarítimo"])
        );
        // Unión de dos líneas: el guion de la primera desaparece y el resto de la segunda se conserva.
        assert_eq!(
            join_hyphenated(&v(&["trans-", "porte marítimo"])),
            v(&["transporte marítimo"])
        );
    }

    #[test]
    fn hyphen_does_not_join_before_uppercase_or_digits() {
        assert_eq!(
            join_hyphenated(&v(&["Puerto-", "Valencia"])),
            v(&["Puerto-", "Valencia"])
        );
        assert_eq!(join_hyphenated(&v(&["IMO-", "9321483"])), v(&["IMO-", "9321483"]));
        assert_eq!(join_hyphenated(&v(&["Ref-", "-x"])), v(&["Ref-", "-x"]));
    }

    #[test]
    fn hyphen_needs_a_letter_before_it() {
        assert_eq!(
            join_hyphenated(&v(&["2026-", "12 de enero"])),
            v(&["2026-", "12 de enero"])
        );
        assert_eq!(
            join_hyphenated(&v(&["Entrada -", "salida"])),
            v(&["Entrada -", "salida"])
        );
    }

    #[test]
    fn line_without_hyphen_is_kept() {
        assert_eq!(join_hyphenated(&v(&["uno", "dos"])), v(&["uno", "dos"]));
    }

    #[test]
    fn collapse_repeated_spaces_and_tabs() {
        assert_eq!(collapse_spaces("  B/L   no.\t 123  "), "B/L no. 123");
        assert_eq!(collapse_spaces("   "), "");
    }

    #[test]
    fn normalize_drops_empty_lines_and_keeps_hyphens() {
        let text = "  Factura   nº 7 \n\n   docu-\nmento  de  carga \n";
        assert_eq!(normalize_text(text), "Factura nº 7\ndocu-\nmento de carga");
    }

    #[test]
    fn ranges_and_compounds_keep_their_hyphen() {
        // Un guion de final de línea puede ser un rango o un compuesto: nunca se borra en el texto normal.
        assert_eq!(
            normalize_text("Vigencia: de enero-\njunio de 2026"),
            "Vigencia: de enero-\njunio de 2026"
        );
        assert_eq!(normalize_text("ISO-\ncompliant"), "ISO-\ncompliant");
        assert_eq!(normalize_text("Lunes-\nviernes"), "Lunes-\nviernes");
    }

    #[test]
    fn join_hyphenated_is_explicitly_lossy() {
        // Opt-in: el llamador que sabe que el texto es prosa puede pedir la unión. Pierde el guion real.
        assert_eq!(
            join_hyphenated(&v(&["de enero-", "junio de 2026"])),
            v(&["de enerojunio de 2026"])
        );
    }

    #[test]
    fn numbers_imo_container_and_times_stay_intact() {
        let samples = [
            "IMO 9321483",
            "MSKU 1234567",
            "MSCU1234567",
            "14:30",
            "08.15h",
            "1.234,50 EUR",
            "2026-12-05",
            "ETA 05/12/2026 14:30 LT",
            "UN/LOCODE ESVLC",
        ];
        for s in samples {
            assert_eq!(normalize_text(s), s, "no debe cambiar: {s}");
        }
    }

    #[test]
    fn container_number_with_repeated_spaces_keeps_digits() {
        assert_eq!(normalize_text("MSKU   1234567  /  20GP"), "MSKU 1234567 / 20GP");
    }

    #[test]
    fn page_text_uses_reading_order() {
        let line = |t: &str, y: f32| OcrLine {
            text: t.to_owned(),
            bbox: Rect {
                x: 10.0,
                y,
                w: 100.0,
                h: 20.0,
            },
            confidence: 1.0,
        };
        let page = OcrPage {
            lines: vec![line("segunda", 40.0), line("primera", 10.0)],
            width: 200,
            height: 100,
            rotation_deg: 0,
        };
        assert_eq!(page_text(&page), "primera\nsegunda");
    }
}
