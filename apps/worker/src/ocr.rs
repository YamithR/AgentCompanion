//! OCR: trait propio [`OcrEngine`] y motor PaddleOCR (PP-OCRv6 **Small**) sobre oar-ocr + ONNX Runtime.
//!
//! ONNX Runtime se carga por **ruta absoluta** (`ort` con `load-dynamic`) y el entorno se entrega a
//! oar-ocr antes de crear cualquier sesión, para que nunca se use `onnxruntime.dll` de System32.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use image::DynamicImage;
use oar_ocr::core::config::OrtSessionConfig;
use oar_ocr::domain::tasks::TextDetectionConfig;
use oar_ocr::oarocr::{OAROCR, OAROCRBuilder};
use serde::Serialize;

/// Hilos intra-op fijos por sesión (reproducibilidad y no saturar la máquina del usuario).
pub const INTRA_THREADS: usize = 4;

pub const DET_MODEL: &str = "pp-ocrv6_small_det.onnx";
pub const REC_MODEL: &str = "pp-ocrv6_small_rec.onnx";
pub const DICT: &str = "ppocrv6_dict.txt";
pub const DOC_ORI_MODEL: &str = "pp-lcnet_x1_0_doc_ori.onnx";
pub const LINE_ORI_MODEL: &str = "pp-lcnet_x0_25_textline_ori.onnx";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OcrLine {
    pub text: String,
    /// `[x_min, y_min, x_max, y_max]` en píxeles de la imagen de entrada.
    pub bbox: [f32; 4],
    pub confidence: f32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct OcrPage {
    pub lines: Vec<OcrLine>,
}

impl OcrPage {
    /// Texto en orden de lectura simple (y, luego x), una línea por región.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub trait OcrEngine {
    fn recognize(&mut self, img: &DynamicImage) -> Result<OcrPage>;
}

static ORT_DLL: OnceLock<std::result::Result<PathBuf, String>> = OnceLock::new();

/// Carga `onnxruntime.dll` desde una ruta absoluta y registra el entorno en oar-ocr (una vez por proceso).
pub fn init_ort(dll: &Path) -> Result<()> {
    let r = ORT_DLL.get_or_init(|| {
        let run = || -> Result<PathBuf> {
            if !dll.is_absolute() {
                bail!("la ruta de onnxruntime.dll debe ser absoluta: {}", dll.display());
            }
            if !dll.is_file() {
                bail!("no existe {}", dll.display());
            }
            let env = ort::init_from(dll)
                .map_err(|e| anyhow!("no se pudo cargar {}: {e}", dll.display()))?
                .with_name("ac-worker")
                .with_telemetry(false)
                .build()
                .map_err(|e| anyhow!("ort::Environment: {e}"))?;
            // ORT registra en `info` cada asignación de memoria: solo avisos y errores al log.
            env.set_log_level(ort::logging::LogLevel::Warning);
            oar_ocr::core::inference::set_ort_environment(env)
                .map_err(|e| anyhow!("oar-ocr set_ort_environment: {e}"))?;
            tracing::info!(dll = %dll.display(), "ONNX Runtime cargado");
            Ok(dll.to_path_buf())
        };
        run().map_err(|e| format!("{e:#}"))
    });
    match r {
        Ok(p) if p == dll => Ok(()),
        Ok(p) => bail!("ONNX Runtime ya estaba cargado desde {}", p.display()),
        Err(e) => bail!("{e}"),
    }
}

/// Motor PaddleOCR con la cadena explícita PP-OCRv6 Small + orientación de página y de línea.
pub struct PaddleEngine {
    ocr: OAROCR,
}

impl PaddleEngine {
    /// `ocr_dir` contiene los modelos (`models\ocr`). Requiere [`init_ort`] antes.
    pub fn new(ocr_dir: &Path) -> Result<Self> {
        let need = |f: &str| -> Result<PathBuf> {
            let p = ocr_dir.join(f);
            if p.is_file() {
                Ok(p)
            } else {
                bail!("falta el modelo OCR {}", p.display())
            }
        };
        let det = need(DET_MODEL)?;
        let rec = need(REC_MODEL)?;
        let dict = need(DICT)?;
        let doc_ori = need(DOC_ORI_MODEL)?;
        let line_ori = need(LINE_ORI_MODEL)?;
        // Valores oficiales de PaddleOCR para PP-OCRv6 small (los mismos que el preset privado
        // `pp_ocrv6_detection_config` de oar-ocr): thresh 0.2, box_thresh 0.45, unclip 1.4, 3000 candidatos.
        let det_cfg = TextDetectionConfig {
            score_threshold: 0.2,
            box_threshold: 0.45,
            unclip_ratio: 1.4,
            max_candidates: 3000,
            ..TextDetectionConfig::default()
        };
        // Con una `OrtSessionConfig` propia, oar-ocr no fija el nivel de log de la sesión: se pide
        // Warning (2) explícitamente para que ORT no emita los `info` de optimización del grafo
        // ("Removing initializer…", "Reserving memory in BFCArena…"). El filtro de tracing
        // (`ac_core::logging::ORT_QUIET_DIRECTIVES`) los descarta igualmente si llegaran.
        let session = OrtSessionConfig::new()
            .with_intra_threads(INTRA_THREADS)
            .with_inter_threads(1)
            .with_log_severity_level(2);
        let ocr = OAROCRBuilder::new(det, rec, dict)
            .text_detection_config(det_cfg)
            .with_document_image_orientation_classification(doc_ori)
            .with_text_line_orientation_classification(line_ori)
            .ort_session(session)
            .build()
            .context("no se pudo construir la cadena OCR (oar-ocr)")?;
        Ok(Self { ocr })
    }
}

impl OcrEngine for PaddleEngine {
    fn recognize(&mut self, img: &DynamicImage) -> Result<OcrPage> {
        let t = Instant::now();
        let rgb = img.to_rgb8();
        let mut results = self.ocr.predict(vec![rgb]).context("oar-ocr predict")?;
        let res = results.pop().context("oar-ocr no devolvió resultado")?;
        let mut lines: Vec<OcrLine> = res
            .text_regions
            .iter()
            .filter_map(|r| {
                let text = r.text.as_ref()?.trim().to_string();
                if text.is_empty() {
                    return None;
                }
                let b = &r.bounding_box;
                Some(OcrLine {
                    text,
                    bbox: [b.x_min(), b.y_min(), b.x_max(), b.y_max()],
                    confidence: r.confidence.unwrap_or(0.0),
                })
            })
            .collect();
        sort_reading_order(&mut lines);
        tracing::debug!(lines = lines.len(), ms = t.elapsed().as_millis() as u64, "ocr");
        Ok(OcrPage { lines })
    }
}

/// Convierte una línea del worker (`bbox` = `[x0, y0, x1, y1]`) a la de `ac_ocr` (`Rect`).
/// La confianza se acota a 0..=1; un valor no finito pasa a 0.
pub fn to_ac_line(l: &OcrLine) -> ac_ocr::OcrLine {
    let b = l.bbox;
    ac_ocr::OcrLine {
        text: l.text.clone(),
        bbox: ac_ocr::Rect {
            x: b[0],
            y: b[1],
            w: (b[2] - b[0]).max(0.0),
            h: (b[3] - b[1]).max(0.0),
        },
        confidence: clamp_confidence(l.confidence),
    }
}

fn clamp_confidence(c: f32) -> f32 {
    if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 }
}

