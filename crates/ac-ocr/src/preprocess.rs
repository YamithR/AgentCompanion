//! Preprocesado previo al OCR. Funciones puras sobre [`ImageRgb`], sin código nativo.

use crate::types::{GrayImage, ImageRgb, OcrError};

/// Altura de texto (en píxeles) por debajo de la cual se amplía la imagen.
pub const SMALL_TEXT_PX: f32 = 20.0;
/// Factor de ampliación para texto pequeño.
pub const SMALL_TEXT_FACTOR: f32 = 2.0;
/// Lado largo máximo tras ampliar, en píxeles.
pub const MAX_LONG_SIDE_PX: u32 = 4000;

/// Orientación EXIF (etiqueta 274): rotaciones y volteos aplicados a la imagen tal como se guardó.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Etiqueta 1: sin cambios.
    Normal,
    /// Etiqueta 2: volteo horizontal.
    FlipHorizontal,
    /// Etiqueta 3: giro de 180°.
    Rotate180,
    /// Etiqueta 4: volteo vertical.
    FlipVertical,
    /// Etiqueta 5: transpuesta (volteo horizontal y giro de 270°).
    Transpose,
    /// Etiqueta 6: giro de 90° en sentido horario.
    Rotate90,
    /// Etiqueta 7: transversa (volteo horizontal y giro de 90°).
    Transverse,
    /// Etiqueta 8: giro de 270° en sentido horario (90° antihorario).
    Rotate270,
}

impl Orientation {
    /// Convierte la etiqueta EXIF 1..=8. Cualquier otro valor da `None`.
    pub fn from_exif_tag(tag: u16) -> Option<Self> {
        Some(match tag {
            1 => Self::Normal,
            2 => Self::FlipHorizontal,
            3 => Self::Rotate180,
            4 => Self::FlipVertical,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => return None,
        })
    }

    /// `true` si la orientación intercambia ancho y alto.
    pub fn swaps_axes(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }
}

/// Aplica la orientación y devuelve una imagen nueva, con el contenido girado o volteado.
pub fn apply_orientation(img: &ImageRgb, orientation: Orientation) -> Result<ImageRgb, OcrError> {
    let (w, h) = (img.width(), img.height());
    let (ow, oh) = if orientation.swaps_axes() { (h, w) } else { (w, h) };
    // Para cada píxel de salida (ox, oy), coordenada de origen (x, y) en la imagen de entrada.
    let src = move |ox: u32, oy: u32| -> (u32, u32) {
        match orientation {
            Orientation::Normal => (ox, oy),
            Orientation::FlipHorizontal => (w - 1 - ox, oy),
            Orientation::Rotate180 => (w - 1 - ox, h - 1 - oy),
            Orientation::FlipVertical => (ox, h - 1 - oy),
            Orientation::Transpose => (oy, ox),
            Orientation::Rotate90 => (oy, h - 1 - ox),
            Orientation::Transverse => (w - 1 - oy, h - 1 - ox),
            Orientation::Rotate270 => (w - 1 - oy, ox),
        }
    };
    ImageRgb::from_fn(ow, oh, |ox, oy| {
        let (x, y) = src(ox, oy);
        img.pixel(x, y).unwrap_or([0, 0, 0])
    })
}

/// Factor de ampliación según la altura del texto.
///
/// - Texto con altura menor de 20 px: 2.0.
/// - En otro caso: 1.0.
/// - El factor se reduce para que el lado largo no supere 4000 px. Si ya lo supera, no se amplía (1.0).
///
/// `text_height_px` no positiva o no finita se trata como texto normal.
pub fn upscale_factor(text_height_px: f32, width_px: u32, height_px: u32) -> f32 {
    let base = if text_height_px.is_finite() && text_height_px > 0.0 && text_height_px < SMALL_TEXT_PX {
        SMALL_TEXT_FACTOR
    } else {
        1.0
    };
    let long = width_px.max(height_px);
    if long == 0 {
        return 1.0;
    }
    let max_allowed = MAX_LONG_SIDE_PX as f32 / long as f32;
    if base * long as f32 <= MAX_LONG_SIDE_PX as f32 {
        base
    } else {
        max_allowed.max(1.0).min(base)
    }
}

