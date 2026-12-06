//! Entrada de imágenes del rol OCR: sondeo (`image_info`), decodificación de fotogramas y política de
//! OCR por imagen (`ocr_image`).
//!
//! - TIFF (por contenido, no por extensión) se lee con el crate `tiff` para contar y decodificar páginas
//!   sueltas. Cualquier otro formato lo abre `image` y solo admite `frame = 0`.
//! - Límites: bytes del fichero, píxeles decodificados, páginas TIFF y líneas de OCR. Cada límite falla con
//!   un código estable (`limit_bytes`, `limit_pixels`, `limit_pages`, `limit_lines`) antes de reservar
//!   memoria. `limit_pixels` es el tope de píxeles decodificados de una imagen o página rasterizada.
//! - Todo lo que no toca ficheros ni motores (límites, política, dpi, conversión de TIFF a píxeles) se
//!   prueba en CI sin ONNX Runtime ni pdfium.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use image::{DynamicImage, GrayImage, RgbImage, RgbaImage};
use serde_json::Value;
use tiff::ColorType;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

use crate::protocol::ProtoError;

/// Bytes máximos del fichero de imagen que admite el rol OCR (200 MiB).
pub const MAX_IMAGE_BYTES: u64 = 200 * 1024 * 1024;
/// Páginas máximas de un TIFF multipágina.
pub const MAX_TIFF_FRAMES: u32 = 1_000;
/// Píxeles máximos de una imagen decodificada (150 Mpx, unos 450 MB en RGB).
pub const MAX_DECODED_PIXELS: u64 = 150_000_000;
/// Líneas de OCR máximas que se devuelven por imagen o página.
pub const MAX_OCR_LINES: usize = 20_000;
/// Resolución por defecto para rasterizar páginas PDF antes de OCR.
pub const DEFAULT_DPI: u32 = 300;
pub const DPI_MIN: u32 = 72;
pub const DPI_MAX: u32 = 600;

/// Resultado de `image_info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    /// Páginas (TIFF) o 1 para el resto de formatos.
    pub frames: u32,
    /// Dimensiones del primer fotograma.
    pub width: u32,
    pub height: u32,
    /// Bytes del fichero.
    pub bytes: u64,
}

/// Decisión de OCR para una imagen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrDecision {
    Run,
    /// Omitida por tamaño; `reason` es el código que recibe el cliente (`skip_reason`).
    Skip {
        reason: &'static str,
    },
}

/// Política: con `force` siempre se hace OCR; si no, se aplica `ac_ocr::should_ocr_image` sobre las
/// dimensiones del fotograma y los bytes del fichero.
pub fn decide(force: bool, width: u32, height: u32, bytes: u64) -> OcrDecision {
    let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
    if force || ac_ocr::should_ocr_image(width, height, bytes) {
        OcrDecision::Run
    } else {
        OcrDecision::Skip { reason: "small" }
    }
}

/// Límite de bytes del fichero de entrada.
pub fn check_file_bytes(bytes: u64) -> Result<(), ProtoError> {
    if bytes > MAX_IMAGE_BYTES {
        return Err(ProtoError::new(
            "limit_bytes",
            format!("la imagen ocupa {bytes} bytes; el máximo es {MAX_IMAGE_BYTES}"),
        ));
    }
    Ok(())
}

/// Límite de píxeles decodificados.
pub fn check_pixels(width: u32, height: u32) -> Result<(), ProtoError> {
    let px = u64::from(width) * u64::from(height);
    if px > MAX_DECODED_PIXELS {
        return Err(ProtoError::new(
            "limit_pixels",
            format!("la imagen {width}x{height} supera {MAX_DECODED_PIXELS} píxeles"),
        ));
    }
    Ok(())
}

/// Límite de líneas de OCR por imagen o página.
pub fn check_ocr_lines(lines: usize) -> Result<(), ProtoError> {
    if lines > MAX_OCR_LINES {
        return Err(ProtoError::new(
            "limit_lines",
            format!("el OCR produjo {lines} líneas; el máximo es {MAX_OCR_LINES}"),
        ));
    }
    Ok(())
}

