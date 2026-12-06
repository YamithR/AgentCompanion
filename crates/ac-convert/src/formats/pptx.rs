//! PPTX: cada diapositiva se convierte en el encabezado "Diapositiva N" seguido de sus párrafos,
//! listas y tablas. El orden es el de `sldIdLst` en `ppt/presentation.xml` (no el número del nombre
//! de archivo, que no cambia al reordenar o borrar diapositivas). Sin esa lista se usa el orden
//! numérico de `ppt/slides/slideN.xml`. Las notas del orador no se incluyen.

use std::path::Path;

use super::FormatReader;
use super::image::Pictures;
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::error::corrupt;
use crate::model::{Block, Builder, Doc};
use crate::xmldom::{self, Element};
use crate::zipio::{self, Package};

pub(crate) struct Pptx;

impl FormatReader for Pptx {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let mut zip = zipio::open(path, ctx)?;
        let names = zipio::names(&zip);
        let media = names.iter().filter(|n| n.starts_with("ppt/media/")).count();
        ctx.report.images_found = u32::try_from(media).unwrap_or(u32::MAX);

        let slides = slide_order(&mut zip, &names, ctx)?;
        let bullets = master_bullets(&mut zip, ctx)?;

        let mut out = Builder::default();
        let mut seq = 0;
        for (number, name) in slides {
            ctx.check()?;
            let bytes =
                zipio::read_entry(&mut zip, &name, ctx)?.ok_or_else(|| corrupt(format_args!("pptx: falta {name}")))?;
            let root = xmldom::parse(&bytes)?;
            out.block(Block::Heading {
                level: 2,
                text: format!("Diapositiva {number}"),
            });
            if let Some(tree) = root.child("cSld").and_then(|c| c.child("spTree")) {
                let mut pics = Pictures::for_part(&mut zip, &name, seq, ctx)?;
                shapes(tree, &bullets, &mut pics, &mut out, ctx)?;
                seq = pics.seq;
            }
        }
        Ok(out.finish())
    }
}

/// Diapositivas (posición en la presentación, nombre de la parte) en el orden que muestra
/// PowerPoint. Si falta `presentation.xml` o no lista ninguna diapositiva válida, se usa el orden
/// numérico de los nombres (slide2 antes que slide10).
fn slide_order(zip: &mut Package, names: &[String], ctx: &mut Ctx<'_>) -> Result<Vec<(u32, String)>, ConvertError> {
    if let Some(parts) = presentation_parts(zip, names, ctx)?
        && !parts.is_empty()
    {
        return Ok(parts
            .into_iter()
            .enumerate()
            .map(|(i, part)| (u32::try_from(i + 1).unwrap_or(u32::MAX), part))
            .collect());
    }
    let mut slides: Vec<(u32, String)> = names
        .iter()
        .filter_map(|n| slide_number(n).map(|num| (num, n.clone())))
        .collect();
    slides.sort();
    Ok(slides
        .into_iter()
        .enumerate()
        .map(|(i, (_, part))| (u32::try_from(i + 1).unwrap_or(u32::MAX), part))
        .collect())
}

