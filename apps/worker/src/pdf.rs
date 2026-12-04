//! PDF con pdfium (`pdfium.dll` cargado por ruta absoluta). pdfium no es thread-safe: el worker
//! procesa un archivo a la vez en el hilo principal.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use image::DynamicImage;
use pdfium_render::prelude::*;

pub struct PdfEngine {
    pdfium: Pdfium,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PdfPageText {
    pub index: i32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub text: String,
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

    /// Texto nativo de todas las páginas (o de una sola si `only` es `Some`).
    pub fn extract_text(&self, path: &Path, only: Option<i32>) -> Result<Vec<PdfPageText>> {
        let doc = self.open(path)?;
        let pages = doc.pages();
        let range: Vec<i32> = match only {
            Some(i) => vec![i],
            None => (0..pages.len()).collect(),
        };
        let mut out = Vec::with_capacity(range.len());
        for i in range {
            let page = pages.get(i).map_err(|e| anyhow!("página {i}: {e}"))?;
            let text = page.text().map_err(|e| anyhow!("texto de la página {i}: {e}"))?.all();
            out.push(PdfPageText {
                index: i,
                width_pt: page.width().value,
                height_pt: page.height().value,
                text,
            });
        }
        Ok(out)
    }

    /// Rasteriza una página a `dpi` (300 para OCR).
    pub fn render_page(&self, path: &Path, index: i32, dpi: f32) -> Result<DynamicImage> {
        let doc = self.open(path)?;
        let page = doc.pages().get(index).map_err(|e| anyhow!("página {index}: {e}"))?;
        let cfg = PdfRenderConfig::new().scale_page_by_factor(dpi / 72.0);
        let bmp = page
            .render_with_config(&cfg)
            .map_err(|e| anyhow!("render página {index}: {e}"))?;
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
