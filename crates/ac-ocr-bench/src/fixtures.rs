//! Generador del corpus sintético de humo: texto marítimo (es/en) renderizado con una fuente del
//! sistema a PNG, más su transcripción exacta y el manifiesto. Sirve para comprobar que la
//! cadena OCR y el cálculo de CER funcionan; NO sustituye al corpus real (ver docs/benchmark.md).

use std::fs;
use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use anyhow::{Context, Result, bail};
use image::{GrayImage, Luma};

use crate::main_flags;

pub const DEFAULT_FONT: &str = r"C:\Windows\Fonts\arial.ttf";
const FONT_PX: f32 = 34.0;
const MARGIN: f32 = 40.0;

/// Páginas sintéticas: (id, idioma, líneas). Cinco líneas por idioma.
pub const PAGES: &[(&str, &str, [&str; 5])] = &[
    (
        "smoke_es_01",
        "es",
        [
            "CONOCIMIENTO DE EMBARQUE N° BL-2026-0457",
            "Buque: MV ISLA DE CANARIAS    Puerto de carga: Valencia",
            "Peso bruto: 12.450,00 kg    Volumen: 38,5 m3",
            "Fecha de llegada estimada (ETA): 14/12/2026",
            "Flete pagadero en destino; sin cargo por demora.",
        ],
    ),
    (
        "smoke_en_01",
        "en",
        [
            "BILL OF LADING NO. BL-2026-0458",
            "Vessel: MV NORTHERN STAR    Port of loading: Rotterdam",
            "Gross weight: 12,450.00 kg    Measurement: 38.5 cbm",
            "Estimated time of arrival (ETA): 14/12/2026",
            "Freight payable at destination; demurrage not included.",
        ],
    ),
];

/// Renderiza líneas de texto en negro sobre blanco (gris de 8 bits) con antialiasing.
pub fn render_lines(font: &FontRef<'_>, lines: &[&str]) -> GrayImage {
    let scale = PxScale::from(FONT_PX);
    let sf = font.as_scaled(scale);
    let line_h = (sf.height() + sf.line_gap()).ceil() + 14.0;
    let text_w = lines
        .iter()
        .map(|l| l.chars().map(|c| sf.h_advance(sf.glyph_id(c))).sum::<f32>())
        .fold(0.0_f32, f32::max);
    let w = (text_w + 2.0 * MARGIN).ceil() as u32;
    let h = (lines.len() as f32 * line_h + 2.0 * MARGIN).ceil() as u32;
    let mut img = GrayImage::from_pixel(w, h, Luma([255]));
    for (li, line) in lines.iter().enumerate() {
        let baseline = MARGIN + li as f32 * line_h + sf.ascent();
        let mut x = MARGIN;
        for c in line.chars() {
            let gid = sf.glyph_id(c);
            if let Some(og) = font.outline_glyph(gid.with_scale_and_position(scale, point(x, baseline))) {
                let bb = og.px_bounds();
                og.draw(|gx, gy, cov| {
                    let px = bb.min.x as i64 + i64::from(gx);
                    let py = bb.min.y as i64 + i64::from(gy);
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        let p = img.get_pixel_mut(px as u32, py as u32);
                        let ink = (255.0 - cov * 255.0).clamp(0.0, 255.0) as u8;
                        p[0] = p[0].min(ink);
                    }
                });
            }
            x += sf.h_advance(gid);
        }
    }
    img
}

/// Genera PNG, transcripciones `.txt` y `smoke.json` en `out`.
pub fn generate(out: &Path, font_path: &Path) -> Result<Vec<PathBuf>> {
    let bytes = fs::read(font_path).with_context(|| format!("no se pudo leer la fuente {}", font_path.display()))?;
    let font = FontRef::try_from_slice(&bytes).context("fuente TrueType/OpenType no válida")?;
    fs::create_dir_all(out.join("gt"))?;
    fs::create_dir_all(out.join("images"))?;
    let mut written = Vec::new();
    let mut items = Vec::new();
    for (id, lang, lines) in PAGES {
        let img = render_lines(&font, lines);
        let png = out.join("images").join(format!("{id}.png"));
        img.save(&png).with_context(|| format!("escribir {}", png.display()))?;
        let txt = out.join("gt").join(format!("{id}.txt"));
        fs::write(&txt, lines.join("\n") + "\n")?;
        items.push(serde_json::json!({
            "id": id,
            "image": format!("images/{id}.png"),
            "reference": format!("gt/{id}.txt"),
            "language": lang,
        }));
        written.push(png);
        written.push(txt);
    }
    let manifest = out.join("smoke.json");
    let doc = serde_json::json!({ "items": items });
    fs::write(&manifest, serde_json::to_string_pretty(&doc)? + "\n")?;
    written.push(manifest);
    Ok(written)
}

/// `ocr-bench gen-fixtures [--out <dir>] [--font <ttf>]`
pub fn run_cli(args: &[String]) -> Result<()> {
    let flags = main_flags(args, &["out", "font"])?;
    let out = flags
        .get("out")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("crates/ac-ocr-bench/fixtures"));
    let font = flags
        .get("font")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_FONT));
    if !font.is_file() {
        bail!("no existe la fuente {} (pasa --font)", font.display());
    }
    let written = generate(&out, &font)?;
    for p in &written {
        println!("{}", p.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_have_five_nonempty_lines_each() {
        for (_, _, lines) in PAGES {
            assert_eq!(lines.len(), 5);
            assert!(lines.iter().all(|l| !l.trim().is_empty()));
        }
    }

    #[test]
    fn manifest_written_by_generator_parses() {
        let dir = std::env::temp_dir().join(format!("ocr-bench-gen-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let font = Path::new(DEFAULT_FONT);
        if !font.is_file() {
            eprintln!("sin {DEFAULT_FONT}: se omite la prueba del generador");
            return;
        }
        generate(&dir, font).unwrap();
        let items = crate::manifest::load(&dir.join("smoke.json")).unwrap();
        assert_eq!(items.len(), PAGES.len());
        assert!(items.iter().all(|i| i.reference.is_file()));
        let _ = fs::remove_dir_all(&dir);
    }
}
