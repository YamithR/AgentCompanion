//! Términos protegidos: se sustituyen por marcadores antes de traducir y se restauran después.
//!
//! **Formato del marcador: `<n>`** (p. ej. `<0>`, `<1>`). Elegido midiendo OPUS-MT (worker `mt`,
//! CTranslate2 int8) con 48 frases marítimas es→en y en→es, de 1 a 5 marcadores por frase, índices ≥ 10
//! y marcadores al inicio/final: `<n>` 48/48 y `[n]` 48/48 sobreviven intactos; `{n}` 47/48, `ZZnZ`
//! 47/48, `[[n]]` 22/24, `__Tn__` 22/24, `#n#` 23/24, `§n` 20/24, `XTn` 24/24 (pero reordena el término
//! como adjetivo) y `⟦n⟧` 0/24 (fuera del vocabulario SentencePiece → `⁇`). Se prefirió `<n>` a `[n]`
//! porque `[1]` es habitual en textos (referencias) y `<n>` mantuvo mejor la posición del término.
//!
//! Si el texto original ya contiene algo con forma de marcador (`<3>`), se protege también, de modo que
//! nunca se confunde con uno nuestro.

use std::sync::LazyLock;

use regex::Regex;

/// Lista marítima incorporada: siglas que nunca se traducen, aunque el texto esté en mayúsculas.
pub const MARITIME_TERMS: &[&str] = &[
    "IMO",
    "B/L",
    "BL",
    "BLs",
    "ETA",
    "ETB",
    "ETD",
    "ETC",
    "ETS",
    "ATA",
    "ATB",
    "ATD",
    "NOR",
    "SOF",
    "LOI",
    "CP",
    "C/P",
    "DWT",
    "GRT",
    "NRT",
    "GT",
    "NT",
    "TEU",
    "TEUs",
    "FEU",
    "MT",
    "MV",
    "M/V",
    "M/T",
    "POL",
    "POD",
    "ISPS",
    "SOLAS",
    "MARPOL",
    "LOA",
    "ROB",
    "HFO",
    "VLSFO",
    "MGO",
    "IFO",
    "FOB",
    "CIF",
    "CFR",
    "FAS",
    "DAP",
    "DDP",
    "EXW",
    "SHINC",
    "SHEX",
    "WWD",
    "WIBON",
    "WIPON",
    "WCCON",
    "PDA",
    "FDA",
    "COA",
    "BIMCO",
    "P&I",
    "LAYCAN",
    "UTC",
    "LT",
    "AIS",
    "VHF",
    "NM",
    "ETR",
    "PNI",
    "HSE",
    "MSDS",
    "DG",
    "IMDG",
    "UN/LOCODE",
    "LOCODE",
];

/// Marcador para el índice `i`.
pub fn placeholder(i: usize) -> String {
    format!("<{i}>")
}

/// Marcadores tal como pueden volver del motor: `<0>`, `< 0 >`, `＜0＞`, `&lt;0&gt;`.
static PLACEHOLDER_OUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:<|＜|&lt;)\s*(\d{1,3})\s*(?:>|＞|&gt;)").expect("regex PLACEHOLDER_OUT"));

