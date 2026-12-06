//! PDF con pdfium (`pdfium.dll` cargado por ruta absoluta). pdfium no es thread-safe: el worker
//! procesa un archivo a la vez en el hilo principal.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use image::DynamicImage;
use pdfium_render::prelude::*;

/// Páginas máximas que una petición `pdf_text` sin `page` puede procesar. Un documento más largo
/// se rechaza con `limit_pages` (el cliente puede pedir páginas sueltas con `page`).
pub const MAX_PAGES_PER_REQUEST: u32 = 2_000;
/// Líneas de texto máximas (saltos de línea incluidos) que devuelve una petición `pdf_text`.
/// Por encima, se rechaza con `limit_lines` en vez de devolver una respuesta enorme.
pub const MAX_TEXT_LINES_PER_REQUEST: usize = 200_000;
/// Bytes de texto máximos (UTF-8, sin escapar) que devuelve una petición `pdf_text`. Se comprueba página
/// a página, antes de añadir la siguiente, para que un PDF con texto enorme no llegue a serializarse
/// entero: la respuesta, y su lectura en el host, quedan acotadas.
pub const MAX_TEXT_BYTES_PER_REQUEST: usize = 128 * 1024 * 1024;

/// Límite excedido en una petición. `code` es estable para el cliente (`limit_pages`, `limit_lines`,
/// `limit_bytes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitExceeded {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for LimitExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LimitExceeded {}

/// Comprueba el número de páginas de un documento completo frente a [`MAX_PAGES_PER_REQUEST`].
pub fn check_page_count(count: u32) -> Result<(), LimitExceeded> {
    if count > MAX_PAGES_PER_REQUEST {
        return Err(LimitExceeded {
            code: "limit_pages",
            message: format!("el documento tiene {count} páginas; el máximo por petición es {MAX_PAGES_PER_REQUEST}"),
        });
    }
    Ok(())
}

/// Bytes de texto acumulados frente a [`MAX_TEXT_BYTES_PER_REQUEST`]. `bytes_so_far` incluye la página.
pub fn check_text_bytes(bytes_so_far: usize) -> Result<(), LimitExceeded> {
    if bytes_so_far > MAX_TEXT_BYTES_PER_REQUEST {
        return Err(LimitExceeded {
            code: "limit_bytes",
            message: format!("el texto supera {MAX_TEXT_BYTES_PER_REQUEST} bytes por petición"),
        });
    }
    Ok(())
}

/// Suma de líneas acumulada frente a [`MAX_TEXT_LINES_PER_REQUEST`]. `lines_so_far` incluye la página.
pub fn check_text_lines(lines_so_far: usize) -> Result<(), LimitExceeded> {
    if lines_so_far > MAX_TEXT_LINES_PER_REQUEST {
        return Err(LimitExceeded {
            code: "limit_lines",
            message: format!("el texto supera {MAX_TEXT_LINES_PER_REQUEST} líneas por petición"),
        });
    }
    Ok(())
}

/// Tamaño en píxeles de una página de `w_pt` x `h_pt` puntos rasterizada a `dpi` (redondeo hacia arriba).
/// Se multiplica antes de dividir para que 612 pt a 300 dpi dé exactamente 2550 px.
pub fn render_size_px(w_pt: f32, h_pt: f32, dpi: f32) -> (u64, u64) {
    let px = |pt: f32| (f64::from(pt) * f64::from(dpi) / 72.0).ceil() as u64;
    (px(w_pt), px(h_pt))
}

/// Píxeles de una página rasterizada frente a `imaging::MAX_DECODED_PIXELS` (`limit_pixels`). Se usa antes
/// de rasterizar (con el tamaño calculado) y antes de convertir el bitmap de pdfium a imagen.
pub fn check_render_pixels(width: u64, height: u64) -> Result<(), LimitExceeded> {
    let px = width.saturating_mul(height);
    if px > crate::imaging::MAX_DECODED_PIXELS {
        return Err(LimitExceeded {
            code: "limit_pixels",
            message: format!(
                "la página se rasterizaría a {width}x{height} píxeles; el máximo es {}",
                crate::imaging::MAX_DECODED_PIXELS
            ),
        });
    }
    Ok(())
}

