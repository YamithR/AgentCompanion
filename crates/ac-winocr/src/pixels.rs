//! Conversión de píxeles para el motor de Windows.
//!
//! `Windows.Media.Ocr` solo acepta `SoftwareBitmap` en formato `Bgra8` o `Gray8`. Las entradas
//! de esta crate son RGBA sin premultiplicar. Como el OCR no usa transparencia, cada píxel se
//! compone sobre blanco y se escribe con alfa 255: así el texto con fondo transparente se lee
//! como texto negro sobre blanco, y no se confunde con negro sobre negro.

use crate::WinOcrError;

/// Convierte RGBA (sin premultiplicar) a BGRA opaco, componiendo sobre fondo blanco.
///
/// Devuelve [`WinOcrError::InvalidImage`] si las dimensiones son cero o el búfer no mide
/// exactamente `width * height * 4` bytes.
pub fn rgba_to_bgra_on_white(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, WinOcrError> {
    let expected = expected_len(width, height)?;
    if rgba.len() != expected {
        return Err(WinOcrError::InvalidImage(format!(
            "se esperaban {expected} bytes RGBA para {width}x{height} y llegaron {}",
            rgba.len()
        )));
    }
    let mut out = Vec::with_capacity(expected);
    let (pixels, _) = rgba.as_chunks::<4>();
    for px in pixels {
        let (r, g, b, a) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
        // c * a + blanco * (1 - a), redondeado; con a = 255 es el color original.
        let blend = |c: u32| ((c * a + 255 * (255 - a) + 127) / 255) as u8;
        out.push(blend(b));
        out.push(blend(g));
        out.push(blend(r));
        out.push(255);
    }
    Ok(out)
}

/// Tamaño esperado del búfer RGBA, con comprobación de desbordamiento.
pub fn expected_len(width: u32, height: u32) -> Result<usize, WinOcrError> {
    if width == 0 || height == 0 {
        return Err(WinOcrError::InvalidImage(format!(
            "dimensiones no válidas: {width}x{height}"
        )));
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| WinOcrError::InvalidImage(format!("imagen demasiado grande: {width}x{height}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_pixels_keep_color_and_swap_to_bgra() {
        // Rojo puro, verde puro, azul puro, todos opacos.
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
        let bgra = rgba_to_bgra_on_white(3, 1, &rgba).unwrap();
        assert_eq!(bgra, [0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn transparent_pixels_become_white() {
        let bgra = rgba_to_bgra_on_white(1, 1, &[0, 0, 0, 0]).unwrap();
        assert_eq!(bgra, [255, 255, 255, 255]);
    }

    #[test]
    fn half_transparent_black_becomes_mid_gray() {
        // Negro con alfa 128 sobre blanco: 255 * (255 - 128) / 255 = 127.
        let bgra = rgba_to_bgra_on_white(1, 1, &[0, 0, 0, 128]).unwrap();
        assert_eq!(bgra, [127, 127, 127, 255]);
    }

    #[test]
    fn rejects_wrong_length_and_zero_size() {
        assert!(matches!(
            rgba_to_bgra_on_white(2, 2, &[0; 15]),
            Err(WinOcrError::InvalidImage(_))
        ));
        assert!(matches!(
            rgba_to_bgra_on_white(0, 2, &[]),
            Err(WinOcrError::InvalidImage(_))
        ));
    }

    #[test]
    fn rejects_overflowing_dimensions() {
        assert!(matches!(
            expected_len(u32::MAX, u32::MAX),
            Err(WinOcrError::InvalidImage(_))
        ));
    }
}
