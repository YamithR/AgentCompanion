//! `ac-worker selftest --resources <dir> [--out <dir>]`: prueba de humo de las tres dependencias nativas
//! (ONNX Runtime + PP-OCRv6 Small, pdfium, CTranslate2). Imprime un informe JSON en stdout y sale con
//! código != 0 si algo falla.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use image::{DynamicImage, Rgb, RgbImage};
use serde_json::{Value, json};

use crate::mt;
use crate::ocr::{self, OcrEngine, PaddleEngine};
use crate::pdf::{self, PdfEngine};
use crate::resources::Resources;

pub const ES_SENTENCE: &str = "El buque atracará mañana en el puerto de Cartagena.";
pub const EN_SENTENCE: &str = "The vessel will arrive at the anchorage tonight and the pilot will board at 06:00.";

/// Texto de la imagen/PDF de prueba (español con tildes y eñes).
pub const SAMPLE_LINES: &[&str] = &[
    "AVISO DE LLEGADA - M/N Señora del Mar",
    "El buque atracará mañana en el puerto de Cartagena.",
    "Inspección sanitaria: 08:30, muelle número 4.",
];

const FONT_CANDIDATES: &[&str] = &[
    r"C:\Windows\Fonts\arial.ttf",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\calibri.ttf",
];

pub fn run(res: &Resources, out_dir: Option<&Path>) -> Result<bool> {
    let started = Instant::now();
    let work = match out_dir {
        Some(d) => d.to_path_buf(),
        None => std::env::temp_dir().join(format!("ac-worker-selftest-{}", std::process::id())),
    };
    std::fs::create_dir_all(&work)?;

    let mut report = json!({
        "version": ac_core::VERSION,
        "exe": std::env::current_exe().ok(),
        "resources": {
            "bin_dir": res.bin_dir, "models_dir": res.models_dir,
            "onnxruntime_dll": file_info(&res.ort_dll()),
            "pdfium_dll": file_info(&res.pdfium_dll()),
        },
        "work_dir": work,
    });

    let ocr_section = section(|| ocr_test(res, &work));
    let pdf_section = section(|| pdf_test(res, &work));
    let mt_section = section(|| mt_test(res));
    let ok = [&ocr_section, &pdf_section, &mt_section]
        .iter()
        .all(|s| s["ok"] == json!(true));
    report["ocr"] = ocr_section;
    report["pdf"] = pdf_section;
    report["mt"] = mt_section;
    report["ok"] = json!(ok);
    report["total_ms"] = json!(started.elapsed().as_millis() as u64);

    println!("{}", serde_json::to_string_pretty(&report)?);
    if out_dir.is_none() {
        let _ = std::fs::remove_dir_all(&work);
    }
    Ok(ok)
}

fn section(f: impl FnOnce() -> Result<Value>) -> Value {
    match f() {
        Ok(v) => v,
        Err(e) => {
            tracing::error!("selftest: {e:#}");
            json!({"ok": false, "error": format!("{e:#}")})
        }
    }
}

fn file_info(p: &Path) -> Value {
    match std::fs::metadata(p) {
        Ok(m) => json!({"path": p, "bytes": m.len()}),
        Err(_) => json!({"path": p, "missing": true}),
    }
}

// --- OCR -------------------------------------------------------------------------------------

fn ocr_test(res: &Resources, work: &Path) -> Result<Value> {
    let expected = SAMPLE_LINES.join("\n");
    let img = render_sample_image()?;
    let img_path = work.join("ocr-sample.png");
    img.save(&img_path)?;

    let t = Instant::now();
    ocr::init_ort(&res.ort_dll())?;
    let ort_ms = t.elapsed().as_millis() as u64;

    let t = Instant::now();
    let mut engine = PaddleEngine::new(&res.ocr_dir())?;
    let build_ms = t.elapsed().as_millis() as u64;

    let t = Instant::now();
    let page = engine.recognize(&img)?;
    let first_ms = t.elapsed().as_millis() as u64;
    let t = Instant::now();
    let page2 = engine.recognize(&img)?;
    let warm_ms = t.elapsed().as_millis() as u64;
    debug_assert_eq!(page.text(), page2.text());

    let got = page.text();
    let sim = similarity(&expected, &got);
    Ok(json!({
        "ok": sim >= 0.9,
        "models": {
            "det": file_info(&res.ocr_dir().join(ocr::DET_MODEL)),
            "rec": file_info(&res.ocr_dir().join(ocr::REC_MODEL)),
            "dict": file_info(&res.ocr_dir().join(ocr::DICT)),
            "doc_orientation": file_info(&res.ocr_dir().join(ocr::DOC_ORI_MODEL)),
            "textline_orientation": file_info(&res.ocr_dir().join(ocr::LINE_ORI_MODEL)),
        },
        "intra_threads": ocr::INTRA_THREADS,
        "image": {"path": img_path, "width": img.width(), "height": img.height()},
        "ort_load_ms": ort_ms,
        "pipeline_build_ms": build_ms,
        "first_run_ms": first_ms,
        "warm_run_ms": warm_ms,
        "expected": expected,
        "recognized": got,
        "similarity": round3(sim),
        "lines": page.lines,
    }))
}