pub struct PdfEngine {
    pdfium: Pdfium,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PdfPageText {
    pub index: i32,
    pub width_pt: f32,
    pub height_pt: f32,
    /// Suma de áreas (pt²) de los objetos imagen de la página, acotada a la caja de página.
    pub image_area_pt2: f32,
    pub text: String,
}

/// Área (pt²) de un rectángulo `[left, bottom, right, top]` recortado a la caja de página `[0, 0, w, h]`.
pub fn clipped_area(rect: [f32; 4], page_w: f32, page_h: f32) -> f32 {
    // `f32::max` ignora NaN: un valor no finito se descarta antes de recortar.
    if !rect.iter().chain([&page_w, &page_h]).all(|v| v.is_finite()) {
        return 0.0;
    }
    let [l, b, r, t] = rect;
    let w = (r.min(page_w) - l.max(0.0)).max(0.0);
    let h = (t.min(page_h) - b.max(0.0)).max(0.0);
    w * h
}

/// Área de imágenes de una página: suma de las áreas recortadas de cada objeto imagen, acotada al área de
/// la página. Los objetos solapados suman dos veces antes de acotar, como indica el contrato.
pub fn image_area_total(rects: &[[f32; 4]], page_w: f32, page_h: f32) -> f32 {
    let sum: f32 = rects.iter().map(|r| clipped_area(*r, page_w, page_h)).sum();
    sum.min(page_w.max(0.0) * page_h.max(0.0))
}

/// Área de imágenes de una página de pdfium. Solo cuenta objetos imagen de primer nivel; las imágenes
/// dentro de formularios (XObject Form) no se recorren.
fn page_image_area(page: &PdfPage<'_>) -> f32 {
    let rects: Vec<[f32; 4]> = page
        .objects()
        .iter()
        .filter(|o| o.as_image_object().is_some())
        .filter_map(|o| o.bounds().ok())
        .map(|q| {
            let r = q.to_rect();
            [r.left().value, r.bottom().value, r.right().value, r.top().value]
        })
        .collect();
    image_area_total(&rects, page.width().value, page.height().value)
}

impl PdfEngine {
    pub fn new(dll: &Path) -> Result<Self> {
        if !dll.is_absolute() {
            bail!("la ruta de pdfium.dll debe ser absoluta: {}", dll.display());
        }
        if !dll.is_file() {
            bail!("no existe {}", dll.display());
        }
        let bindings = Pdfium::bind_to_library(dll).map_err(|e| anyhow!("no se pudo cargar {}: {e}", dll.display()))?;
        tracing::info!(dll = %dll.display(), "pdfium cargado");
        Ok(Self {
            pdfium: Pdfium::new(bindings),
        })
    }

    /// Texto nativo de todas las páginas (o de una sola si `only` es `Some`). Un documento con más de
    /// [`MAX_PAGES_PER_REQUEST`] páginas sin `only`, o un texto con más de [`MAX_TEXT_LINES_PER_REQUEST`]
    /// líneas, falla con [`LimitExceeded`] (vía `anyhow`, recuperable con `downcast_ref`).
    pub fn extract_text(&self, path: &Path, only: Option<i32>) -> Result<Vec<PdfPageText>> {
        let doc = self.open(path)?;
        let pages = doc.pages();
        let range: Vec<i32> = match only {
            Some(i) => vec![i],
            None => {
                let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
                check_page_count(count)?;
                (0..pages.len()).collect()
            }
        };
        let mut out = Vec::with_capacity(range.len());
        let mut lines = 0usize;
        let mut bytes = 0usize;
        for i in range {
            let page = pages.get(i).map_err(|e| anyhow!("página {i}: {e}"))?;
            let text = page.text().map_err(|e| anyhow!("texto de la página {i}: {e}"))?.all();
            lines += text.lines().count().max(1);
            check_text_lines(lines)?;
            bytes += text.len();
            check_text_bytes(bytes)?;
            out.push(PdfPageText {
                index: i,
                width_pt: page.width().value,
                height_pt: page.height().value,
                image_area_pt2: page_image_area(&page),
                text,
            });
        }
        Ok(out)
    }

