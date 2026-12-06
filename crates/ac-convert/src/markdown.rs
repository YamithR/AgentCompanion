//! Normalizador determinista: [`Doc`] → Markdown (GFM). Mismo documento, mismos bytes.

use crate::model::{Block, Doc};

/// Convierte el documento a Markdown. Bloques separados por una línea en blanco, un único
/// salto final y ningún dato dependiente del orden de un mapa o del entorno.
pub fn render_markdown(doc: &Doc) -> String {
    let parts: Vec<String> = doc.blocks.iter().map(render_block).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    let mut out = parts.join("\n\n");
    out.push('\n');
    out
}

fn render_block(block: &Block) -> String {
    match block {
        Block::Heading { level, text } => {
            let text = escape_inline(&one_line(text));
            if text.is_empty() {
                String::new()
            } else {
                format!("{} {text}", "#".repeat(usize::from((*level).clamp(1, 6))))
            }
        }
        Block::Para { text } => clean_para(text, true),
        Block::Markdown { text } => clean_para(text, false),
        Block::List { ordered, items } => {
            let items: Vec<String> = items
                .iter()
                .map(|s| escape_line(&one_line(s)))
                .filter(|s| !s.is_empty())
                .collect();
            items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    if *ordered {
                        format!("{}. {item}", i + 1)
                    } else {
                        format!("- {item}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Block::Table { rows } => render_table(rows),
        Block::Code { lang, text } => render_code(lang, text),
        Block::Image { alt } => image_marker(alt),
        Block::ImageText { alt, text } => {
            let marker = image_marker(alt);
            let body = clean_para(text, true);
            if body.is_empty() {
                marker
            } else {
                format!("{marker}\n\n{body}")
            }
        }
        Block::PageBreak => "---".to_owned(),
    }
}

/// Marcador de imagen: `_[imagen: alt]_`, o `_[imagen]_` sin texto alternativo.
fn image_marker(alt: &str) -> String {
    let alt = one_line(alt);
    if alt.is_empty() {
        "_[imagen]_".to_owned()
    } else {
        format!("_[imagen: {alt}]_")
    }
}

/// Une espacios y saltos de línea en una sola línea.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normaliza finales de línea, quita espacios finales por línea y líneas en blanco de los extremos.
/// Con `escape`, el texto es literal y se escapa; sin él, es Markdown ya escrito (salida de htmd).
fn clean_para(text: &str, escape: bool) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = normalized
        .split('\n')
        .map(|l| {
            let l = l.trim_end();
            if escape { escape_line(l) } else { l.to_owned() }
        })
        .collect();
    let start = lines.iter().position(|l| !l.is_empty());
    let end = lines.iter().rposition(|l| !l.is_empty());
    match (start, end) {
        (Some(s), Some(e)) => lines[s..=e].join("\n"),
        _ => String::new(),
    }
}

/// Escapa texto literal para que Markdown no lo lea como formato ni como HTML: `\`, `` ` ``, `*`,
/// `_`, `[`, `]`, `<`, y `&` cuando parece una entidad (`&amp;`).
pub(crate) fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' => {
                out.push('\\');
                out.push(c);
            }
            '&' if chars.peek().is_some_and(|n| n.is_ascii_alphanumeric() || *n == '#') => out.push_str("\\&"),
            _ => out.push(c),
        }
    }
    out
}

/// Escapa una línea de texto literal que puede empezar un bloque: `#`, `>`, `-`, `+`, `=` o una
/// lista numerada (`1.` / `1)`). Escapar un carácter ASCII de puntuación no cambia cómo se ve.
pub(crate) fn escape_line(line: &str) -> String {
    let escaped = escape_inline(line);
    let trimmed = escaped.trim_start();
    let indent = &escaped[..escaped.len() - trimmed.len()];
    let body = match trimmed.chars().next() {
        Some('#' | '>' | '-' | '+' | '=') => format!("\\{trimmed}"),
        Some(c) if c.is_ascii_digit() => {
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            match trimmed.as_bytes().get(digits) {
                Some(b'.' | b')') => format!("{}\\{}", &trimmed[..digits], &trimmed[digits..]),
                _ => trimmed.to_owned(),
            }
        }
        _ => trimmed.to_owned(),
    };
    format!("{indent}{body}")
}

