//! Idiomas soportados (es/en), detección y resolución de la dirección de traducción.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

/// Idioma soportado por el traductor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Es,
    En,
}

impl Lang {
    /// Código ISO 639-1 en minúsculas.
    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
        }
    }

    /// El otro idioma del par.
    pub fn other(self) -> Lang {
        match self {
            Lang::Es => Lang::En,
            Lang::En => Lang::Es,
        }
    }

    /// Acepta `es`/`en` sin distinguir mayúsculas (y variantes como `en-US`, `es_CO`).
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase();
        let base = s.split(['-', '_']).next().unwrap_or("");
        match base {
            "es" => Some(Lang::Es),
            "en" => Some(Lang::En),
            _ => None,
        }
    }
}

impl std::fmt::Display for Lang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

static DETECTOR: LazyLock<whatlang::Detector> =
    LazyLock::new(|| whatlang::Detector::with_allowlist(vec![whatlang::Lang::Spa, whatlang::Lang::Eng]));

const ES_WORDS: &[&str] = &[
    "el", "la", "los", "las", "de", "del", "que", "y", "en", "un", "una", "por", "para", "con", "es", "está", "son",
    "se", "su", "al", "lo", "como", "pero", "muy", "favor", "buque", "puerto", "carga", "hola", "gracias", "buenos",
    "días", "hoy", "mañana", "llegada", "zarpe", "según", "también", "nosotros", "usted", "ustedes",
];
const EN_WORDS: &[&str] = &[
    "the", "of", "and", "to", "is", "are", "for", "with", "on", "at", "be", "this", "that", "please", "will", "has",
    "have", "was", "were", "from", "by", "it", "we", "you", "vessel", "port", "cargo", "hello", "thanks", "thank",
    "good", "morning", "today", "tomorrow", "arrival", "regards", "kindly", "advise", "noted", "an", "our", "your",
];

/// Puntuación de palabras vacías + caracteres exclusivos del español. Positivo = español.
fn stopword_score(text: &str) -> i32 {
    let mut score = 0i32;
    for ch in text.chars() {
        if matches!(
            ch,
            'ñ' | 'Ñ' | '¿' | '¡' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'Á' | 'É' | 'Í' | 'Ó' | 'Ú'
        ) {
            score += 2;
        }
    }
    for w in text.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()) {
        let w = w.to_lowercase();
        if ES_WORDS.contains(&w.as_str()) {
            score += 1;
        }
        if EN_WORDS.contains(&w.as_str()) {
            score -= 1;
        }
    }
    score
}

/// Detecta español o inglés. Devuelve `None` si el texto es demasiado corto o la detección no es fiable.
///
/// Combina `whatlang` (restringido a es/en) con un desempate por palabras vacías y caracteres exclusivos
/// del español, que es más robusto en frases cortas típicas de correos operativos.
pub fn detect(text: &str) -> Option<Lang> {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 4 {
        return None;
    }
    let sw = stopword_score(text);
    let sw_lang = match sw {
        s if s >= 2 => Some(Lang::Es),
        s if s <= -2 => Some(Lang::En),
        _ => None,
    };
    let wl = DETECTOR.detect(text).and_then(|info| {
        let lang = match info.lang() {
            whatlang::Lang::Spa => Lang::Es,
            whatlang::Lang::Eng => Lang::En,
            _ => return None,
        };
        Some((lang, info.confidence(), info.is_reliable()))
    });
    match (wl, sw_lang) {
        // whatlang fiable y sin contradicción fuerte de las palabras vacías.
        (Some((l, _, true)), sw_l) if letters >= 12 && (sw_l.is_none() || sw_l == Some(l) || sw.abs() < 3) => Some(l),
        (_, Some(l)) => Some(l),
        (Some((l, conf, _)), None) if letters >= 20 && conf >= 0.6 => Some(l),
        _ => None,
    }
}

