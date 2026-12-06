//! Clasificación de páginas PDF: texto nativo, OCR o mixta.
//!
//! Corrige MD-1 de MarkItDown-UI, que hacía OCR solo si el PDF *entero* tenía 100 caracteres o menos.
//! Aquí la decisión es por página.

use serde::{Deserialize, Serialize};

/// Decisión para una página.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageDecision {
    /// El texto nativo basta; no hace falta OCR de la página.
    Native,
    /// La página no tiene texto suficiente (escaneada, en blanco o casi): hay que hacer OCR de la página.
    Ocr,
    /// Hay texto nativo abundante, pero las imágenes ocupan más de la mitad de la página:
    /// usar el texto nativo y además hacer OCR de las imágenes grandes.
    ///
    /// Riesgo de duplicado: un escaneado a página completa con capa de texto oculta (OCR previo del escáner) lo
    /// bastante densa para superar `min_chars_per_1000_pt2` (en A4, unos 1 500 caracteres; una capa de 300 no
    /// llega y sale `Ocr`) se clasifica `Mixed`, y el llamador verá el mismo contenido dos veces
    /// (texto nativo + OCR de la imagen). Esta función no puede distinguir texto visible de texto oculto; si el
    /// llamador lo detecta (p. ej. el texto nativo cae dentro del bbox de la imagen), debe descartar el texto
    /// nativo o tratar la página como `Ocr`.
    Mixed,
}

/// Umbrales de [`classify_page_with`]. Todos los conteos de caracteres excluyen los espacios en blanco.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// Densidad mínima de texto nativo, en caracteres por cada 1 000 pt².
    /// Por debajo (o sin texto) la página pasa a [`PageDecision::Ocr`]. Por defecto `3.0`.
    ///
    /// Equivale a unos 1 500 caracteres en una página A4 (500 990 pt²). Con el valor literal de 30 por 1 000 pt²
    /// (unos 15 000 caracteres por A4) casi toda página con texto se enviaría a OCR.
    pub min_chars_per_1000_pt2: f32,
    /// Fracción de la página que deben cubrir las imágenes embebidas para considerarla "de imagen".
    /// Se compara de forma estricta (`>`). Por defecto `0.5` (el 50 %).
    pub image_cover_ratio: f32,
    /// Caracteres a partir de los cuales el texto ya no es "corto". Con imágenes que cubren más del
    /// `image_cover_ratio` y menos de estos caracteres, la página es [`PageDecision::Ocr`]; con más, [`PageDecision::Mixed`].
    /// Por defecto `200`.
    pub short_text_chars: usize,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            min_chars_per_1000_pt2: 3.0,
            image_cover_ratio: 0.5,
            short_text_chars: 200,
        }
    }
}

