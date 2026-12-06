//! Política para imágenes embebidas (PDF, DOCX, PPTX, correo): qué imágenes merecen OCR.
//!
//! Corrige MD-2 de MarkItDown-UI, que nunca hacía OCR de imágenes embebidas. Ahora se leen los gráficos y
//! escaneos, y se omiten logotipos e iconos pequeños.

/// Tamaño mínimo para hacer OCR de una imagen embebida.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImagePolicy {
    /// Lado corto mínimo en píxeles. Por defecto `150`.
    pub min_short_side_px: u32,
    /// Bytes mínimos del fichero de imagen. Por defecto `20 * 1024` (20 KB).
    pub min_bytes: usize,
}

impl Default for ImagePolicy {
    fn default() -> Self {
        Self {
            min_short_side_px: 150,
            min_bytes: 20 * 1024,
        }
    }
}

impl ImagePolicy {
    /// `true` si la imagen alcanza cualquiera de los dos mínimos (lado corto o bytes) y tiene área.
    ///
    /// Se usa "o" a propósito: un escaneo pequeño pero pesado se lee, y una imagen grande pero muy comprimida
    /// (una franja de 1 000 × 40 px, por ejemplo) también.
    pub fn accepts(&self, width_px: u32, height_px: u32, bytes: usize) -> bool {
        if width_px == 0 || height_px == 0 {
            return false;
        }
        width_px.min(height_px) >= self.min_short_side_px || bytes >= self.min_bytes
    }
}

/// Decide si una imagen embebida se somete a OCR, con la [`ImagePolicy`] por defecto.
///
/// Con los valores por defecto: se omite si el lado corto es menor de 150 px **y** pesa menos de 20 KB
/// (logotipos, iconos y sellos diminutos). Se lee si cualquiera de las dos condiciones se cumple.
pub fn should_ocr_image(width_px: u32, height_px: u32, bytes: usize) -> bool {
    ImagePolicy::default().accepts(width_px, height_px, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_icon_is_skipped() {
        assert!(!should_ocr_image(16, 16, 900));
        assert!(!should_ocr_image(32, 32, 2 * 1024));
    }

    #[test]
    fn logo_below_both_minimums_is_skipped() {
        // Logotipo apaisado 300x100 con 8 KB: lado corto 100 < 150 y peso < 20 KB.
        assert!(!should_ocr_image(300, 100, 8 * 1024));
    }

    #[test]
    fn chart_and_scan_are_read() {
        // Gráfico 800x600 con 15 KB: el lado corto ya es 600.
        assert!(should_ocr_image(800, 600, 15 * 1024));
        // Escaneo a 150 px de lado corto exacto.
        assert!(should_ocr_image(1240, 150, 1));
    }

    #[test]
    fn short_side_boundary_is_inclusive() {
        assert!(!should_ocr_image(149, 1000, 1024));
        assert!(should_ocr_image(150, 1000, 1024));
        assert!(should_ocr_image(1000, 150, 1024));
    }

    #[test]
    fn byte_boundary_is_inclusive() {
        assert!(!should_ocr_image(50, 50, 20 * 1024 - 1));
        assert!(should_ocr_image(50, 50, 20 * 1024));
    }

    #[test]
    fn zero_dimensions_are_never_read() {
        assert!(!should_ocr_image(0, 2000, 1_000_000));
        assert!(!should_ocr_image(2000, 0, 1_000_000));
    }

    #[test]
    fn custom_policy_is_honoured() {
        let p = ImagePolicy {
            min_short_side_px: 40,
            min_bytes: 1,
        };
        assert!(p.accepts(40, 40, 0));
        assert!(p.accepts(1, 1, 1));
        assert!(!p.accepts(1, 1, 0));
        assert!(!p.accepts(39, 300, 0));
    }
}
