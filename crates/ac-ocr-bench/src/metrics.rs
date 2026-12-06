//! Métricas de precisión: distancia de Levenshtein, CER, WER y estadísticos descriptivos.
//!
//! Normalización (la misma para referencia e hipótesis): se quita el BOM, se colapsan todos los
//! espacios en blanco (incluidos saltos de línea) en un solo espacio y se recorta. Se conservan
//! mayúsculas, minúsculas, tildes y puntuación, porque forman parte de lo que hay que acertar.

use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

/// Distancia de edición de Levenshtein sobre cualquier secuencia (caracteres o tokens).
pub fn levenshtein<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Normaliza un texto: sin BOM, en NFC, espacios colapsados (incluidos saltos de línea) y sin bordes.
///
/// NFC hace que una "ñ" guardada como n + tilde combinante (NFD, típica de macOS y de algunos exportadores)
/// cuente igual que la "ñ" precompuesta del OCR. Sin esto cada tilde combinante sería un error de carácter.
pub fn normalize(text: &str) -> String {
    text.trim_start_matches('\u{feff}')
        .nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Puntuación de una página. `None` si la referencia normalizada está vacía (no hay denominador).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    pub ref_chars: usize,
    pub hyp_chars: usize,
    pub char_errors: usize,
    pub ref_words: usize,
    pub word_errors: usize,
}

impl Score {
    /// CER = distancia de Levenshtein sobre caracteres / caracteres de la referencia.
    pub fn cer(&self) -> Option<f64> {
        (self.ref_chars > 0).then(|| self.char_errors as f64 / self.ref_chars as f64)
    }

    /// WER = distancia de Levenshtein sobre palabras / palabras de la referencia.
    pub fn wer(&self) -> Option<f64> {
        (self.ref_words > 0).then(|| self.word_errors as f64 / self.ref_words as f64)
    }
}

/// Compara la hipótesis del OCR con la transcripción exacta de referencia.
pub fn score(reference: &str, hypothesis: &str) -> Score {
    let r = normalize(reference);
    let h = normalize(hypothesis);
    let rc: Vec<char> = r.chars().collect();
    let hc: Vec<char> = h.chars().collect();
    let rw: Vec<&str> = r.split(' ').filter(|w| !w.is_empty()).collect();
    let hw: Vec<&str> = h.split(' ').filter(|w| !w.is_empty()).collect();
    Score {
        ref_chars: rc.len(),
        hyp_chars: hc.len(),
        char_errors: levenshtein(&rc, &hc),
        ref_words: rw.len(),
        word_errors: levenshtein(&rw, &hw),
    }
}

/// Media, mediana y percentil 90 (método del rango más próximo). Vacío → `None`.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Stats {
    pub n: usize,
    pub mean: f64,
    pub median: f64,
    pub p90: f64,
}

pub fn stats(values: &[f64]) -> Option<Stats> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let mean = v.iter().sum::<f64>() / n as f64;
    let median = if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    };
    let rank = ((0.9 * n as f64).ceil() as usize).clamp(1, n);
    Some(Stats {
        n,
        mean,
        median,
        p90: v[rank - 1],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levenshtein_basic_cases() {
        let a: Vec<char> = "kitten".chars().collect();
        let b: Vec<char> = "sitting".chars().collect();
        assert_eq!(levenshtein(&a, &b), 3);
        assert_eq!(levenshtein::<char>(&[], &[]), 0);
        assert_eq!(levenshtein(&a, &[]), 6);
        assert_eq!(levenshtein(&[], &b), 7);
        assert_eq!(levenshtein(&a, &a), 0);
    }

    #[test]
    fn levenshtein_works_on_unicode_chars_not_bytes() {
        let a: Vec<char> = "ñandú".chars().collect();
        let b: Vec<char> = "nandu".chars().collect();
        assert_eq!(levenshtein(&a, &b), 2);
    }

    #[test]
    fn normalize_collapses_whitespace_and_keeps_case_and_punctuation() {
        assert_eq!(
            normalize("\u{feff}  BL-2026/01,\t\n  Valencia. "),
            "BL-2026/01, Valencia."
        );
        assert_eq!(normalize(""), "");
        assert_eq!(normalize("Ñandú"), "Ñandú");
    }

    #[test]
    fn nfd_reference_matches_nfc_hypothesis() {
        // Referencia guardada en NFD ("n" + tilde combinante) frente a OCR en NFC ("ñ" precompuesta).
        let nfd = "Can\u{0303}ada Espan\u{0303}a";
        let nfc = "Cañada España";
        assert_ne!(nfd, nfc);
        let s = score(nfd, nfc);
        assert_eq!(s.char_errors, 0);
        assert_eq!(s.ref_chars, nfc.chars().count());
        assert_eq!(s.cer(), Some(0.0));
    }

    #[test]
    fn perfect_match_has_zero_cer_and_wer() {
        let s = score("Peso bruto: 12 kg\nValencia", "Peso bruto: 12 kg Valencia");
        assert_eq!(s.cer(), Some(0.0));
        assert_eq!(s.wer(), Some(0.0));
    }

    #[test]
    fn case_difference_counts_as_error() {
        let s = score("ETA", "eta");
        assert_eq!(s.char_errors, 3);
        assert!((s.cer().unwrap() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn one_substitution_in_twenty_chars_is_five_percent() {
        let s = score("abcdefghijklmnopqrst", "abcdefghijklmnopqrsX");
        assert_eq!(s.ref_chars, 20);
        assert_eq!(s.char_errors, 1);
        assert!((s.cer().unwrap() - 0.05).abs() < 1e-12);
    }

    #[test]
    fn wer_counts_word_level_errors() {
        let s = score("uno dos tres cuatro", "uno dos tres");
        assert_eq!(s.ref_words, 4);
        assert_eq!(s.word_errors, 1);
        assert!((s.wer().unwrap() - 0.25).abs() < 1e-12);
    }

    #[test]
    fn empty_reference_has_no_rate() {
        let s = score("  \n ", "algo");
        assert_eq!(s.cer(), None);
        assert_eq!(s.wer(), None);
        assert_eq!(s.char_errors, 4);
    }

    #[test]
    fn empty_hypothesis_is_full_deletion() {
        let s = score("abc", "");
        assert_eq!(s.cer(), Some(1.0));
        assert_eq!(s.wer(), Some(1.0));
    }

    #[test]
    fn stats_mean_median_p90() {
        let s = stats(&[0.0, 0.1, 0.2, 0.3, 1.0]).unwrap();
        assert_eq!(s.n, 5);
        assert!((s.mean - 0.32).abs() < 1e-12);
        assert_eq!(s.median, 0.2);
        assert_eq!(s.p90, 1.0);
        let even = stats(&[1.0, 2.0, 3.0, 4.0]).unwrap();
        assert_eq!(even.median, 2.5);
        assert_eq!(even.p90, 4.0);
        assert!(stats(&[]).is_none());
    }
}