/// Número de caracteres que no son espacios en blanco.
fn significant_chars(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// Clasifica una página con los [`Thresholds`] por defecto.
///
/// `native_text` es el texto que da la capa nativa de la página; `page_area_pt2` su área en puntos²;
/// `image_area_pt2` la suma de áreas de las imágenes embebidas en la página.
pub fn classify_page(native_text: &str, page_area_pt2: f32, image_area_pt2: f32) -> PageDecision {
    classify_page_with(&Thresholds::default(), native_text, page_area_pt2, image_area_pt2)
}

/// Igual que [`classify_page`] con umbrales propios.
///
/// Reglas, en orden:
/// 1. Sin texto, o con densidad estrictamente menor que `min_chars_per_1000_pt2` → `Ocr`.
/// 2. Imágenes con cobertura estrictamente mayor que `image_cover_ratio`: `Ocr` si el texto tiene
///    menos de `short_text_chars` caracteres, `Mixed` si no.
/// 3. En otro caso → `Native`.
///
/// Un área no positiva (o NaN) se trata como página sin área: cualquier texto da densidad infinita y
/// la cobertura de imágenes es 0.
pub fn classify_page_with(t: &Thresholds, native_text: &str, page_area_pt2: f32, image_area_pt2: f32) -> PageDecision {
    let chars = significant_chars(native_text);
    let area_ok = page_area_pt2 > 0.0;

    let density = if area_ok {
        chars as f32 * 1000.0 / page_area_pt2
    } else if chars > 0 {
        f32::INFINITY
    } else {
        0.0
    };
    if chars == 0 || density < t.min_chars_per_1000_pt2 {
        return PageDecision::Ocr;
    }

    let cover = if area_ok { image_area_pt2 / page_area_pt2 } else { 0.0 };
    if cover > t.image_cover_ratio {
        return if chars < t.short_text_chars {
            PageDecision::Ocr
        } else {
            PageDecision::Mixed
        };
    }
    PageDecision::Native
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: f32 = 595.0 * 842.0;
    const LONG_TEXT: &str = "Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor. ";

    fn long_text(times: usize) -> String {
        LONG_TEXT.repeat(times)
    }

    #[test]
    fn mixed_document_only_scanned_pages_are_ocr() {
        // Documento de 5 páginas: 1 y 4 nativas, 2 escaneada (sin texto, imagen a página completa),
        // 3 en blanco, 5 con sello pequeño y texto.
        let pages: [(String, f32, f32); 5] = [
            (long_text(40), A4, 0.0),
            (String::new(), A4, A4),
            (String::new(), A4, 0.0),
            (long_text(30), A4, 0.0),
            (long_text(40), A4, 60.0 * 60.0),
        ];
        let decisions: Vec<PageDecision> = pages.iter().map(|(t, a, i)| classify_page(t, *a, *i)).collect();
        assert_eq!(
            decisions,
            vec![
                PageDecision::Native,
                PageDecision::Ocr,
                PageDecision::Ocr,
                PageDecision::Native,
                PageDecision::Native,
            ]
        );
    }

    #[test]
    fn blank_page_is_ocr() {
        assert_eq!(classify_page("", A4, 0.0), PageDecision::Ocr);
        assert_eq!(classify_page("  \n\t ", A4, 0.0), PageDecision::Ocr);
    }

    #[test]
    fn stamp_image_with_lots_of_text_is_native() {
        // Sello de 80x80 pt sobre una página con texto abundante: cobertura ~1.5 %.
        let text = long_text(40);
        assert_eq!(classify_page(&text, A4, 80.0 * 80.0), PageDecision::Native);
    }

    #[test]
    fn large_image_with_lots_of_text_is_mixed() {
        let text = long_text(40);
        assert_eq!(classify_page(&text, A4, A4 * 0.9), PageDecision::Mixed);
    }

    #[test]
    fn full_page_scan_with_hidden_text_layer_depends_on_density() {
        // Escaneado a página completa con capa OCR oculta. En A4 (~501 000 pt²) el umbral de densidad exige
        // ~1 500 caracteres: una capa de 300 caracteres queda por debajo y la página es Ocr (sin duplicado).
        let short_layer = long_text(4);
        assert!(significant_chars(&short_layer) < 1_500);
        assert_eq!(classify_page(&short_layer, A4, A4 * 0.98), PageDecision::Ocr);

        // Una capa oculta densa (página de texto completa, > 1 500 caracteres) sí da Mixed. Ese es el riesgo
        // de duplicado documentado en PageDecision::Mixed: el llamador debe resolverlo.
        let dense_layer = long_text(30);
        assert!(significant_chars(&dense_layer) > 1_500);
        assert_eq!(classify_page(&dense_layer, A4, A4 * 0.98), PageDecision::Mixed);
    }

    #[test]
    fn large_image_with_little_text_is_ocr() {
        assert_eq!(classify_page("Factura 42", A4, A4 * 0.9), PageDecision::Ocr);
    }

    #[test]
    fn density_boundary_is_strict() {
        let t = Thresholds::default();
        // Área 1000 pt²: densidad = caracteres. Umbral 3.0.
        let two = "ab";
        let three = "abc";
        assert_eq!(classify_page_with(&t, two, 1000.0, 0.0), PageDecision::Ocr);
        assert_eq!(classify_page_with(&t, three, 1000.0, 0.0), PageDecision::Native);
    }

    #[test]
    fn spaces_do_not_count_as_characters() {
        // 3 caracteres significativos + muchos espacios: densidad 3 por 1000 pt² exacta → Native.
        let t = Thresholds::default();
        assert_eq!(classify_page_with(&t, "a b c      ", 1000.0, 0.0), PageDecision::Native);
        assert_eq!(classify_page_with(&t, "a b      ", 1000.0, 0.0), PageDecision::Ocr);
    }

    #[test]
    fn image_cover_boundary_is_strict() {
        let t = Thresholds::default();
        let text = "x".repeat(300);
        // Cobertura exactamente 0.5 no supera el umbral.
        assert_eq!(classify_page_with(&t, &text, 1000.0, 500.0), PageDecision::Native);
        assert_eq!(classify_page_with(&t, &text, 1000.0, 500.1), PageDecision::Mixed);
    }

    #[test]
    fn short_text_boundary_for_image_pages() {
        let t = Thresholds::default();
        let below = "x".repeat(199);
        let at = "x".repeat(200);
        assert_eq!(classify_page_with(&t, &below, 1000.0, 900.0), PageDecision::Ocr);
        assert_eq!(classify_page_with(&t, &at, 1000.0, 900.0), PageDecision::Mixed);
    }

    #[test]
    fn custom_thresholds_are_honoured() {
        let t = Thresholds {
            min_chars_per_1000_pt2: 10.0,
            image_cover_ratio: 0.2,
            short_text_chars: 50,
        };
        assert_eq!(classify_page_with(&t, &"x".repeat(9), 1000.0, 0.0), PageDecision::Ocr);
        assert_eq!(
            classify_page_with(&t, &"x".repeat(10), 1000.0, 0.0),
            PageDecision::Native
        );
        assert_eq!(
            classify_page_with(&t, &"x".repeat(40), 1000.0, 300.0),
            PageDecision::Ocr
        );
    }

    #[test]
    fn degenerate_area_is_handled() {
        assert_eq!(classify_page("texto", 0.0, 0.0), PageDecision::Native);
        assert_eq!(classify_page("", 0.0, 0.0), PageDecision::Ocr);
        assert_eq!(classify_page("texto", f32::NAN, 0.0), PageDecision::Native);
    }

    #[test]
    fn default_thresholds_are_documented_values() {
        let t = Thresholds::default();
        assert_eq!(t.min_chars_per_1000_pt2, 3.0);
        assert_eq!(t.image_cover_ratio, 0.5);
        assert_eq!(t.short_text_chars, 200);
    }
}
