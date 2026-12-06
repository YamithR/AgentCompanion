//! Imágenes con OCR. Dos usos:
//! - Imagen suelta (JPG, PNG, BMP, TIFF, WEBP, GIF): cada fotograma reconocido es un párrafo, separado
//!   del anterior por un salto de página. Sin OCR devuelve `OcrUnavailable`.
//! - Imágenes embebidas en DOCX, PPTX y hojas: [`Pictures`] resuelve `r:embed` con las relaciones de la
//!   parte, y [`embedded_text`] hace el OCR con la política de tamaño mínimo (`embedded = true`).
//!
//! Los fallos de OCR de una imagen embebida son avisos (`ocrImageError:<n>`) y no abortan el documento.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use ac_ocr::normalize_text;

use super::FormatReader;
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::error::{corrupt, limit};
use crate::model::{Block, Doc};
use crate::xmldom::{self, Element};
use crate::zipio::{self, Package};

/// Fotogramas máximos de una imagen (p. ej. un TIFF multipágina).
const MAX_OCR_FRAMES: u32 = 1_000;
/// Llamadas `image_text` máximas por documento para imágenes embebidas. Lo que excede se omite.
const MAX_EMBEDDED_OCR_CALLS: u32 = 1_000;

pub(crate) struct Image;

impl FormatReader for Image {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let Some(ocr) = ctx.ocr else {
            return Err(ConvertError::OcrUnavailable);
        };
        let bytes = super::read_capped(path, ctx.limits.max_input_bytes)?;
        let frames = ocr.image_frames(&bytes)?;
        if frames > MAX_OCR_FRAMES {
            return Err(limit("ocrFrames"));
        }
        let mut doc = Doc::default();
        for frame in 0..frames {
            ctx.check()?;
            let text = ocr.image_text(&bytes, frame, false)?.unwrap_or_default();
            ctx.report.ocr_images = ctx.report.ocr_images.saturating_add(1);
            let text = normalize_text(&text);
            if text.is_empty() {
                continue;
            }
            if !doc.blocks.is_empty() {
                doc.push(Block::PageBreak);
            }
            doc.push(Block::Para { text });
        }
        ctx.close_images();
        Ok(doc)
    }
}

/// Relación de un paquete: tipo y parte de destino ya resuelta (ruta completa dentro del ZIP).
pub(crate) struct Rel {
    pub(crate) kind: String,
    pub(crate) target: String,
}

/// Relaciones de la parte `part` (p. ej. `word/document.xml` lee `word/_rels/document.xml.rels`), por Id.
/// Se omiten los destinos externos. Vacío si la parte no tiene fichero de relaciones.
pub(crate) fn relationships(
    zip: &mut Package,
    part: &str,
    ctx: &mut Ctx<'_>,
) -> Result<BTreeMap<String, Rel>, ConvertError> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let rels_name = if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    };
    let mut out = BTreeMap::new();
    let Some(bytes) = zipio::read_entry(zip, &rels_name, ctx)? else {
        return Ok(out);
    };
    let root = xmldom::parse(&bytes)?;
    for rel in root.elements("Relationship") {
        if rel.attr("TargetMode") == Some("External") {
            continue;
        }
        let (Some(id), Some(target)) = (rel.attr("Id"), rel.attr("Target")) else {
            continue;
        };
        out.insert(
            id.to_owned(),
            Rel {
                kind: rel.attr("Type").unwrap_or("").to_owned(),
                target: join_part(dir, target),
            },
        );
    }
    Ok(out)
}

/// Resuelve `target` (relativo a `dir`, o absoluto si empieza por `/`) a una ruta normalizada del ZIP.
pub(crate) fn join_part(dir: &str, target: &str) -> String {
    let (base, rest) = match target.strip_prefix('/') {
        Some(absolute) => ("", absolute),
        None => (dir, target),
    };
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for segment in rest.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// Descendientes con el nombre local `name`, en orden de documento.
pub(crate) fn collect_named<'a>(el: &'a Element, name: &str, out: &mut Vec<&'a Element>) {
    for child in el.child_elements() {
        if child.name == name {
            out.push(child);
        }
        collect_named(child, name, out);
    }
}

/// Bytes de una parte de medio. `None` si no existe o supera `max_input_bytes` (se omite).
pub(crate) fn read_media(zip: &mut Package, name: &str, ctx: &mut Ctx<'_>) -> Result<Option<Vec<u8>>, ConvertError> {
    let Ok(entry) = zip.by_name(name) else {
        return Ok(None);
    };
    let cap = ctx.limits.max_input_bytes;
    let mut buf = Vec::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| corrupt(format_args!("{name}: {e}")))?;
    if buf.len() as u64 > cap {
        return Ok(None);
    }
    ctx.add_bytes(buf.len() as u64)?;
    Ok(Some(buf))
}

/// Tolera un XML auxiliar mal formado (relaciones, hojas de dibujo): sin ese dato, la imagen se
/// conserva como marcador. Los errores de cancelación y de límites se propagan.
pub(crate) fn lenient<T: Default>(result: Result<T, ConvertError>) -> Result<T, ConvertError> {
    match result {
        Err(ConvertError::Corrupt(_)) => Ok(T::default()),
        other => other,
    }
}