/// Dibuja [`SAMPLE_LINES`] con una fuente del sistema (solo en tiempo de prueba).
pub fn render_sample_image() -> Result<DynamicImage> {
    let font_path = FONT_CANDIDATES
        .iter()
        .map(Path::new)
        .find(|p| p.is_file())
        .context("no se encontró una fuente TrueType del sistema para la imagen de prueba")?;
    let bytes = std::fs::read(font_path)?;
    let font = ab_glyph::FontVec::try_from_vec(bytes).context("fuente inválida")?;
    let (w, line_h, size) = (1500u32, 70i32, 42.0f32);
    let mut img = RgbImage::from_pixel(
        w,
        (SAMPLE_LINES.len() as i32 * line_h + 60) as u32,
        Rgb([255, 255, 255]),
    );
    for (i, line) in SAMPLE_LINES.iter().enumerate() {
        imageproc::drawing::draw_text_mut(
            &mut img,
            Rgb([20, 20, 20]),
            40,
            30 + i as i32 * line_h,
            size,
            &font,
            line,
        );
    }
    Ok(DynamicImage::ImageRgb8(img))
}

// --- PDF -------------------------------------------------------------------------------------

fn pdf_test(res: &Resources, work: &Path) -> Result<Value> {
    let pdf_path = work.join("sample.pdf");
    std::fs::write(&pdf_path, pdf::minimal_pdf(SAMPLE_LINES))?;

    let t = Instant::now();
    let engine = PdfEngine::new(&res.pdfium_dll())?;
    let load_ms = t.elapsed().as_millis() as u64;

    let t = Instant::now();
    let pages = engine.extract_text(&pdf_path, None)?;
    let text_ms = t.elapsed().as_millis() as u64;
    let text = pages.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n");
    let text_sim = similarity(&SAMPLE_LINES.join("\n"), &text);

    let t = Instant::now();
    let img = engine.render_page(&pdf_path, 0, 300.0)?;
    let render_ms = t.elapsed().as_millis() as u64;
    let png = work.join("sample-page0-300dpi.png");
    img.save(&png)?;

    // Página renderizada -> OCR (cadena completa del convertidor), si ORT ya está disponible.
    let ocr_of_render = (|| -> Result<Value> {
        ocr::init_ort(&res.ort_dll())?;
        let mut eng = PaddleEngine::new(&res.ocr_dir())?;
        let t = Instant::now();
        let page = eng.recognize(&img)?;
        let got = page.text();
        Ok(json!({"ms": t.elapsed().as_millis() as u64, "text": got,
                  "similarity": round3(similarity(&SAMPLE_LINES.join("\n"), &got))}))
    })()
    .unwrap_or_else(|e| json!({"error": format!("{e:#}")}));

    if pages.len() != 1 {
        bail!("se esperaba 1 página, hay {}", pages.len());
    }
    Ok(json!({
        "ok": text_sim >= 0.99 && img.width() > 2000,
        "pdfium_load_ms": load_ms,
        "pages": pages.len(),
        "page_size_pt": [pages[0].width_pt, pages[0].height_pt],
        "text_ms": text_ms,
        "text": text,
        "text_similarity": round3(text_sim),
        "render_300dpi": {"ms": render_ms, "width": img.width(), "height": img.height(), "png": png},
        "ocr_of_render": ocr_of_render,
    }))
}

// --- MT --------------------------------------------------------------------------------------

fn mt_test(res: &Resources) -> Result<Value> {
    if !mt::AVAILABLE {
        bail!("binario sin la feature mt-ct2 (usar `cargo xtask build-worker`)");
    }
    let mut out = json!({"engine": "ctranslate2 (ct2rs 0.11.4)", "compute_type": "int8", "threads": mt::THREADS});
    let mut all_ok = true;
    for (src, tgt, text) in [("es", "en", ES_SENTENCE), ("en", "es", EN_SENTENCE)] {
        let dir = res.mt_dir(src, tgt);
        let t = Instant::now();
        let tr = mt::Translator::new(&dir)?;
        let load_ms = t.elapsed().as_millis() as u64;
        let t = Instant::now();
        let translated = tr.translate(text)?;
        let first_ms = t.elapsed().as_millis() as u64;
        let t = Instant::now();
        let _ = tr.translate(text)?;
        let warm_ms = t.elapsed().as_millis() as u64;
        let ok = !translated.trim().is_empty() && translated.trim() != text;
        all_ok &= ok;
        out[format!("{src}_{tgt}")] = json!({
            "model": file_info(&dir.join("model.bin")),
            "load_ms": load_ms, "first_ms": first_ms, "warm_ms": warm_ms,
            "source": text, "output": translated, "ok": ok,
        });
    }
    out["ok"] = json!(all_ok);
    Ok(out)
}

// --- utilidades --------------------------------------------------------------------------------

fn normalize(s: &str) -> Vec<char> {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect()
}

/// 1 - CER (distancia de Levenshtein por caracteres sobre texto con espacios normalizados).
pub fn similarity(expected: &str, got: &str) -> f64 {
    let a = normalize(expected);
    let b = normalize(got);
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - prev[b.len()] as f64 / a.len().max(b.len()) as f64
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_basics() {
        assert_eq!(similarity("abc", "abc"), 1.0);
        assert_eq!(similarity("a  b\nc", "a b c"), 1.0);
        assert!((similarity("abcd", "abce") - 0.75).abs() < 1e-9);
        assert_eq!(similarity("", ""), 1.0);
        assert_eq!(similarity("abc", ""), 0.0);
    }

    #[test]
    fn sample_image_renders_if_font_available() {
        if FONT_CANDIDATES.iter().any(|p| Path::new(p).is_file()) {
            let img = render_sample_image().unwrap();
            assert!(img.width() > 1000);
            // Hay píxeles oscuros (texto dibujado).
            assert!(img.to_luma8().pixels().any(|p| p.0[0] < 100));
        }
    }
}