/// `frame` fuera de rango (`frames` páginas disponibles).
pub fn check_frame(frame: u32, frames: u32) -> Result<(), ProtoError> {
    if frame >= frames {
        return Err(ProtoError::new(
            "frame_out_of_range",
            format!("fotograma {frame} fuera de rango (hay {frames})"),
        ));
    }
    Ok(())
}

/// Valida `dpi` (72..=600). Ausente o `null` → [`DEFAULT_DPI`].
pub fn dpi_arg(v: Option<&Value>) -> Result<f32, ProtoError> {
    match v {
        None | Some(Value::Null) => Ok(DEFAULT_DPI as f32),
        Some(Value::Number(n)) => n
            .as_u64()
            .filter(|d| (u64::from(DPI_MIN)..=u64::from(DPI_MAX)).contains(d))
            .map(|d| d as f32)
            .ok_or_else(|| {
                ProtoError::new(
                    "bad_request",
                    format!("'dpi' debe ser un entero entre {DPI_MIN} y {DPI_MAX}"),
                )
            }),
        Some(_) => Err(ProtoError::new("bad_request", "'dpi' debe ser un entero")),
    }
}

/// `true` si los primeros bytes son una cabecera TIFF (clásica o BigTIFF, little o big endian).
pub fn is_tiff_magic(head: &[u8]) -> bool {
    head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") || head.starts_with(b"II+\0") || head.starts_with(b"MM\0+")
}

fn bad_input(path: &Path, e: impl std::fmt::Display) -> ProtoError {
    ProtoError::new("bad_input", format!("no se pudo leer {}: {e}", path.display()))
}

fn tiff_err(path: &Path, e: tiff::TiffError) -> ProtoError {
    bad_input(path, format!("TIFF: {e}"))
}

fn file_len(path: &Path) -> Result<u64, ProtoError> {
    let bytes = std::fs::metadata(path).map_err(|e| bad_input(path, e))?.len();
    check_file_bytes(bytes)?;
    Ok(bytes)
}

fn is_tiff_file(path: &Path) -> Result<bool, ProtoError> {
    let mut head = [0u8; 4];
    let mut f = File::open(path).map_err(|e| bad_input(path, e))?;
    let n = f.read(&mut head).map_err(|e| bad_input(path, e))?;
    Ok(is_tiff_magic(&head[..n]))
}

fn open_tiff(path: &Path) -> Result<Decoder<BufReader<File>>, ProtoError> {
    let f = File::open(path).map_err(|e| bad_input(path, e))?;
    Decoder::new(BufReader::new(f)).map_err(|e| tiff_err(path, e))
}

/// Cuenta los fotogramas de un TIFF desde la primera página. Falla con `limit_pages` si hay más de
/// [`MAX_TIFF_FRAMES`].
fn count_frames<R: Read + Seek>(dec: &mut Decoder<R>, path: &Path) -> Result<u32, ProtoError> {
    let mut n = 1u32;
    while dec.more_images() {
        if n >= MAX_TIFF_FRAMES {
            return Err(ProtoError::new(
                "limit_pages",
                format!("{} tiene más de {MAX_TIFF_FRAMES} páginas", path.display()),
            ));
        }
        dec.next_image().map_err(|e| tiff_err(path, e))?;
        n += 1;
    }
    Ok(n)
}

/// `image_info`: páginas, dimensiones del primer fotograma y bytes del fichero.
pub fn info(path: &Path) -> Result<ImageInfo, ProtoError> {
    let bytes = file_len(path)?;
    if is_tiff_file(path)? {
        let mut dec = open_tiff(path)?;
        let (width, height) = dec.dimensions().map_err(|e| tiff_err(path, e))?;
        let frames = count_frames(&mut dec, path)?;
        Ok(ImageInfo {
            frames,
            width,
            height,
            bytes,
        })
    } else {
        let (width, height) = image::image_dimensions(path).map_err(|e| bad_input(path, e))?;
        Ok(ImageInfo {
            frames: 1,
            width,
            height,
            bytes,
        })
    }
}