/// Patrones incorporados, por prioridad (menor = más prioritario en empates).
static BUILTIN: LazyLock<Vec<(u8, Regex)>> = LazyLock::new(|| {
    let units = SYMBOL_UNITS;
    let pats: Vec<(u8, String)> = vec![
        // Algo con forma de marcador en el original.
        (0, r"<\s*\d{1,3}\s*>".into()),
        // URL y correos.
        (1, r#"(?i)\b(?:https?://|www\.)[^\s<>"]*[^\s<>".,;:!?)\]]"#.into()),
        (1, r"(?i)\b[\w.+-]+@[\w-]+(?:\.[\w-]+)+\b".into()),
        // IMO 1234567 / IMO No. 1234567 / IMO: 1234567
        (2, r"\bIMO(?:\s*(?:No\.?|Nr\.?|N[°º]|#))?[\s:.\-]*\d{7}\b".into()),
        // Contenedor ISO 6346: ABCU1234567 (con espacios/guion opcionales).
        (2, r"\b[A-Z]{3}[UJZ][\s\-]?\d{6}[\s\-]?\d\b".into()),
        // Prefijo de buque + nombre (palabras en mayúscula inicial, hasta 4).
        (
            3,
            r"\b(?:M/V|M/T|MV|MT|M\.V\.|M\.T\.|SS|MS)\s+\p{Lu}[\p{L}\p{N}'\-]*(?:\s+\p{Lu}[\p{L}\p{N}'\-]*){0,3}"
                .into(),
        ),
        // Fechas numéricas y horas.
        (4, r"\b\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2})?Z?)?\b".into()),
        (4, r"\b\d{1,2}[/.\-]\d{1,2}[/.\-]\d{2,4}\b".into()),
        (
            4,
            r"\b\d{1,2}:\d{2}(?::\d{2})?(?:\s?(?:hrs|hr|h|LT|UTC|GMT|Z)\b)?".into(),
        ),
        (4, r"\b\d{4}\s?(?:hrs|LT|UTC|GMT)\b".into()),
        // Cantidades con unidad: 25,000 MT / 12.5 kn / 1.200 toneladas
        (5, format!(r"\b\d{{1,3}}(?:[.,]\d{{3}})*(?:[.,]\d+)?\s?{units}\b")),
        (5, format!(r"\b\d+(?:[.,]\d+)?\s?{units}\b")),
        (5, r"\b\d+(?:[.,]\d+)?\s?%".into()),
    ];
    pats.into_iter()
        .map(|(p, s)| {
            (
                p,
                Regex::new(&s).unwrap_or_else(|e| panic!("regex incorporada inválida {s}: {e}")),
            )
        })
        .collect()
});

/// Unidades que son símbolos o abreviaturas neutras (iguales en es y en): se congelan junto al número.
const SYMBOL_UNITS: &str =
    r"(?:MTs?|mts|TM|t|kn|kts|NM|nm|cbm|CBM|m3|m³|TEUs?|FEUs?|DWT|GRT|NRT|kg|kgs|lbs?|m|cm|mm|ft|bbls?|hrs?|USD|EUR)";

/// Cantidad seguida de una unidad que es **palabra** del idioma (toneladas/tons, nudos/knots, horas/hours,
/// días/days): solo se congela el número (grupo 1) para que la unidad sí se traduzca. Congelar
/// «25 nudos» dejaba «wind 25 nudos» en una traducción es→en.
static WORD_UNIT_QTY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(\d{1,3}(?:[.,]\d{3})+(?:[.,]\d+)?|\d+(?:[.,]\d+)?)\s?(?:tons?|tonnes?|toneladas?|knots?|nudos?|hours?|horas?|days?|días?)\b",
    )
    .expect("regex WORD_UNIT_QTY")
});

/// Palabras comunes que se escriben en mayúsculas por énfasis o como encabezado («NOTA:», «favor NO
/// enviar», «ASUNTO:») y que sí deben traducirse: la heurística genérica de siglas las ignora. Congelar
/// «NO» convertía «favor NO enviar» en «please send NO documents» (sentido invertido).
const CAPS_STOPWORDS: &[&str] = &[
    // es
    "A", "AL", "AHORA", "ANTES", "ASUNTO", "AVISO", "ATTE", "CON", "DE", "DEL", "EL", "EN", "ES", "ESTA", "ESTE",
    "FAVOR", "HOY", "LA", "LAS", "LO", "LOS", "MAS", "MUY", "NADA", "NO", "NOTA", "NUNCA", "OJO", "PARA", "POR", "QUE",
    "SI", "SIN", "SOLO", "TODO", "TODOS", "UN", "UNA", "YA", "Y", "O", "PRONTO", "MAÑANA", "AYER", "LISTO", "OK",
    // en
    "AND", "ALL", "ARE", "AT", "ASAP", "ATTN", "BE", "BY", "DO", "DONT", "FOR", "FROM", "HOLD", "IF", "IN", "IS", "IT",
    "MUST", "NEVER", "NEW", "NOT", "NOTE", "NOW", "OF", "ON", "ONLY", "OR", "PLEASE", "READY", "STOP", "THE", "TO",
    "TODAY", "URGENT", "WITH", "YES", "YOU",
];

