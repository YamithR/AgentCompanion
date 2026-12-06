//! HTML: conversión con htmd. Se descartan `script`, `style` y similares; las tablas se conservan.
//!
//! Seguridad: antes de llamar a htmd se mide la profundidad de anidamiento con un escáner de
//! etiquetas acotado (`MAX_HTML_DEPTH`), y la conversión corre en un hilo con pila grande. Así un
//! HTML hostil con miles de niveles produce `Limit("htmlDepth")` y no aborta el proceso.

use std::path::Path;

use htmd::element_handler::{Element, HandlerResult, Handlers};
use htmd::node::Node;

use super::{FormatReader, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding;
use crate::error::{corrupt, limit};
use crate::limits::{HTML_STACK_BYTES, MAX_HTML_DEPTH};
use crate::markdown::render_table;
use crate::model::{Block, Doc};

pub(crate) struct Html;

/// Etiquetas que nunca aportan texto visible. Lo comparten HTML y el cuerpo HTML de los correos.
pub(crate) const SKIP_TAGS: &[&str] = &["script", "style", "noscript", "template"];

impl FormatReader for Html {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        let decoded = encoding::decode(&bytes);
        if decoded.lossy {
            ctx.warn("encodingLossy");
        }
        ctx.check()?;
        let markdown = html_to_markdown(decoded.text.as_str())?;
        ctx.report.images_found = ctx
            .report
            .images_found
            .saturating_add(u32::try_from(markdown.matches("![").count()).unwrap_or(u32::MAX));
        let mut doc = Doc::default();
        if !markdown.trim().is_empty() {
            doc.push(Block::Markdown { text: markdown });
        }
        Ok(doc)
    }
}

/// HTML a Markdown con la configuración común. Falla con `Limit("htmlDepth")` si el anidamiento
/// supera `MAX_HTML_DEPTH`, y con `Corrupt` si htmd falla o entra en pánico.
pub(crate) fn html_to_markdown(html: &str) -> Result<String, ConvertError> {
    check_depth(html)?;
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .stack_size(HTML_STACK_BYTES)
            .spawn_scoped(scope, || {
                let converter = htmd::HtmlToMarkdown::builder()
                    .skip_tags(SKIP_TAGS.to_vec())
                    .add_handler(vec!["table"], table_handler)
                    .build();
                converter.convert(html)
            })
            .map_err(|e| corrupt(format_args!("html: no se pudo crear el hilo: {e}")))?;
        match worker.join() {
            Ok(Ok(markdown)) => Ok(markdown),
            Ok(Err(e)) => Err(corrupt(format_args!("html: {e}"))),
            Err(_) => Err(corrupt("html: error interno al convertir")),
        }
    })
}

/// Tablas HTML. htmd sin manejador las aplana en párrafos (pierde filas y columnas). Aquí cada
/// `<tr>` es una fila GFM y la primera fila hace de cabecera, tenga o no `<th>`. El texto de cada
/// celda sale del DOM (sin el escape de Markdown de htmd) y pasa por el mismo escape que las tablas
/// de DOCX, XLSX y CSV.
fn table_handler(_handlers: &dyn Handlers, element: &Element) -> Option<HandlerResult> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    collect_rows(element.node, &mut rows);
    let content = if rows.is_empty() {
        String::new()
    } else {
        format!("\n\n{}\n\n", render_table(&rows))
    };
    Some(HandlerResult {
        content,
        markdown_translated: true,
    })
}

fn collect_rows(node: &Node<'_>, rows: &mut Vec<Vec<String>>) {
    for child in node.children().iter() {
        match child.tag_name() {
            Some("tr") => {
                let cells: Vec<String> = child
                    .children()
                    .iter()
                    .filter(|c| matches!(c.tag_name(), Some("td" | "th")))
                    .map(|c| cell_text(&c))
                    .collect();
                rows.push(cells);
            }
            Some("thead" | "tbody" | "tfoot") => collect_rows(&child, rows),
            _ => {}
        }
    }
}

/// Texto plano de una celda: los espacios de origen se colapsan y solo `<br>` crea saltos.
fn cell_text(node: &Node<'_>) -> String {
    let mut raw = String::new();
    push_text(node, &mut raw);
    raw.split('\n')
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn push_text(node: &Node<'_>, out: &mut String) {
    if let Some(text) = node.text() {
        out.extend(text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }));
        return;
    }
    match node.tag_name() {
        Some("br") => out.push('\n'),
        Some("script" | "style" | "template" | "noscript") => {}
        _ => {
            for child in node.children().iter() {
                push_text(&child, out);
            }
        }
    }
}