/// Carga un fotograma (base 0) como imagen. Devuelve también los bytes del fichero, que alimentan la
/// política de OCR.
pub fn load_frame(path: &Path, frame: u32) -> Result<(DynamicImage, u64), ProtoError> {
    let bytes = file_len(path)?;
    if is_tiff_file(path)? {
        // Contar recorre todas las páginas: el decodificador de lectura se abre de nuevo.
        let frames = count_frames(&mut open_tiff(path)?, path)?;
        check_frame(frame, frames)?;
        let mut dec = open_tiff(path)?;
        if frame > 0 {
            dec.seek_to_image(frame as usize).map_err(|e| tiff_err(path, e))?;
        }
        let img = decode_current(&mut dec, path)?;
        Ok((img, bytes))
    } else {
        check_frame(frame, 1)?;
        let img = image::open(path).map_err(|e| bad_input(path, e))?;
        check_pixels(img.width(), img.height())?;
        Ok((img, bytes))
    }
}

/// Decodifica el fotograma en el que está el decodificador.
fn decode_current<R: Read + Seek>(dec: &mut Decoder<R>, path: &Path) -> Result<DynamicImage, ProtoError> {
    let (w, h) = dec.dimensions().map_err(|e| tiff_err(path, e))?;
    check_pixels(w, h)?;
    let color = dec.colortype().map_err(|e| tiff_err(path, e))?;
    // PhotometricInterpretation 0 = WhiteIsZero (cero es blanco). Solo importa para bilevel.
    let white_is_zero = dec
        .find_tag_unsigned::<u16>(Tag::PhotometricInterpretation)
        .map_err(|e| tiff_err(path, e))?
        == Some(0);
    let data = dec.read_image().map_err(|e| tiff_err(path, e))?;
    tiff_to_image(color, w, h, white_is_zero, data)
}

/// Convierte el búfer de un fotograma TIFF a imagen. Formatos admitidos: gris 1, 8 y 16 bits; RGB y RGBA
/// de 8 y 16 bits (16 bits se reducen a 8). Paleta, CMYK, Lab y otros → `bad_input`.
pub fn tiff_to_image(
    color: ColorType,
    w: u32,
    h: u32,
    white_is_zero: bool,
    data: DecodingResult,
) -> Result<DynamicImage, ProtoError> {
    let bad = |what: &str| ProtoError::new("bad_input", format!("TIFF no soportado o corrupto: {what}"));
    let to8 = |v: Vec<u16>| -> Vec<u8> { v.into_iter().map(|x| (x >> 8) as u8).collect() };
    let img = match (color, data) {
        (ColorType::Gray(8), DecodingResult::U8(v)) => GrayImage::from_raw(w, h, v).map(DynamicImage::ImageLuma8),
        (ColorType::Gray(16), DecodingResult::U16(v)) => {
            GrayImage::from_raw(w, h, to8(v)).map(DynamicImage::ImageLuma8)
        }
        (ColorType::RGB(8), DecodingResult::U8(v)) => RgbImage::from_raw(w, h, v).map(DynamicImage::ImageRgb8),
        (ColorType::RGB(16), DecodingResult::U16(v)) => RgbImage::from_raw(w, h, to8(v)).map(DynamicImage::ImageRgb8),
        (ColorType::RGBA(8), DecodingResult::U8(v)) => RgbaImage::from_raw(w, h, v).map(DynamicImage::ImageRgba8),
        (ColorType::RGBA(16), DecodingResult::U16(v)) => {
            RgbaImage::from_raw(w, h, to8(v)).map(DynamicImage::ImageRgba8)
        }
        (ColorType::Gray(1), DecodingResult::U8(packed)) => {
            return unpack_bilevel(w, h, white_is_zero, &packed).map(DynamicImage::ImageLuma8);
        }
        (other, _) => return Err(bad(&format!("{other:?}"))),
    };
    img.ok_or_else(|| bad("tamaño de búfer incoherente con las dimensiones"))
}

