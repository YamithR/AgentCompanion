//! DOCX: `word/document.xml` con estilos (encabezados), numeración (listas), tablas e imágenes
//! (`word/media`). Las notas, encabezados y pies de página no se incluyen.

use std::collections::BTreeMap;
use std::path::Path;

use super::FormatReader;
use super::image::Pictures;
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::error::corrupt;
use crate::model::{Block, Builder, Doc};
use crate::xmldom::{self, Element};
use crate::zipio;

pub(crate) struct Docx;

/// Estilos de párrafo con nivel de encabezado (id de estilo → nivel).
type Headings = BTreeMap<String, u8>;
/// Numeración: id de lista → `true` si es numerada.
type Numbering = BTreeMap<String, bool>;
/// Estilos de párrafo con numeración propia, también heredada por `basedOn`: id de estilo → id de lista.
type StyleNumbering = BTreeMap<String, String>;

impl FormatReader for Docx {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let mut zip = zipio::open(path, ctx)?;
        let media = zipio::names(&zip)
            .iter()
            .filter(|n| n.starts_with("word/media/"))
            .count();
        ctx.report.images_found = u32::try_from(media).unwrap_or(u32::MAX);

        let styles = match zipio::read_entry(&mut zip, "word/styles.xml", ctx)? {
            Some(bytes) => Some(xmldom::parse(&bytes)?),
            None => None,
        };
        let headings = styles.as_ref().map(heading_styles).unwrap_or_default();
        let style_numbering = styles.as_ref().map(style_numbering).unwrap_or_default();
        let numbering = match zipio::read_entry(&mut zip, "word/numbering.xml", ctx)? {
            Some(bytes) => numbering_kinds(&xmldom::parse(&bytes)?),
            None => Numbering::new(),
        };
        let document = zipio::read_entry(&mut zip, "word/document.xml", ctx)?
            .ok_or_else(|| corrupt("docx: falta word/document.xml"))?;
        let root = xmldom::parse(&document)?;
        let body = root.child("body").ok_or_else(|| corrupt("docx: falta w:body"))?;

        let mut pics = Pictures::for_part(&mut zip, "word/document.xml", 0, ctx)?;
        let mut out = Builder::default();
        walk_blocks(body, &headings, &numbering, &style_numbering, &mut pics, &mut out, ctx)?;
        // Resumen de imágenes omitidas (`imagesSkipped:<n>`), igual que en image.rs y sheet.rs.
        ctx.close_images();
        Ok(out.finish())
    }
}