/// Siglas en mayúsculas de 2–6 caracteres (con `/` o `&` internos: `B/L`, `P&I`).
static ALL_CAPS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z][A-Z0-9]{1,5}(?:[/&][A-Z0-9]{1,6})?\b").expect("regex ALL_CAPS"));

static KNOWN_TERMS: LazyLock<Regex> = LazyLock::new(|| {
    let mut terms: Vec<&str> = MARITIME_TERMS.to_vec();
    terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
    let alts: Vec<String> = terms.iter().map(|t| bounded(t)).collect();
    Regex::new(&format!("(?:{})", alts.join("|"))).expect("regex KNOWN_TERMS")
});

/// `\b` solo en los extremos que son caracteres de palabra.
fn bounded(term: &str) -> String {
    let esc = regex::escape(term);
    let first_word = term.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_');
    let last_word = term.chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_');
    format!(
        "{}{}{}",
        if first_word { r"\b" } else { "" },
        esc,
        if last_word { r"\b" } else { "" }
    )
}

/// Un término enmascarado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskEntry {
    /// Texto original del término.
    pub original: String,
    /// Posición relativa del marcador en el texto enmascarado (0..=1000, por mil), para reinsertarlo si
    /// el motor lo pierde.
    pub rel_pos_permille: u32,
}

/// Correspondencia marcador → término de un texto enmascarado.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaskMap {
    pub entries: Vec<MaskEntry>,
}

/// Resultado de restaurar los términos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmasked {
    pub text: String,
    /// Índices de marcadores que el motor perdió (reinsertados en su posición relativa).
    pub lost: Vec<usize>,
    /// Marcadores duplicados o desconocidos que se eliminaron.
    pub stray: usize,
}

impl MaskMap {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Restaura los términos en `translated`, tolerando espacios dentro del marcador (`< 0 >`), variantes
    /// de ancho completo y HTML escapado. Los marcadores perdidos se reinsertan en su posición relativa
    /// original (en un límite de palabra) y se informan en [`Unmasked::lost`].
    pub fn unmask(&self, translated: &str) -> Unmasked {
        let mut used = vec![false; self.entries.len()];
        let mut stray = 0usize;
        let mut out = String::with_capacity(translated.len() + 32);
        let mut last = 0usize;
        for caps in PLACEHOLDER_OUT.captures_iter(translated) {
            let m = caps.get(0).expect("grupo 0");
            out.push_str(&translated[last..m.start()]);
            last = m.end();
            let idx: Option<usize> = caps.get(1).and_then(|d| d.as_str().parse().ok());
            match idx {
                Some(i) if i < self.entries.len() && !used[i] => {
                    used[i] = true;
                    out.push_str(&self.entries[i].original);
                }
                _ => {
                    stray += 1;
                    // Evita dejar dos espacios donde estaba el marcador sobrante.
                    let rest = &translated[last..];
                    let rest_starts_gap = rest.is_empty()
                        || rest.starts_with(|c: char| {
                            c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')')
                        });
                    if out.ends_with(' ') && rest_starts_gap {
                        out.pop();
                    }
                }
            }
        }
        out.push_str(&translated[last..]);

        let mut lost = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if !used[i] {
                lost.push(i);
                out = insert_at_relative(&out, &e.original, e.rel_pos_permille);
            }
        }
        Unmasked { text: out, lost, stray }
    }
}