/// Etiquetas sin cierre (no anidan).
const VOID_TAGS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "image", "img", "input", "keygen",
    "link", "meta", "param", "source", "track", "wbr",
];
/// Contenido de texto literal: lo que contienen no son etiquetas.
const RAW_TEXT_TAGS: &[&str] = &[
    "iframe", "noembed", "noframes", "script", "style", "textarea", "title", "xmp",
];
/// Elementos que el analizador cierra solos cuando se abre otro igual.
const AUTO_CLOSE_TAGS: &[&str] = &["p", "li", "dt", "dd", "option", "tr", "td", "th"];

/// Comprueba que el anidamiento no supera `MAX_HTML_DEPTH`. Es un escáner de etiquetas, no un
/// analizador completo: solo cuenta niveles y se detiene en cuanto supera el tope, así que su
/// memoria es O(MAX_HTML_DEPTH) y su tiempo lineal en el tamaño del texto.
pub(crate) fn check_depth(html: &str) -> Result<(), ConvertError> {
    let mut stack: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(rel) = html[pos..].find('<') {
        let start = pos + rel;
        let rest = &html[start..];
        if rest.starts_with("<!--") {
            pos = rest.find("-->").map_or(html.len(), |e| start + e + 3);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            pos = rest.find('>').map_or(html.len(), |e| start + e + 1);
            continue;
        }
        let closing = rest.starts_with("</");
        let name_start = start + 1 + usize::from(closing);
        let name_len = html[name_start..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b':')
            .count();
        if name_len == 0 {
            pos = start + 1;
            continue;
        }
        let name = html[name_start..name_start + name_len].to_ascii_lowercase();
        let after_name = name_start + name_len;
        let tag_end = find_tag_end(&html[after_name..]).map_or(html.len(), |e| after_name + e + 1);
        let self_closing = html[after_name..tag_end]
            .trim_end_matches('>')
            .trim_end()
            .ends_with('/');
        pos = tag_end;

        if closing {
            if let Some(idx) = stack.iter().rposition(|n| *n == name) {
                stack.truncate(idx);
            }
            continue;
        }
        if RAW_TEXT_TAGS.contains(&name.as_str()) && !self_closing {
            pos = find_closing_tag(html, pos, &name);
            continue;
        }
        if self_closing || VOID_TAGS.contains(&name.as_str()) {
            continue;
        }
        if AUTO_CLOSE_TAGS.contains(&name.as_str()) && stack.last() == Some(&name) {
            stack.pop();
        }
        stack.push(name);
        if stack.len() > MAX_HTML_DEPTH {
            return Err(limit("htmlDepth"));
        }
    }
    Ok(())
}

/// Índice (relativo a `s`) del `>` que cierra la etiqueta, ignorando los que van entre comillas.
fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// Posición justo después de `</name>` (sin distinguir mayúsculas), o el final del texto.
fn find_closing_tag(html: &str, from: usize, name: &str) -> usize {
    let mut search = from;
    while let Some(rel) = html[search..].find("</") {
        let at = search + rel;
        let candidate = html.get(at + 2..at + 2 + name.len());
        if candidate.is_some_and(|c| c.eq_ignore_ascii_case(name)) {
            return html[at..].find('>').map_or(html.len(), |e| at + e + 1);
        }
        search = at + 2;
    }
    html.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nesting_below_the_cap_is_accepted() {
        let html = "<div>".repeat(MAX_HTML_DEPTH - 1) + &"</div>".repeat(MAX_HTML_DEPTH - 1);
        assert!(check_depth(&html).is_ok());
    }

    #[test]
    fn nesting_above_the_cap_is_refused() {
        let html = "<div>".repeat(MAX_HTML_DEPTH + 1);
        assert_eq!(check_depth(&html), Err(limit("htmlDepth")));
    }

    #[test]
    fn void_and_auto_closed_tags_do_not_count() {
        let mut html = String::new();
        for _ in 0..1000 {
            html.push_str("<p>uno<br><img src=x>");
        }
        assert!(check_depth(&html).is_ok());
    }

    #[test]
    fn tags_inside_script_do_not_count() {
        let html = format!("<script>{}</script>", "<div>".repeat(5000));
        assert!(check_depth(&html).is_ok());
    }

    #[test]
    fn deep_html_is_a_limit_error_not_a_crash() {
        let d = tempfile::tempdir().expect("tempdir");
        let path = d.path().join("profundo.html");
        std::fs::write(&path, "<div>".repeat(20_000)).expect("write");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let err = crate::convert_file(&path, &crate::ConvertOptions::default(), &cancel).unwrap_err();
        assert_eq!(err, limit("htmlDepth"));
    }
}