    /// Número de páginas del documento (sin el límite de `extract_text`).
    pub fn page_count(&self, path: &Path) -> Result<u32> {
        let doc = self.open(path)?;
        Ok(u32::try_from(doc.pages().len()).unwrap_or(u32::MAX))
    }

    /// Rasteriza una página a `dpi` (300 para OCR). Falla con `limit_pixels` sin rasterizar si la página a
    /// ese dpi supera el tope de píxeles, y vuelve a comprobar el bitmap antes de convertirlo.
    pub fn render_page(&self, path: &Path, index: i32, dpi: f32) -> Result<DynamicImage> {
        let doc = self.open(path)?;
        let page = doc.pages().get(index).map_err(|e| anyhow!("página {index}: {e}"))?;
        let (w_px, h_px) = render_size_px(page.width().value, page.height().value, dpi);
        check_render_pixels(w_px, h_px)?;
        let cfg = PdfRenderConfig::new().scale_page_by_factor(dpi / 72.0);
        let bmp = page
            .render_with_config(&cfg)
            .map_err(|e| anyhow!("render página {index}: {e}"))?;
        let bw = u64::try_from(bmp.width()).unwrap_or(u64::MAX);
        let bh = u64::try_from(bmp.height()).unwrap_or(u64::MAX);
        check_render_pixels(bw, bh)?;
        bmp.as_image().map_err(|e| anyhow!("bitmap -> imagen: {e}"))
    }

    fn open(&self, path: &Path) -> Result<PdfDocument<'_>> {
        self.pdfium
            .load_pdf_from_file(path, None)
            .map_err(|e| anyhow!("{e}"))
            .with_context(|| format!("no se pudo abrir {}", path.display()))
    }
}