/// Inserta `term` cerca de la posición relativa `permille`, en el límite de palabra más próximo.
fn insert_at_relative(text: &str, term: &str, permille: u32) -> String {
    if text.is_empty() {
        return term.to_string();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let target = ((permille.min(1000) as usize) * n).div_ceil(1000).min(n);
    if target == 0 {
        return format!("{term} {text}");
    }
    if target >= n {
        // Al final, pero antes de la puntuación final si la hay.
        let trimmed = text.trim_end_matches(['.', '!', '?', '…', ':', ';']);
        let tail = &text[trimmed.len()..];
        let sep = if trimmed.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        return format!("{trimmed}{sep}{term}{tail}");
    }
    // Límite de palabra más cercano (espacio) a `target`.
    let mut best: Option<usize> = None;
    for d in 0..n {
        for cand in [target.checked_sub(d), Some(target + d)].into_iter().flatten() {
            if cand < n && chars[cand].1 == ' ' {
                best = Some(cand);
                break;
            }
        }
        if best.is_some() {
            break;
        }
    }
    match best {
        Some(ci) => {
            let b = chars[ci].0;
            format!("{} {}{}", &text[..b], term, &text[b..])
        }
        None => format!("{text} {term}"),
    }
}

/// Protector de términos: lista del usuario + patrones marítimos incorporados.
#[derive(Debug, Clone)]
pub struct TermProtector {
    user: Option<Regex>,
}

impl Default for TermProtector {
    fn default() -> Self {
        Self::new::<&str>(&[])
    }
}

impl TermProtector {
    /// `user_terms`: `settings.translator.protected_terms` (sin distinguir mayúsculas; se conserva el
    /// texto original). Los vacíos se ignoran.
    pub fn new<S: AsRef<str>>(user_terms: &[S]) -> Self {
        let mut terms: Vec<&str> = user_terms
            .iter()
            .map(|s| s.as_ref().trim())
            .filter(|s| !s.is_empty())
            .collect();
        terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
        terms.dedup();
        let user = if terms.is_empty() {
            None
        } else {
            let alts: Vec<String> = terms.iter().map(|t| bounded(t)).collect();
            Regex::new(&format!("(?i)(?:{})", alts.join("|"))).ok()
        };
        Self { user }
    }

    /// Sustituye los términos protegidos por `<0>`, `<1>`…
    pub fn mask(&self, text: &str) -> (String, MaskMap) {
        // (inicio, fin, prioridad)
        let mut spans: Vec<(usize, usize, u8)> = Vec::new();
        if let Some(re) = &self.user {
            spans.extend(re.find_iter(text).map(|m| (m.start(), m.end(), 0)));
        }
        for (prio, re) in BUILTIN.iter() {
            spans.extend(re.find_iter(text).map(|m| (m.start(), m.end(), *prio)));
        }
        spans.extend(
            WORD_UNIT_QTY
                .captures_iter(text)
                .filter_map(|c| c.get(1))
                .map(|m| (m.start(), m.end(), 5)),
        );
        spans.extend(KNOWN_TERMS.find_iter(text).map(|m| (m.start(), m.end(), 6)));
        if !is_shouting(text) {
            spans.extend(
                ALL_CAPS
                    .find_iter(text)
                    .filter(|m| m.as_str().chars().filter(|c| c.is_ascii_uppercase()).count() >= 2)
                    .filter(|m| !CAPS_STOPWORDS.contains(&m.as_str()))
                    .map(|m| (m.start(), m.end(), 7)),
            );
        }
        // El más a la izquierda; en empate, el más largo; luego la prioridad.
        spans.sort_by(|a, b| a.0.cmp(&b.0).then((b.1 - b.0).cmp(&(a.1 - a.0))).then(a.2.cmp(&b.2)));
        let mut chosen: Vec<(usize, usize)> = Vec::new();
        let mut cursor = 0usize;
        for (s, e, _) in spans {
            if s >= cursor && e > s {
                chosen.push((s, e));
                cursor = e;
            }
        }
        if chosen.is_empty() {
            return (text.to_string(), MaskMap::default());
        }
        let mut masked = String::with_capacity(text.len());
        let mut originals = Vec::with_capacity(chosen.len());
        let mut positions = Vec::with_capacity(chosen.len());
        let mut last = 0usize;
        for (i, (s, e)) in chosen.into_iter().enumerate() {
            masked.push_str(&text[last..s]);
            positions.push(masked.chars().count());
            masked.push_str(&placeholder(i));
            originals.push(text[s..e].to_string());
            last = e;
        }
        masked.push_str(&text[last..]);
        let total = masked.chars().count().max(1);
        let entries = originals
            .into_iter()
            .zip(positions)
            .map(|(original, pos)| MaskEntry {
                original,
                rel_pos_permille: ((pos * 1000) / total) as u32,
            })
            .collect();
        (masked, MaskMap { entries })
    }
}

/// `true` si el texto parece escrito todo en mayúsculas (≥ 3 palabras y ≥ 70 % en mayúsculas): en ese
/// caso solo se protegen las siglas conocidas, no cualquier palabra en mayúsculas.
fn is_shouting(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| w.chars().count() >= 2)
        .collect();
    if words.len() < 3 {
        return false;
    }
    let upper = words.iter().filter(|w| w.chars().all(|c| c.is_uppercase())).count();
    upper * 10 >= words.len() * 7
}