/// Resultado de resolver la dirección de traducción.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub src: Lang,
    pub tgt: Lang,
    /// Idioma detectado (solo si el origen era `auto` y la detección fue fiable).
    pub detected: Option<Lang>,
}

/// Resuelve origen/destino a partir de la configuración (`auto`|`es`|`en`) y del texto.
///
/// - `src = auto`: se detecta el idioma. Si coincide con el destino, se **invierte** (se traduce al otro
///   idioma). Si no se puede detectar, se asume el idioma contrario al destino.
/// - `src` explícito igual al destino: el destino pasa a ser el otro idioma.
/// - Un destino inválido se trata como `en`; un origen inválido como `auto`.
pub fn resolve(src: &str, tgt: &str, text: &str) -> Resolution {
    let tgt = Lang::parse(tgt).unwrap_or(Lang::En);
    match Lang::parse(src) {
        Some(s) => Resolution {
            src: s,
            tgt: if s == tgt { s.other() } else { tgt },
            detected: None,
        },
        None => {
            let detected = detect(text);
            match detected {
                Some(d) if d == tgt => Resolution {
                    src: d,
                    tgt: d.other(),
                    detected,
                },
                Some(d) => Resolution { src: d, tgt, detected },
                None => Resolution {
                    src: tgt.other(),
                    tgt,
                    detected: None,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_serde() {
        assert_eq!(Lang::parse("ES"), Some(Lang::Es));
        assert_eq!(Lang::parse("en-US"), Some(Lang::En));
        assert_eq!(Lang::parse("auto"), None);
        assert_eq!(serde_json::to_string(&Lang::Es).unwrap(), "\"es\"");
        assert_eq!(serde_json::from_str::<Lang>("\"en\"").unwrap(), Lang::En);
    }

    #[test]
    fn detects_typical_sentences() {
        let es = [
            "El buque llegó al puerto esta mañana y comenzó la descarga.",
            "Por favor confirmar la hora de atraque.",
            "Buenos días, adjunto el documento solicitado.",
            "La carga está retenida en aduana.",
            "Favor enviar el NOR firmado.",
        ];
        let en = [
            "The vessel arrived at the port this morning and started discharging.",
            "Please confirm the berthing time.",
            "Good morning, please find attached the requested document.",
            "The cargo is being held at customs.",
            "Kindly send the signed NOR.",
        ];
        for t in es {
            assert_eq!(detect(t), Some(Lang::Es), "{t}");
        }
        for t in en {
            assert_eq!(detect(t), Some(Lang::En), "{t}");
        }
    }

    #[test]
    fn too_short_or_ambiguous_is_none() {
        assert_eq!(detect(""), None);
        assert_eq!(detect("OK"), None);
        assert_eq!(detect("12:00 COCTG"), None);
        assert_eq!(detect("ETA"), None);
    }

    #[test]
    fn resolve_auto_swaps_when_detected_equals_target() {
        let r = resolve("auto", "en", "The vessel arrived at the port this morning.");
        assert_eq!((r.src, r.tgt, r.detected), (Lang::En, Lang::Es, Some(Lang::En)));
        let r = resolve("auto", "en", "El buque llegó al puerto esta mañana.");
        assert_eq!((r.src, r.tgt, r.detected), (Lang::Es, Lang::En, Some(Lang::Es)));
        let r = resolve("auto", "es", "12345");
        assert_eq!((r.src, r.tgt, r.detected), (Lang::En, Lang::Es, None));
    }

    #[test]
    fn resolve_explicit() {
        let r = resolve("es", "en", "whatever");
        assert_eq!((r.src, r.tgt), (Lang::Es, Lang::En));
        let r = resolve("en", "en", "whatever");
        assert_eq!((r.src, r.tgt), (Lang::En, Lang::Es));
        let r = resolve("xx", "zz", "The vessel arrived at the port this morning.");
        assert_eq!((r.src, r.tgt), (Lang::En, Lang::Es));
    }
}