/// Líneas en orden de lectura (`ac_ocr::reading_order`) y su texto normalizado (`ac_ocr::normalize_text`).
/// Cada línea sale una vez; la confianza ya viene acotada.
pub fn reading_output(lines: Vec<OcrLine>) -> (Vec<OcrLine>, String) {
    let ac: Vec<ac_ocr::OcrLine> = lines.iter().map(to_ac_line).collect();
    let order = ac_ocr::reading_order(&ac);
    let mut slots: Vec<Option<OcrLine>> = lines.into_iter().map(Some).collect();
    let ordered: Vec<OcrLine> = order
        .into_iter()
        .filter_map(|i| slots.get_mut(i).and_then(Option::take))
        .map(|mut l| {
            l.confidence = clamp_confidence(l.confidence);
            l
        })
        .collect();
    let joined = ordered.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    (ordered, ac_ocr::normalize_text(&joined))
}

/// Elige el idioma del respaldo de Windows entre los instalados: el primero cuyo subetiqueta primaria es
/// `es`, luego `en`, y si no hay ninguno, el primero de la lista. `None` si no hay idiomas.
pub fn pick_windows_language(installed: &[String]) -> Option<&str> {
    let primary = |t: &str| t.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    for want in ["es", "en"] {
        if let Some(t) = installed.iter().find(|t| primary(t) == want) {
            return Some(t.as_str());
        }
    }
    installed.first().map(String::as_str)
}

/// Motor de respaldo con `Windows.Media.Ocr`. No informa confianza (se devuelve 0.0).
#[cfg(windows)]
pub struct WindowsEngine(ac_winocr::WinOcr);

#[cfg(windows)]
impl OcrEngine for WindowsEngine {
    fn recognize(&mut self, img: &DynamicImage) -> Result<OcrPage> {
        let rgba = img.to_rgba8();
        let page = self
            .0
            .recognize_rgba(rgba.width(), rgba.height(), rgba.as_raw())
            .map_err(anyhow::Error::from)?;
        let lines = page
            .lines
            .into_iter()
            .filter(|l| !l.text.trim().is_empty())
            .map(|l| OcrLine {
                text: l.text.trim().to_string(),
                bbox: l.bbox,
                confidence: 0.0,
            })
            .collect();
        Ok(OcrPage { lines })
    }
}