/// Partes de diapositiva en el orden de `p:sldIdLst`, resueltas con `ppt/_rels/presentation.xml.rels`.
/// Solo se aceptan partes que existen en el paquete. `None` si falta `presentation.xml`.
fn presentation_parts(
    zip: &mut Package,
    names: &[String],
    ctx: &mut Ctx<'_>,
) -> Result<Option<Vec<String>>, ConvertError> {
    let Some(pres_bytes) = zipio::read_entry(zip, "ppt/presentation.xml", ctx)? else {
        return Ok(None);
    };
    let pres = xmldom::parse(&pres_bytes)?;
    let rel_ids: Vec<String> = pres
        .child("sldIdLst")
        .map(|list| {
            list.elements("sldId")
                .filter_map(|slide| {
                    // `id` (numérico) y `r:id` se leen con el mismo nombre local: el de referencia no es numérico.
                    slide
                        .attrs
                        .iter()
                        .filter(|(k, _)| k == "id")
                        .map(|(_, v)| v.as_str())
                        .find(|v| !v.bytes().all(|b| b.is_ascii_digit()))
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();
    if rel_ids.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let Some(rels_bytes) = zipio::read_entry(zip, "ppt/_rels/presentation.xml.rels", ctx)? else {
        return Ok(Some(Vec::new()));
    };
    let rels = xmldom::parse(&rels_bytes)?;
    let mut parts = Vec::new();
    for id in rel_ids {
        let target = rels
            .elements("Relationship")
            .find(|r| r.attr("Id") == Some(id.as_str()))
            .and_then(|r| r.attr("Target"));
        let Some(target) = target else {
            continue;
        };
        let part = match target.strip_prefix('/') {
            Some(absolute) => absolute.to_owned(),
            None => format!("ppt/{target}"),
        };
        if names.contains(&part) && slide_number(&part).is_some() {
            parts.push(part);
        }
    }
    Ok(Some(parts))
}

/// Número N de `ppt/slides/slideN.xml`; `None` para cualquier otra entrada.
fn slide_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Recorre las formas de un árbol (grupos incluidos) en orden de dibujo.
fn shapes(
    tree: &Element,
    bullets: &MasterBullets,
    pics: &mut Pictures<'_>,
    out: &mut Builder,
    ctx: &mut Ctx<'_>,
) -> Result<(), ConvertError> {
    for shape in tree.child_elements() {
        match shape.name.as_str() {
            "sp" => {
                if let Some(body) = shape.child("txBody") {
                    text_body(body, is_body_placeholder(shape), bullets, out);
                }
            }
            "graphicFrame" => {
                if let Some(tbl) = shape.find_descendant("tbl") {
                    let rows = table(tbl);
                    if !rows.is_empty() {
                        out.block(Block::Table { rows });
                    }
                }
            }
            "pic" => {
                let alt = shape
                    .find_descendant("cNvPr")
                    .and_then(|c| c.attr("descr").or_else(|| c.attr("name")))
                    .unwrap_or("")
                    .to_owned();
                let rid = shape.find_descendant("blip").and_then(|b| b.attr("embed"));
                let block = pics.block(ctx, alt, rid)?;
                out.block(block);
            }
            "grpSp" => shapes(shape, bullets, pics, out, ctx)?,
            _ => {}
        }
    }
    Ok(())
}

/// Viñeta heredada por nivel (0 a 8) del `bodyStyle` del patrón: `Some(true)` numerada, `Some(false)`
/// con marcador, `None` sin viñeta.
type MasterBullets = [Option<bool>; 9];

/// Viñetas por nivel de `ppt/slideMasters/slideMaster1.xml` (`p:txStyles/p:bodyStyle`). Sin patrón, ninguna.
fn master_bullets(zip: &mut Package, ctx: &mut Ctx<'_>) -> Result<MasterBullets, ConvertError> {
    let mut out: MasterBullets = [None; 9];
    let Some(bytes) = zipio::read_entry(zip, "ppt/slideMasters/slideMaster1.xml", ctx)? else {
        return Ok(out);
    };
    let root = xmldom::parse(&bytes)?;
    let Some(body_style) = root.child("txStyles").and_then(|t| t.child("bodyStyle")) else {
        return Ok(out);
    };
    for (level, slot) in out.iter_mut().enumerate() {
        let Some(lvl) = body_style.child(&format!("lvl{}pPr", level + 1)) else {
            continue;
        };
        *slot = if lvl.child("buNone").is_some() {
            None
        } else if lvl.child("buAutoNum").is_some() {
            Some(true)
        } else if lvl.child("buChar").is_some() {
            Some(false)
        } else {
            None
        };
    }
    Ok(out)
}

/// Marcador de cuerpo: el texto de la forma va en un patrón de contenido (`ph` sin tipo, `body` u `obj`).
fn is_body_placeholder(shape: &Element) -> bool {
    shape
        .child("nvSpPr")
        .and_then(|n| n.child("nvPr"))
        .and_then(|n| n.child("ph"))
        .is_some_and(|ph| matches!(ph.attr("type"), None | Some("body" | "obj")))
}

/// Párrafos de un cuerpo de texto. Las viñetas y numeraciones forman listas.
fn text_body(body: &Element, body_placeholder: bool, bullets: &MasterBullets, out: &mut Builder) {
    for p in body.elements("p") {
        let text = paragraph_text(p);
        if text.trim().is_empty() {
            continue;
        }
        let ppr = p.child("pPr");
        let own = ppr.and_then(|ppr| {
            if ppr.child("buAutoNum").is_some() {
                Some(true)
            } else if ppr.child("buChar").is_some() {
                Some(false)
            } else {
                None
            }
        });
        // Sin viñeta propia, un marcador de texto de la plantilla (`bodyStyle` del patrón) la hereda.
        // `buNone` la quita de forma explícita.
        let bullet = own.or_else(|| {
            let suppressed = ppr.is_some_and(|x| x.child("buNone").is_some());
            if !body_placeholder || suppressed {
                return None;
            }
            let level = ppr
                .and_then(|x| x.attr("lvl"))
                .and_then(|l| l.parse::<usize>().ok())
                .unwrap_or(0)
                .min(8);
            bullets[level]
        });
        match bullet {
            Some(ordered) => out.list_item(ordered, text.trim().to_owned()),
            None => out.block(Block::Para {
                text: text.trim().to_owned(),
            }),
        }
    }
}

/// Texto de un párrafo DrawingML: `a:t` y saltos `a:br`.
fn paragraph_text(p: &Element) -> String {
    let mut text = String::new();
    append_runs(p, &mut text);
    text
}

fn append_runs(el: &Element, text: &mut String) {
    for child in el.child_elements() {
        match child.name.as_str() {
            "pPr" => {}
            "t" => text.push_str(&child.own_text()),
            "br" => text.push('\n'),
            _ => append_runs(child, text),
        }
    }
}

/// Filas de una tabla `a:tbl`.
fn table(tbl: &Element) -> Vec<Vec<String>> {
    tbl.elements("tr")
        .map(|tr| {
            tr.elements("tc")
                .map(|tc| {
                    tc.child("txBody")
                        .map(|body| {
                            body.elements("p")
                                .map(paragraph_text)
                                .map(|t| t.trim().to_owned())
                                .filter(|t| !t.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::slide_number;

    #[test]
    fn slide_names_parse_numerically() {
        assert_eq!(slide_number("ppt/slides/slide10.xml"), Some(10));
        assert_eq!(slide_number("ppt/slides/slide2.xml"), Some(2));
        assert_eq!(slide_number("ppt/slides/_rels/slide2.xml.rels"), None);
        assert_eq!(slide_number("ppt/slides/slidex.xml"), None);
    }
}