fn walk_blocks(
    container: &Element,
    headings: &Headings,
    numbering: &Numbering,
    style_numbering: &StyleNumbering,
    pics: &mut Pictures<'_>,
    out: &mut Builder,
    ctx: &mut Ctx<'_>,
) -> Result<(), ConvertError> {
    for child in container.child_elements() {
        ctx.check()?;
        match child.name.as_str() {
            "p" => paragraph(child, headings, numbering, style_numbering, pics, out, ctx)?,
            "tbl" => {
                let rows = table_rows(child);
                if !rows.is_empty() {
                    out.block(Block::Table { rows });
                }
            }
            // Controles de contenido (sdt): su contenido es bloque normal.
            "sdt" => {
                if let Some(content) = child.child("sdtContent") {
                    walk_blocks(content, headings, numbering, style_numbering, pics, out, ctx)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Imagen de un párrafo: texto alternativo y id de relación (`r:embed`, o `r:id` en VML).
struct Picture {
    alt: String,
    rid: Option<String>,
}

/// Texto acumulado de un párrafo, con sus imágenes y saltos de página.
#[derive(Default)]
struct Acc {
    text: String,
    images: Vec<Picture>,
    page_break: bool,
}

fn paragraph(
    p: &Element,
    headings: &Headings,
    numbering: &Numbering,
    style_numbering: &StyleNumbering,
    pics: &mut Pictures<'_>,
    out: &mut Builder,
    ctx: &mut Ctx<'_>,
) -> Result<(), ConvertError> {
    let mut acc = Acc::default();
    collect_text(p, &mut acc);
    let ppr = p.child("pPr");
    let style = ppr.and_then(|x| x.child("pStyle")).and_then(|x| x.attr("val"));
    let level = style
        .and_then(|s| headings.get(s).copied())
        .or_else(|| outline_level(ppr));
    // Numeración directa del párrafo; `numId` 0 la quita. Sin ella, la del estilo (y sus base).
    let direct = ppr
        .and_then(|x| x.child("numPr"))
        .and_then(|x| x.child("numId"))
        .and_then(|x| x.attr("val"));
    let num_id = match direct {
        Some("0") => None,
        Some(id) => Some(id),
        None => style.and_then(|s| style_numbering.get(s)).map(String::as_str),
    };
    let list = num_id.map(|id| numbering.get(id).copied().unwrap_or(false));

    let text = acc.text.trim().to_owned();
    if !text.is_empty() {
        match (level, list) {
            (Some(level), _) => out.block(Block::Heading { level, text }),
            (None, Some(ordered)) => out.list_item(ordered, text),
            (None, None) => out.block(Block::Para { text }),
        }
    }
    for pic in acc.images {
        let block = pics.block(ctx, pic.alt, pic.rid.as_deref())?;
        out.block(block);
    }
    if acc.page_break {
        out.block(Block::PageBreak);
    }
    Ok(())
}

/// Recorre el párrafo en orden de documento. Omite `pPr` (propiedades) y textos borrados.
fn collect_text(el: &Element, acc: &mut Acc) {
    for node in &el.children {
        let crate::xmldom::Node::Element(child) = node else {
            continue;
        };
        match child.name.as_str() {
            "pPr" | "delText" | "instrText" => {}
            "t" => acc.text.push_str(&child.own_text()),
            "tab" => acc.text.push('\t'),
            "br" => {
                if child.attr("type") == Some("page") {
                    acc.page_break = true;
                } else {
                    acc.text.push('\n');
                }
            }
            "drawing" | "pict" => {
                let alt = child
                    .find_descendant("docPr")
                    .and_then(|d| d.attr("descr").or_else(|| d.attr("name")))
                    .unwrap_or("")
                    .to_owned();
                let rid = child
                    .find_descendant("blip")
                    .or_else(|| child.find_descendant("imagedata"))
                    .and_then(|b| b.attr("embed").or_else(|| b.attr("id")))
                    .map(str::to_owned);
                acc.images.push(Picture { alt, rid });
                collect_text(child, acc);
            }
            _ => collect_text(child, acc),
        }
    }
}

/// Nivel de esquema (`w:outlineLvl`) si es un encabezado (0..=8 → 1..=6).
fn outline_level(ppr: Option<&Element>) -> Option<u8> {
    let val: u8 = ppr?.child("outlineLvl")?.attr("val")?.parse().ok()?;
    (val < 9).then(|| (val + 1).min(6))
}

/// Filas de una tabla. Cada celda une sus párrafos con saltos de línea.
fn table_rows(tbl: &Element) -> Vec<Vec<String>> {
    tbl.elements("tr")
        .map(|tr| {
            tr.elements("tc")
                .map(|tc| {
                    let mut paragraphs = Vec::new();
                    collect_paragraphs(tc, &mut paragraphs);
                    paragraphs.join("\n")
                })
                .collect()
        })
        .collect()
}

/// Textos de los párrafos de una celda, incluidas las tablas anidadas (aplanadas).
fn collect_paragraphs(el: &Element, out: &mut Vec<String>) {
    for child in el.child_elements() {
        if child.name == "p" {
            let mut acc = Acc::default();
            collect_text(child, &mut acc);
            let text = acc.text.trim();
            if !text.is_empty() {
                out.push(text.to_owned());
            }
        } else {
            collect_paragraphs(child, out);
        }
    }
}

/// Mapa estilo → nivel de encabezado a partir de `w:name` ("heading 2", "Título 1", "Title")
/// o del identificador de estilo ("Heading2", "Ttulo1").
/// Numeración de cada estilo de párrafo: la propia o la del estilo `basedOn` más cercano que la tenga.
fn style_numbering(root: &Element) -> StyleNumbering {
    let mut own: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut based: BTreeMap<String, String> = BTreeMap::new();
    for style in root.elements("style") {
        if style.attr("type").is_some_and(|t| t != "paragraph") {
            continue;
        }
        let Some(id) = style.attr("styleId") else {
            continue;
        };
        let num = style
            .child("pPr")
            .and_then(|p| p.child("numPr"))
            .and_then(|n| n.child("numId"))
            .and_then(|n| n.attr("val"))
            .filter(|v| *v != "0")
            .map(str::to_owned);
        own.insert(id.to_owned(), num);
        if let Some(base) = style.child("basedOn").and_then(|b| b.attr("val")) {
            based.insert(id.to_owned(), base.to_owned());
        }
    }
    let mut out = StyleNumbering::new();
    for id in own.keys() {
        // Límite de saltos: una cadena `basedOn` circular no debe colgar la lectura.
        let mut current = Some(id.clone());
        for _ in 0..32 {
            let Some(c) = current.take() else { break };
            if let Some(Some(num)) = own.get(&c) {
                out.insert(id.clone(), num.clone());
                break;
            }
            current = based.get(&c).cloned();
        }
    }
    out
}

fn heading_styles(root: &Element) -> Headings {
    let mut map = Headings::new();
    for style in root.elements("style") {
        let Some(id) = style.attr("styleId") else {
            continue;
        };
        let name = style
            .child("name")
            .and_then(|n| n.attr("val"))
            .unwrap_or("")
            .to_lowercase();
        let from_name = heading_level_from(&name);
        let from_id = heading_level_from(&id.to_lowercase());
        if let Some(level) = from_name.or(from_id) {
            map.insert(id.to_owned(), level);
        }
    }
    map
}

/// Nivel de un nombre de estilo como "heading 3", "título 2", "titulo2" o "title".
fn heading_level_from(name: &str) -> Option<u8> {
    let name = name.trim();
    if name == "title" {
        return Some(1);
    }
    for prefix in ["heading", "heading ", "título", "titulo", "ttulo"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            let rest = rest.trim();
            if let Ok(n) = rest.parse::<u8>()
                && (1..=9).contains(&n)
            {
                return Some(n.min(6));
            }
        }
    }
    None
}

/// Mapa numId → numerada, a partir de `w:num` → `w:abstractNum` → nivel 0 → `w:numFmt`.
fn numbering_kinds(root: &Element) -> Numbering {
    let mut ordered_by_abstract: BTreeMap<String, bool> = BTreeMap::new();
    for abs in root.elements("abstractNum") {
        let Some(id) = abs.attr("abstractNumId") else {
            continue;
        };
        let level0 = abs.elements("lvl").find(|l| l.attr("ilvl").is_none_or(|v| v == "0"));
        let fmt = level0
            .and_then(|l| l.child("numFmt"))
            .and_then(|f| f.attr("val"))
            .unwrap_or("bullet");
        ordered_by_abstract.insert(id.to_owned(), !matches!(fmt, "bullet" | "none"));
    }
    let mut map = Numbering::new();
    for num in root.elements("num") {
        let (Some(num_id), Some(abs)) = (
            num.attr("numId"),
            num.child("abstractNumId").and_then(|a| a.attr("val")),
        ) else {
            continue;
        };
        map.insert(
            num_id.to_owned(),
            ordered_by_abstract.get(abs).copied().unwrap_or(false),
        );
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_names_are_recognized() {
        assert_eq!(heading_level_from("heading 2"), Some(2));
        assert_eq!(heading_level_from("heading2"), Some(2));
        assert_eq!(heading_level_from("título 1"), Some(1));
        assert_eq!(heading_level_from("title"), Some(1));
        assert_eq!(heading_level_from("normal"), None);
    }
}