/// Respaldo OCR: en Windows, el primer idioma instalado (`es`, `en`, otro) con `Windows.Media.Ocr`.
/// `Ok(None)` si no hay ningún idioma de OCR instalado o si no es Windows.
#[cfg(windows)]
pub fn windows_fallback() -> Result<Option<Box<dyn OcrEngine>>> {
    let langs = ac_winocr::available_languages();
    let Some(tag) = pick_windows_language(&langs).map(str::to_owned) else {
        return Ok(None);
    };
    let eng = ac_winocr::engine_for(&tag).with_context(|| format!("motor de OCR de Windows para {tag}"))?;
    Ok(Some(Box::new(WindowsEngine(eng))))
}

#[cfg(not(windows))]
pub fn windows_fallback() -> Result<Option<Box<dyn OcrEngine>>> {
    Ok(None)
}

/// Orden de lectura simple: por filas (solape vertical) y dentro de la fila por x.
pub fn sort_reading_order(lines: &mut [OcrLine]) {
    lines.sort_by(|a, b| {
        let ha = (a.bbox[3] - a.bbox[1]).max(1.0);
        let hb = (b.bbox[3] - b.bbox[1]).max(1.0);
        let same_row = (a.bbox[1] - b.bbox[1]).abs() < 0.5 * ha.min(hb);
        if same_row {
            a.bbox[0].total_cmp(&b.bbox[0])
        } else {
            a.bbox[1].total_cmp(&b.bbox[1])
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: &str, x: f32, y: f32) -> OcrLine {
        OcrLine {
            text: t.into(),
            bbox: [x, y, x + 50.0, y + 20.0],
            confidence: 1.0,
        }
    }

    #[test]
    fn reading_order_rows_then_columns() {
        let mut v = vec![line("c", 0.0, 100.0), line("b", 200.0, 3.0), line("a", 0.0, 0.0)];
        sort_reading_order(&mut v);
        let page = OcrPage { lines: v };
        assert_eq!(page.text(), "a\nb\nc");
    }

    #[test]
    fn bbox_maps_to_rect_and_confidence_is_clamped() {
        let l = OcrLine {
            text: "x".into(),
            bbox: [10.0, 20.0, 60.0, 35.0],
            confidence: 1.7,
        };
        let a = to_ac_line(&l);
        assert_eq!(
            a.bbox,
            ac_ocr::Rect {
                x: 10.0,
                y: 20.0,
                w: 50.0,
                h: 15.0
            }
        );
        assert_eq!(a.confidence, 1.0);
        let nan = OcrLine {
            confidence: f32::NAN,
            ..l.clone()
        };
        assert_eq!(to_ac_line(&nan).confidence, 0.0);
        // Caja invertida: el ancho y el alto no son negativos.
        let inv = OcrLine {
            bbox: [5.0, 5.0, 1.0, 1.0],
            ..l
        };
        assert_eq!(to_ac_line(&inv).bbox.w, 0.0);
    }

    #[test]
    fn reading_output_orders_and_normalizes() {
        let lines = vec![
            OcrLine {
                text: "  segunda   línea ".into(),
                bbox: [0.0, 30.0, 80.0, 50.0],
                confidence: 0.9,
            },
            OcrLine {
                text: "derecha".into(),
                bbox: [200.0, 0.0, 260.0, 20.0],
                confidence: 0.8,
            },
            OcrLine {
                text: "primera".into(),
                bbox: [0.0, 0.0, 80.0, 20.0],
                confidence: 2.0,
            },
        ];
        let (ordered, text) = reading_output(lines);
        let texts: Vec<&str> = ordered.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["primera", "derecha", "  segunda   línea "]);
        assert_eq!(text, "primera\nderecha\nsegunda línea");
        assert_eq!(ordered[0].confidence, 1.0);
    }

    #[test]
    fn reading_output_handles_empty_page() {
        let (ordered, text) = reading_output(Vec::new());
        assert!(ordered.is_empty());
        assert_eq!(text, "");
    }

    #[test]
    fn windows_language_prefers_spanish_then_english() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_windows_language(&s(&["fr-FR", "en-US", "es-ES"])), Some("es-ES"));
        assert_eq!(pick_windows_language(&s(&["fr-FR", "en-GB"])), Some("en-GB"));
        assert_eq!(pick_windows_language(&s(&["fr-FR", "de-DE"])), Some("fr-FR"));
        // "esperanto" no es la subetiqueta "es".
        assert_eq!(pick_windows_language(&s(&["esperanto", "de-DE"])), Some("esperanto"));
        assert_eq!(pick_windows_language(&[]), None);
    }
}