/// Desempaqueta bits (MSB primero, filas alineadas a byte) a gris 8 bits.
fn unpack_bilevel(w: u32, h: u32, white_is_zero: bool, packed: &[u8]) -> Result<GrayImage, ProtoError> {
    let (wu, hu) = (w as usize, h as usize);
    let row_bytes = wu.div_ceil(8);
    if packed.len() < row_bytes * hu {
        return Err(ProtoError::new(
            "bad_input",
            "TIFF bilevel: búfer más corto que la imagen",
        ));
    }
    let mut out = Vec::with_capacity(wu * hu);
    for y in 0..hu {
        let row = &packed[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..wu {
            let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
            // BlackIsZero: 1 = blanco. WhiteIsZero: 0 = blanco.
            out.push(if (bit == 1) != white_is_zero { 255 } else { 0 });
        }
    }
    GrayImage::from_raw(w, h, out).ok_or_else(|| ProtoError::new("bad_input", "TIFF bilevel: dimensiones"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tiff::encoder::{TiffEncoder, colortype};

    fn tmp_file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        (d, p)
    }

    /// TIFF de `frames` páginas en gris 8 bits; la página `i` tiene el valor `i * 10` en todos sus píxeles.
    fn multipage_tiff(frames: u32, w: u32, h: u32) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut enc = TiffEncoder::new(&mut buf).unwrap();
            for i in 0..frames {
                let data = vec![(i * 10) as u8; (w * h) as usize];
                enc.write_image::<colortype::Gray8>(w, h, &data).unwrap();
            }
        }
        buf.into_inner()
    }

    #[test]
    fn policy_forced_always_runs() {
        assert_eq!(decide(true, 16, 16, 100), OcrDecision::Run);
    }

    #[test]
    fn policy_skips_small_images_unless_forced() {
        assert_eq!(decide(false, 16, 16, 900), OcrDecision::Skip { reason: "small" });
        assert_eq!(decide(false, 800, 600, 15 * 1024), OcrDecision::Run);
        assert_eq!(decide(false, 300, 100, 8 * 1024), OcrDecision::Skip { reason: "small" });
    }

    #[test]
    fn limits_are_inclusive() {
        assert!(check_file_bytes(MAX_IMAGE_BYTES).is_ok());
        assert_eq!(check_file_bytes(MAX_IMAGE_BYTES + 1).unwrap_err().code, "limit_bytes");
        assert!(check_pixels(10_000, 15_000).is_ok());
        assert_eq!(check_pixels(20_000, 20_000).unwrap_err().code, "limit_pixels");
        assert!(check_ocr_lines(MAX_OCR_LINES).is_ok());
        assert_eq!(check_ocr_lines(MAX_OCR_LINES + 1).unwrap_err().code, "limit_lines");
    }

    #[test]
    fn frame_range_is_checked() {
        assert!(check_frame(0, 1).is_ok());
        assert_eq!(check_frame(1, 1).unwrap_err().code, "frame_out_of_range");
        assert!(check_frame(2, 3).is_ok());
    }

    #[test]
    fn dpi_is_validated() {
        assert_eq!(dpi_arg(None).unwrap(), 300.0);
        assert_eq!(dpi_arg(Some(&Value::Null)).unwrap(), 300.0);
        assert_eq!(dpi_arg(Some(&serde_json::json!(72))).unwrap(), 72.0);
        assert_eq!(dpi_arg(Some(&serde_json::json!(600))).unwrap(), 600.0);
        assert_eq!(dpi_arg(Some(&serde_json::json!(71))).unwrap_err().code, "bad_request");
        assert_eq!(dpi_arg(Some(&serde_json::json!(601))).unwrap_err().code, "bad_request");
        assert_eq!(
            dpi_arg(Some(&serde_json::json!(300.5))).unwrap_err().code,
            "bad_request"
        );
        assert_eq!(
            dpi_arg(Some(&serde_json::json!("300"))).unwrap_err().code,
            "bad_request"
        );
    }

    #[test]
    fn tiff_magic_detection() {
        assert!(is_tiff_magic(b"II*\0rest"));
        assert!(is_tiff_magic(b"MM\0*rest"));
        assert!(is_tiff_magic(b"II+\0"));
        assert!(!is_tiff_magic(b"\x89PNG"));
        assert!(!is_tiff_magic(b"II"));
    }

    #[test]
    fn bilevel_unpacking_respects_photometric() {
        // Ancho 10 => 2 bytes por fila; la fila 0 es 1010 1010 00, la fila 1 es todo 1.
        let packed = [0b1010_1010, 0b0000_0000, 0b1111_1111, 0b1100_0000];
        let g = unpack_bilevel(10, 2, false, &packed).unwrap();
        assert_eq!(g.get_pixel(0, 0).0[0], 255); // bit 1 => blanco (BlackIsZero)
        assert_eq!(g.get_pixel(1, 0).0[0], 0);
        assert_eq!(g.get_pixel(8, 0).0[0], 0);
        assert_eq!(g.get_pixel(9, 1).0[0], 255);
        let inv = unpack_bilevel(10, 2, true, &packed).unwrap();
        assert_eq!(inv.get_pixel(0, 0).0[0], 0); // WhiteIsZero invierte
        assert_eq!(inv.get_pixel(1, 0).0[0], 255);
    }

    #[test]
    fn bilevel_short_buffer_is_bad_input() {
        assert_eq!(unpack_bilevel(10, 2, false, &[0u8; 3]).unwrap_err().code, "bad_input");
    }

    #[test]
    fn unsupported_color_types_are_bad_input() {
        let e = tiff_to_image(ColorType::Palette(8), 1, 1, false, DecodingResult::U8(vec![0])).unwrap_err();
        assert_eq!(e.code, "bad_input");
        let e = tiff_to_image(ColorType::Gray(8), 2, 2, false, DecodingResult::U8(vec![0; 3])).unwrap_err();
        assert_eq!(e.code, "bad_input");
    }

    #[test]
    fn sixteen_bit_is_reduced_to_eight() {
        let img = tiff_to_image(
            ColorType::Gray(16),
            2,
            1,
            false,
            DecodingResult::U16(vec![0xFF00, 0x0100]),
        )
        .unwrap();
        let g = img.to_luma8();
        assert_eq!(g.get_pixel(0, 0).0[0], 255);
        assert_eq!(g.get_pixel(1, 0).0[0], 1);
    }

    #[test]
    fn info_counts_pages_of_a_tiff() {
        let (_d, p) = tmp_file("doc.tif", &multipage_tiff(3, 8, 4));
        let i = info(&p).unwrap();
        assert_eq!(i.frames, 3);
        assert_eq!((i.width, i.height), (8, 4));
        assert!(i.bytes > 0);
    }

    #[test]
    fn load_frame_decodes_the_requested_page() {
        let (_d, p) = tmp_file("doc.tif", &multipage_tiff(3, 8, 4));
        let (img, _) = load_frame(&p, 2).unwrap();
        assert_eq!(img.to_luma8().get_pixel(0, 0).0[0], 20);
        let (img0, _) = load_frame(&p, 0).unwrap();
        assert_eq!(img0.to_luma8().get_pixel(7, 3).0[0], 0);
        assert_eq!(load_frame(&p, 3).unwrap_err().code, "frame_out_of_range");
    }

    #[test]
    fn png_only_admits_frame_zero() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.png");
        RgbImage::new(4, 4).save(&p).unwrap();
        let i = info(&p).unwrap();
        assert_eq!((i.frames, i.width, i.height), (1, 4, 4));
        assert!(load_frame(&p, 0).is_ok());
        assert_eq!(load_frame(&p, 1).unwrap_err().code, "frame_out_of_range");
    }

    #[test]
    fn missing_file_is_bad_input() {
        let p = std::env::temp_dir().join("ac-worker-no-existe-imagen.png");
        assert_eq!(info(&p).unwrap_err().code, "bad_input");
        assert_eq!(load_frame(&p, 0).unwrap_err().code, "bad_input");
    }
}