/// Genera un PDF mínimo de una página con texto Helvetica (WinAnsi) — fixture del selftest.
/// `lines` en Latin-1 (á, é, ñ… se convierten a su byte WinAnsi).
pub fn minimal_pdf(lines: &[&str]) -> Vec<u8> {
    let mut content = Vec::new();
    content.extend_from_slice(b"BT /F1 18 Tf 72 720 Td 24 TL\n");
    for l in lines {
        content.push(b'(');
        for ch in l.chars() {
            let c = ch as u32;
            let b = if c < 256 { c as u8 } else { b'?' };
            if matches!(b, b'(' | b')' | b'\\') {
                content.push(b'\\');
            }
            content.push(b);
        }
        content.extend_from_slice(b") Tj T*\n");
    }
    content.extend_from_slice(b"ET\n");

    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
        {
            let mut s = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
            s.extend_from_slice(&content);
            s.extend_from_slice(b"endstream");
            s
        },
    ];
    let mut pdf = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(obj);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_size_is_exact_for_common_pages() {
        assert_eq!(render_size_px(612.0, 792.0, 300.0), (2550, 3300));
        assert_eq!(render_size_px(612.0, 792.0, 72.0), (612, 792));
    }

    #[test]
    fn render_pixel_cap_is_inclusive_and_typed() {
        assert!(check_render_pixels(10_000, 15_000).is_ok());
        let e = check_render_pixels(10_000, 15_001).unwrap_err();
        assert_eq!(e.code, "limit_pixels");
        assert!(check_render_pixels(u64::MAX, u64::MAX).is_err());
    }

    #[test]
    fn page_cap_is_inclusive_and_typed() {
        assert!(check_page_count(MAX_PAGES_PER_REQUEST).is_ok());
        let e = check_page_count(MAX_PAGES_PER_REQUEST + 1).unwrap_err();
        assert_eq!(e.code, "limit_pages");
        assert!(e.message.contains("páginas"));
    }

    #[test]
    fn line_cap_is_inclusive_and_typed() {
        assert!(check_text_lines(MAX_TEXT_LINES_PER_REQUEST).is_ok());
        let e = check_text_lines(MAX_TEXT_LINES_PER_REQUEST + 1).unwrap_err();
        assert_eq!(e.code, "limit_lines");
    }

    #[test]
    fn byte_cap_is_inclusive_and_typed() {
        assert!(check_text_bytes(MAX_TEXT_BYTES_PER_REQUEST).is_ok());
        let e = check_text_bytes(MAX_TEXT_BYTES_PER_REQUEST + 1).unwrap_err();
        assert_eq!(e.code, "limit_bytes");
    }

    #[test]
    fn limit_survives_anyhow_and_downcasts() {
        let err: anyhow::Error = check_page_count(u32::MAX).unwrap_err().into();
        let l = err.downcast_ref::<LimitExceeded>().expect("tipo recuperable");
        assert_eq!(l.code, "limit_pages");
    }

    #[test]
    fn clipped_area_stays_inside_the_page() {
        // Dentro de la página: 100 x 50.
        assert_eq!(clipped_area([10.0, 10.0, 110.0, 60.0], 612.0, 792.0), 5000.0);
        // Se sale por la derecha y por abajo: solo cuenta la parte visible.
        assert_eq!(clipped_area([600.0, -10.0, 700.0, 10.0], 612.0, 792.0), 12.0 * 10.0);
        // Fuera de la página o invertido: cero.
        assert_eq!(clipped_area([700.0, 0.0, 800.0, 10.0], 612.0, 792.0), 0.0);
        assert_eq!(clipped_area([10.0, 10.0, 5.0, 5.0], 612.0, 792.0), 0.0);
        assert_eq!(clipped_area([f32::NAN, 0.0, 1.0, 1.0], 612.0, 792.0), 0.0);
    }

    #[test]
    fn image_area_total_is_capped_to_the_page() {
        let page = (100.0_f32, 100.0_f32);
        assert_eq!(image_area_total(&[], page.0, page.1), 0.0);
        assert_eq!(image_area_total(&[[0.0, 0.0, 50.0, 50.0]], page.0, page.1), 2500.0);
        // Dos imágenes que cubren la página entera suman 20 000, pero el total se acota a 10 000.
        let full = [0.0, 0.0, 100.0, 100.0];
        assert_eq!(image_area_total(&[full, full], page.0, page.1), 10_000.0);
        assert_eq!(image_area_total(&[full], 0.0, 0.0), 0.0);
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn minimal_pdf_has_valid_xref_offsets() {
        let pdf = minimal_pdf(&["Hola (mundo) ñ"]);
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let sx = find(&pdf, b"startxref\n").unwrap() + b"startxref\n".len();
        let end = sx + pdf[sx..].iter().position(|&b| b == b'\n').unwrap();
        let xref: usize = std::str::from_utf8(&pdf[sx..end]).unwrap().parse().unwrap();
        assert!(pdf[xref..].starts_with(b"xref"));
        // Cada offset de la tabla apunta a "N 0 obj".
        let table = std::str::from_utf8(&pdf[xref..]).unwrap();
        for (n, line) in table.lines().skip(3).take(5).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(
                pdf[off..].starts_with(format!("{} 0 obj", n + 1).as_bytes()),
                "obj {}",
                n + 1
            );
        }
        // ñ -> 0xF1 (WinAnsi) y paréntesis escapados.
        assert!(find(&pdf, b" \xF1").is_some());
        assert!(find(&pdf, b"\\(mundo\\)").is_some());
    }
}