/// Amplía la imagen con interpolación bilineal. `factor` ≤ 1 devuelve una copia.
pub fn upscale(img: &ImageRgb, factor: f32) -> Result<ImageRgb, OcrError> {
    if !factor.is_finite() || factor <= 1.0 {
        return ImageRgb::new(img.width(), img.height(), img.data().to_vec());
    }
    let (w, h) = (img.width(), img.height());
    let ow = ((w as f32 * factor).round() as u32).max(1);
    let oh = ((h as f32 * factor).round() as u32).max(1);
    let sx = w as f32 / ow as f32;
    let sy = h as f32 / oh as f32;
    ImageRgb::from_fn(ow, oh, |ox, oy| {
        // Centro del píxel de salida proyectado sobre la entrada.
        let fx = ((ox as f32 + 0.5) * sx - 0.5).clamp(0.0, (w - 1) as f32);
        let fy = ((oy as f32 + 0.5) * sy - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let p = |x: u32, y: u32| img.pixel(x, y).unwrap_or([0, 0, 0]);
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        let mut out = [0u8; 3];
        for ch in 0..3 {
            let top = a[ch] as f32 * (1.0 - tx) + b[ch] as f32 * tx;
            let bottom = c[ch] as f32 * (1.0 - tx) + d[ch] as f32 * tx;
            out[ch] = (top * (1.0 - ty) + bottom * ty).round().clamp(0.0, 255.0) as u8;
        }
        out
    })
}

/// Escala de grises con luma BT.601 en enteros: `(299 R + 587 G + 114 B + 500) / 1000`.
pub fn to_grayscale(img: &ImageRgb) -> GrayImage {
    let data: Vec<u8> = img
        .data()
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&[r, g, b]| ((299 * r as u32 + 587 * g as u32 + 114 * b as u32 + 500) / 1000) as u8)
        .collect();
    // Invariante: una entrada por píxel, así que la longitud siempre cuadra.
    GrayImage::new(img.width(), img.height(), data).expect("una entrada de gris por píxel")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Imagen 3x2 (ancho 3, alto 2) donde cada píxel codifica su posición: R = x, G = y, B = 0.
    fn marked(w: u32, h: u32) -> ImageRgb {
        ImageRgb::from_fn(w, h, |x, y| [x as u8, y as u8, 0]).unwrap()
    }

    #[test]
    fn exif_tags_map_to_orientations() {
        assert_eq!(Orientation::from_exif_tag(1), Some(Orientation::Normal));
        assert_eq!(Orientation::from_exif_tag(6), Some(Orientation::Rotate90));
        assert_eq!(Orientation::from_exif_tag(8), Some(Orientation::Rotate270));
        assert_eq!(Orientation::from_exif_tag(0), None);
        assert_eq!(Orientation::from_exif_tag(9), None);
    }

    #[test]
    fn normal_is_identity() {
        let img = marked(3, 2);
        assert_eq!(apply_orientation(&img, Orientation::Normal).unwrap(), img);
    }

    #[test]
    fn rotate180_reverses_both_axes() {
        let out = apply_orientation(&marked(3, 2), Orientation::Rotate180).unwrap();
        assert_eq!((out.width(), out.height()), (3, 2));
        // El píxel (0,0) de salida viene de (2,1) de entrada.
        assert_eq!(out.pixel(0, 0), Some([2, 1, 0]));
    }

    #[test]
    fn flips_mirror_one_axis() {
        let h = apply_orientation(&marked(3, 2), Orientation::FlipHorizontal).unwrap();
        assert_eq!(h.pixel(0, 0), Some([2, 0, 0]));
        let v = apply_orientation(&marked(3, 2), Orientation::FlipVertical).unwrap();
        assert_eq!(v.pixel(0, 0), Some([0, 1, 0]));
    }

    #[test]
    fn rotate90_clockwise_swaps_dimensions() {
        // Entrada 3x2. Tras girar 90° CW la salida es 2x3: la esquina superior izquierda
        // de la salida es la inferior izquierda de la entrada, (0,1).
        let out = apply_orientation(&marked(3, 2), Orientation::Rotate90).unwrap();
        assert_eq!((out.width(), out.height()), (2, 3));
        assert_eq!(out.pixel(0, 0), Some([0, 1, 0]));
        // La esquina superior derecha de la salida es la superior izquierda de la entrada, (0,0).
        assert_eq!(out.pixel(1, 0), Some([0, 0, 0]));
        // La esquina inferior derecha de la salida es la superior derecha de la entrada, (2,0).
        assert_eq!(out.pixel(1, 2), Some([2, 0, 0]));
    }

    #[test]
    fn rotate270_clockwise_swaps_dimensions() {
        // Girar 270° CW = 90° CCW: la esquina superior izquierda de la salida es la superior derecha
        // de la entrada, (2,0).
        let out = apply_orientation(&marked(3, 2), Orientation::Rotate270).unwrap();
        assert_eq!((out.width(), out.height()), (2, 3));
        assert_eq!(out.pixel(0, 0), Some([2, 0, 0]));
        assert_eq!(out.pixel(1, 2), Some([0, 1, 0]));
    }

    #[test]
    fn transpose_and_transverse_swap_dimensions() {
        let t = apply_orientation(&marked(3, 2), Orientation::Transpose).unwrap();
        assert_eq!((t.width(), t.height()), (2, 3));
        assert_eq!(t.pixel(1, 2), Some([2, 1, 0]));
        let tv = apply_orientation(&marked(3, 2), Orientation::Transverse).unwrap();
        assert_eq!((tv.width(), tv.height()), (2, 3));
        // La transversa lleva la esquina inferior derecha de la entrada, (2,1), a la superior izquierda.
        assert_eq!(tv.pixel(0, 0), Some([2, 1, 0]));
    }

    #[test]
    fn every_orientation_keeps_pixel_count() {
        for tag in 1..=8u16 {
            let o = Orientation::from_exif_tag(tag).unwrap();
            let out = apply_orientation(&marked(5, 3), o).unwrap();
            assert_eq!(out.data().len(), 5 * 3 * 3, "etiqueta {tag}");
        }
    }

    #[test]
    fn small_text_is_upscaled_twice() {
        assert_eq!(upscale_factor(12.0, 800, 600), 2.0);
        assert_eq!(upscale_factor(19.9, 800, 600), 2.0);
    }

    #[test]
    fn normal_text_is_not_upscaled() {
        assert_eq!(upscale_factor(20.0, 800, 600), 1.0);
        assert_eq!(upscale_factor(25.0, 800, 600), 1.0);
    }

    #[test]
    fn upscale_is_capped_at_4000_long_side() {
        // 3000 px de lado largo: 2x daría 6000, así que se queda en 4000/3000.
        let f = upscale_factor(12.0, 3000, 1000);
        assert!((f - 4000.0 / 3000.0).abs() < 1e-6);
        // Lado largo ya por encima de 4000: no se amplía.
        assert_eq!(upscale_factor(12.0, 4500, 1000), 1.0);
        // Exactamente 4000 tras ampliar: se permite el 2x.
        assert_eq!(upscale_factor(12.0, 2000, 1000), 2.0);
    }

    #[test]
    fn invalid_text_height_counts_as_normal() {
        assert_eq!(upscale_factor(0.0, 800, 600), 1.0);
        assert_eq!(upscale_factor(f32::NAN, 800, 600), 1.0);
        assert_eq!(upscale_factor(12.0, 0, 0), 1.0);
    }

    #[test]
    fn upscale_doubles_dimensions_and_keeps_solid_color() {
        let solid = ImageRgb::from_fn(4, 3, |_, _| [40, 80, 120]).unwrap();
        let big = upscale(&solid, 2.0).unwrap();
        assert_eq!((big.width(), big.height()), (8, 6));
        assert_eq!(big.pixel(7, 5), Some([40, 80, 120]));
    }

    #[test]
    fn upscale_interpolates_between_neighbours() {
        let img = ImageRgb::from_fn(2, 1, |x, _| if x == 0 { [0, 0, 0] } else { [200, 200, 200] }).unwrap();
        let big = upscale(&img, 2.0).unwrap();
        assert_eq!((big.width(), big.height()), (4, 2));
        let mid = big.pixel(1, 0).unwrap()[0];
        assert!(mid > 0 && mid < 200, "valor interpolado {mid}");
    }

    #[test]
    fn factor_one_or_less_is_a_copy() {
        let img = marked(3, 2);
        assert_eq!(upscale(&img, 1.0).unwrap(), img);
        assert_eq!(upscale(&img, 0.5).unwrap(), img);
    }

    #[test]
    fn grayscale_uses_luma_weights() {
        let img = ImageRgb::from_fn(3, 1, |x, _| match x {
            0 => [255, 0, 0],
            1 => [0, 255, 0],
            _ => [255, 255, 255],
        })
        .unwrap();
        let g = to_grayscale(&img);
        assert_eq!(g.data(), &[76, 150, 255]);
        assert_eq!((g.width(), g.height()), (3, 1));
    }

    #[test]
    fn invalid_buffers_are_rejected() {
        assert!(ImageRgb::new(2, 2, vec![0; 11]).is_err());
        assert!(GrayImage::new(2, 2, vec![0; 3]).is_err());
        assert!(ImageRgb::new(u32::MAX, u32::MAX, Vec::new()).is_err());
    }
}