/// Texto OCR de una imagen embebida (todos sus fotogramas). `None` si la política la omite, si no hay
/// texto o si falló el OCR (en ese caso se emite `ocrImageError:<seq>`). `seq` es el número de la imagen
/// en el documento (base 1).
pub(crate) fn embedded_text(ctx: &mut Ctx<'_>, bytes: &[u8], seq: u32) -> Result<Option<String>, ConvertError> {
    let Some(ocr) = ctx.ocr else {
        return Ok(None);
    };
    // Tras un `OcrUnavailable` no se pide más OCR en el documento (el aviso ya se emitió).
    if ctx.ocr_disabled {
        return Ok(None);
    }
    if ctx.ocr_calls >= MAX_EMBEDDED_OCR_CALLS {
        ctx.report.images_skipped = ctx.report.images_skipped.saturating_add(1);
        return Ok(None);
    }
    let frames = match ocr.image_frames(bytes) {
        Ok(n) => n.min(MAX_OCR_FRAMES),
        Err(ConvertError::Cancelled) => return Err(ConvertError::Cancelled),
        Err(ConvertError::OcrUnavailable) => {
            disable_ocr(ctx);
            return Ok(None);
        }
        Err(_) => {
            ctx.warn(format!("ocrImageError:{seq}"));
            return Ok(None);
        }
    };
    let mut ran = false;
    // Un fallo o una falta de motor ya avisados: no cuenta como imagen omitida por política.
    let mut failed = false;
    let mut parts = Vec::new();
    for frame in 0..frames {
        ctx.check()?;
        if ctx.ocr_calls >= MAX_EMBEDDED_OCR_CALLS {
            break;
        }
        ctx.ocr_calls += 1;
        match ocr.image_text(bytes, frame, true) {
            Ok(Some(text)) => {
                ran = true;
                ctx.report.ocr_images = ctx.report.ocr_images.saturating_add(1);
                let text = normalize_text(&text);
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            Ok(None) => {}
            Err(ConvertError::Cancelled) => return Err(ConvertError::Cancelled),
            Err(ConvertError::OcrUnavailable) => {
                disable_ocr(ctx);
                failed = true;
                break;
            }
            Err(_) => {
                // Se conserva el texto de los fotogramas anteriores; el resto se descarta.
                ctx.warn(format!("ocrImageError:{seq}"));
                failed = true;
                break;
            }
        }
    }
    if !ran {
        if !failed {
            ctx.report.images_skipped = ctx.report.images_skipped.saturating_add(1);
        }
        return Ok(None);
    }
    Ok((!parts.is_empty()).then(|| parts.join("\n")))
}

/// Motor OCR no disponible: se desactiva el OCR del resto del documento y se avisa una sola vez.
fn disable_ocr(ctx: &mut Ctx<'_>) {
    if !ctx.ocr_disabled {
        ctx.ocr_disabled = true;
        ctx.warn("ocrUnavailable");
    }
}

/// Imágenes de un paquete OOXML: paquete abierto, relaciones de la parte que se lee y el número de
/// imagen en el documento (para `ocrImageError:<n>`).
pub(crate) struct Pictures<'z> {
    pub(crate) zip: &'z mut Package,
    /// Id de relación → parte de medio (vacío si no hay OCR embebido: no se leen relaciones).
    targets: BTreeMap<String, String>,
    /// Imágenes vistas hasta ahora en el documento (base 1 al emitir).
    pub(crate) seq: u32,
}

impl<'z> Pictures<'z> {
    /// Prepara las imágenes de la parte `part`. Con OCR embebido, lee sus relaciones.
    pub(crate) fn for_part(
        zip: &'z mut Package,
        part: &str,
        seq: u32,
        ctx: &mut Ctx<'_>,
    ) -> Result<Self, ConvertError> {
        let targets = if ctx.embedded_ocr() {
            lenient(relationships(zip, part, ctx))?
                .into_iter()
                .map(|(id, rel)| (id, rel.target))
                .collect()
        } else {
            BTreeMap::new()
        };
        Ok(Self { zip, targets, seq })
    }

    /// Bloque de una imagen embebida referenciada por `rid`. Sin OCR, o sin texto reconocido, es
    /// `Block::Image` con su texto alternativo.
    pub(crate) fn block(&mut self, ctx: &mut Ctx<'_>, alt: String, rid: Option<&str>) -> Result<Block, ConvertError> {
        self.seq = self.seq.saturating_add(1);
        let part = rid
            .filter(|_| ctx.embedded_ocr())
            .and_then(|id| self.targets.get(id))
            .cloned();
        let Some(part) = part else {
            return Ok(Block::Image { alt });
        };
        let Some(bytes) = read_media(&mut *self.zip, &part, ctx)? else {
            ctx.report.images_skipped = ctx.report.images_skipped.saturating_add(1);
            return Ok(Block::Image { alt });
        };
        Ok(match embedded_text(ctx, &bytes, self.seq)? {
            Some(text) => Block::ImageText { alt, text },
            None => Block::Image { alt },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_targets_resolve_against_the_part_directory() {
        assert_eq!(join_part("word", "media/image1.png"), "word/media/image1.png");
        assert_eq!(join_part("ppt/slides", "../media/image2.jpeg"), "ppt/media/image2.jpeg");
        assert_eq!(join_part("xl/drawings", "../media/./image3.png"), "xl/media/image3.png");
        assert_eq!(join_part("word", "/word/media/x.png"), "word/media/x.png");
        assert_eq!(join_part("", "../../../a.png"), "a.png");
    }
}