/// Tabla GFM. Las filas se igualan al ancho máximo; la primera es la cabecera.
pub(crate) fn render_table(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || cols == 0 {
        return String::new();
    }
    let mut lines = Vec::with_capacity(rows.len() + 1);
    for (i, row) in rows.iter().enumerate() {
        let cells: Vec<String> = (0..cols)
            .map(|c| row.get(c).map(|s| escape_cell(s)).unwrap_or_default())
            .collect();
        lines.push(format!("| {} |", cells.join(" | ")));
        if i == 0 {
            lines.push(format!("|{}|", vec![" --- "; cols].join("|")));
        }
    }
    lines.join("\n")
}

/// Escapa una celda: los saltos de línea pasan a `<br>`, las barras invertidas se duplican y las
/// barras verticales pasan a `\|`. Las invertidas van primero: en GFM `\\` es una barra literal,
/// así que el texto `a\|b` se escribe `a\\\|b` y el `|` sigue escapado.
pub(crate) fn escape_cell(text: &str) -> String {
    // Primero el escape de Markdown (que duplica las barras invertidas), luego `<br>` y `\|`.
    escape_inline(text.trim())
        .replace("\r\n", "<br>")
        .replace(['\n', '\r'], "<br>")
        .replace('|', "\\|")
}

/// Bloque de código con una valla más larga que cualquier secuencia de comillas invertidas.
fn render_code(lang: &str, text: &str) -> String {
    let body = text.trim_end_matches(['\n', '\r']);
    let longest = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{lang}\n{body}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_escapes_pipes_and_newlines() {
        let doc = Doc {
            blocks: vec![Block::Table {
                rows: vec![vec!["a|b".into(), "x\ny".into()], vec!["1".into()]],
            }],
        };
        let md = render_markdown(&doc);
        assert_eq!(md, "| a\\|b | x<br>y |\n| --- | --- |\n| 1 |  |\n");
    }

    #[test]
    fn table_cell_escapes_backslash_before_pipe() {
        // Texto `a\|b` -> `a\\\|b`: barra literal + barra vertical escapada.
        assert_eq!(escape_cell("a\\|b"), "a\\\\\\|b");
        assert_eq!(escape_cell("c:\\dir"), "c:\\\\dir");
    }

    #[test]
    fn plain_text_is_escaped_but_markdown_blocks_are_not() {
        let doc = Doc {
            blocks: vec![
                Block::Para {
                    text: "* Nota\n2. Tercera\n<script>x</script> [x](y) a_b".into(),
                },
                Block::Markdown {
                    text: "**negrita** [link](u)".into(),
                },
            ],
        };
        assert_eq!(
            render_markdown(&doc),
            "\\* Nota\n2\\. Tercera\n\\<script>x\\</script> \\[x\\](y) a\\_b\n\n**negrita** [link](u)\n"
        );
    }

    #[test]
    fn list_items_and_entities_are_escaped() {
        let doc = Doc {
            blocks: vec![Block::List {
                ordered: false,
                items: vec!["2. Tercera".into(), "Tom &amp; Jerry".into(), "A & B".into()],
            }],
        };
        assert_eq!(render_markdown(&doc), "- 2\\. Tercera\n- Tom \\&amp; Jerry\n- A & B\n");
    }

    #[test]
    fn code_fence_grows_past_inner_backticks() {
        let md = render_code("json", "a ```b``` c");
        assert!(md.starts_with("````json\n"));
        assert!(md.ends_with("\n````"));
    }

    #[test]
    fn image_text_renders_marker_then_escaped_text() {
        let doc = Doc {
            blocks: vec![
                Block::ImageText {
                    alt: "Logo".into(),
                    text: "Hola *mundo*".into(),
                },
                Block::ImageText {
                    alt: String::new(),
                    text: "Solo texto".into(),
                },
            ],
        };
        assert_eq!(
            render_markdown(&doc),
            "_[imagen: Logo]_\n\nHola \\*mundo\\*\n\n_[imagen]_\n\nSolo texto\n"
        );
    }

    #[test]
    fn empty_doc_is_empty_string() {
        assert_eq!(render_markdown(&Doc::default()), "");
        let doc = Doc {
            blocks: vec![Block::Para { text: "  \n ".into() }],
        };
        assert_eq!(render_markdown(&doc), "");
    }
}