/// `true` si al quitar los marcadores no queda nada que traducir (p. ej. el texto era solo `COCTG`).
pub fn only_placeholders(masked: &str) -> bool {
    !crate::segment::is_translatable(&PLACEHOLDER_OUT.replace_all(masked, " "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn originals(m: &MaskMap) -> Vec<&str> {
        m.entries.iter().map(|e| e.original.as_str()).collect()
    }

    #[test]
    fn masks_maritime_patterns() {
        let p = TermProtector::default();
        let (masked, map) = p.mask(
            "El MV ATLANTIC STAR (IMO 9876543) cargó 25,000 MT en COCTG; ETA 12/05/2026 06:00 LT, velocidad 12.5 kn. Contenedor ABCU1234567, B/L pendiente.",
        );
        assert_eq!(
            originals(&map),
            vec![
                "MV ATLANTIC STAR",
                "IMO 9876543",
                "25,000 MT",
                "COCTG",
                "ETA",
                "12/05/2026",
                "06:00 LT",
                "12.5 kn",
                "ABCU1234567",
                "B/L"
            ]
        );
        assert!(
            masked.starts_with(
                "El <0> (<1>) cargó <2> en <3>; <4> <5> <6>, velocidad <7>. Contenedor <8>, <9> pendiente."
            )
        );
    }

    #[test]
    fn user_terms_case_insensitive_and_longest_first() {
        let p = TermProtector::new(&["Puerto Bahía", "bahía", "  "]);
        let (masked, map) = p.mask("Llegamos a puerto bahía y luego a Bahía.");
        assert_eq!(originals(&map), vec!["puerto bahía", "Bahía"]);
        assert_eq!(masked, "Llegamos a <0> y luego a <1>.");
    }

    #[test]
    fn shouting_text_only_masks_known_terms() {
        let p = TermProtector::default();
        let (masked, map) = p.mask("FAVOR CONFIRMAR ETA DEL BUQUE HOY");
        assert_eq!(originals(&map), vec!["ETA"]);
        assert_eq!(masked, "FAVOR CONFIRMAR <0> DEL BUQUE HOY");
    }

    #[test]
    fn literal_placeholder_in_source_is_protected() {
        let p = TermProtector::default();
        let (masked, map) = p.mask("Ver nota <3> y continuar");
        assert_eq!(originals(&map), vec!["<3>"]);
        assert_eq!(masked, "Ver nota <0> y continuar");
        let u = map.unmask("See note <0> and continue");
        assert_eq!(u.text, "See note <3> and continue");
        assert!(u.lost.is_empty());
    }

    #[test]
    fn unmask_tolerates_spacing_and_escapes() {
        let p = TermProtector::default();
        let (_m, map) = p.mask("El MV NORDIC SEA llega a COCTG el 12/05/2026.");
        let u = map.unmask("The < 0 > arrives at &lt;1&gt; on ＜2＞.");
        assert_eq!(u.text, "The MV NORDIC SEA arrives at COCTG on 12/05/2026.");
        assert!(u.lost.is_empty());
        assert_eq!(u.stray, 0);
    }

    #[test]
    fn lost_placeholder_is_reinserted_and_reported() {
        let p = TermProtector::default();
        let (masked, map) = p.mask("Favor enviar el NOR firmado hoy.");
        assert_eq!(masked, "Favor enviar el <0> firmado hoy.");
        let u = map.unmask("Please send the signed today.");
        assert_eq!(u.lost, vec![0]);
        assert!(u.text.contains("NOR"), "{}", u.text);
        assert_eq!(u.text.matches("NOR").count(), 1);
        assert_eq!(u.text, "Please send the NOR signed today.");
        // Sin espacios cerca: se añade al final.
        let (_m, map) = p.mask("Recibido. COCTG");
        let u = map.unmask("Received.");
        assert_eq!(u.text, "Received. COCTG");
        // Posición relativa: límite de palabra más cercano.
        let (_m, map) = p.mask("Llegó el NOR");
        let u = map.unmask("The arrived.");
        assert_eq!(u.text, "The NOR arrived.");
    }

    #[test]
    fn duplicated_and_unknown_placeholders_are_dropped() {
        let p = TermProtector::default();
        let (_m, map) = p.mask("Contenedor ABCU1234567 listo");
        let u = map.unmask("Container <0> <0> ready <7>");
        assert_eq!(u.text, "Container ABCU1234567 ready");
        assert_eq!(u.stray, 2);
    }

    #[test]
    fn only_placeholders_detection() {
        let p = TermProtector::default();
        let (m, _) = p.mask("COCTG");
        assert!(only_placeholders(&m));
        let (m, _) = p.mask("ETA COCTG 06:00");
        assert!(only_placeholders(&m));
        let (m, _) = p.mask("ETA COCTG mañana");
        assert!(!only_placeholders(&m));
    }

    #[test]
    fn word_units_are_translatable_only_number_is_frozen() {
        let p = TermProtector::default();
        let (m, map) = p.mask("1.250 toneladas de maíz");
        assert_eq!(m, "<0> toneladas de maíz");
        assert_eq!(originals(&map), vec!["1.250"]);
        let (m, _) = p.mask("viento de 25 nudos, retraso de 2 horas");
        assert_eq!(m, "viento de <0> nudos, retraso de <1> horas");
        let (m, map) = p.mask("ETB expected within 3 days");
        assert_eq!(m, "<0> expected within <1> days");
        assert_eq!(originals(&map), vec!["ETB", "3"]);
        let (m, map) = p.mask("arrive in 2 hours at 12 knots, draft 10 ft, 1 day late, 25,000 tons");
        assert_eq!(m, "arrive in <0> hours at <1> knots, draft <2>, <3> day late, <4> tons");
        assert_eq!(originals(&map), vec!["2", "12", "10 ft", "1", "25,000"]);
        // Las unidades símbolo siguen congeladas con su número.
        let (_m, map) = p.mask("cargó 25,000 MT a 12.5 kn");
        assert_eq!(originals(&map), vec!["25,000 MT", "12.5 kn"]);
        // Y vuelven tal cual (el número no cambia de formato).
        assert_eq!(map.unmask("loaded <0> at <1>").text, "loaded 25,000 MT at 12.5 kn");
    }

    #[test]
    fn common_capitalised_words_are_not_frozen() {
        let p = TermProtector::default();
        let (m, map) = p.mask("NOTA: favor NO enviar documentos sin firma.");
        assert!(map.is_empty(), "{:?}", originals(&map));
        assert_eq!(m, "NOTA: favor NO enviar documentos sin firma.");
        let (_m, map) = p.mask("ASUNTO: llegada HOY del MV NORDIC SEA, enviar NOR ASAP");
        assert_eq!(originals(&map), vec!["MV NORDIC SEA", "NOR"]);
        let (_m, map) = p.mask("NOTE: please do NOT send the SOF yet");
        assert_eq!(originals(&map), vec!["SOF"]);
        // Las siglas desconocidas siguen protegidas (códigos de puerto, etc.).
        let (_m, map) = p.mask("Llega a COCTG y luego a USHOU");
        assert_eq!(originals(&map), vec!["COCTG", "USHOU"]);
    }

    #[test]
    fn no_terms_no_change() {
        let p = TermProtector::default();
        let (m, map) = p.mask("hola, ¿cómo estás?");
        assert_eq!(m, "hola, ¿cómo estás?");
        assert!(map.is_empty());
        assert_eq!(map.unmask("hello, how are you?").text, "hello, how are you?");
    }
}
