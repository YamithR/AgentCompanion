//! Manifiesto del banco: lista de páginas con su transcripción de referencia.
//!
//! Formato (JSON, `items` puede ir envuelto o ser la lista directa):
//! ```json
//! { "items": [
//!   { "id": "bl_01", "image": "scans/bl_01.png", "reference": "gt/bl_01.txt", "language": "en" },
//!   { "pdf": "scans/invoice.pdf", "page": 2, "reference": "gt/invoice_p2.txt", "language": "es" }
//! ] }
//! ```
//! Cada item lleva exactamente una fuente: `image` (PNG/JPG/TIFF/BMP) o `pdf` + `page` (1-based).
//! Las rutas relativas se resuelven desde la carpeta del manifiesto.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ManifestFile {
    Wrapped { items: Vec<RawItem> },
    List(Vec<RawItem>),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawItem {
    id: Option<String>,
    image: Option<PathBuf>,
    pdf: Option<PathBuf>,
    page: Option<u32>,
    reference: PathBuf,
    #[serde(default = "default_language")]
    language: String,
}

/// Sin `language` se usa `und`: con `--engine paddle` el idioma no se usa; con `--engine winocr` significa
/// los idiomas del perfil de usuario, igual que en la app.
fn default_language() -> String {
    "und".to_string()
}

/// Fuente de la página, ya con rutas absolutas.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Image(PathBuf),
    /// `page0` es 0-based (convención del worker).
    Pdf {
        path: PathBuf,
        page0: u32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub source: Source,
    pub reference: PathBuf,
    pub language: String,
}

/// Carga y valida el manifiesto. Un error de estructura aborta; un fichero que falte se
/// reporta después, por ítem, para no perder el resto del lote.
pub fn load(path: &Path) -> Result<Vec<Item>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("no se pudo leer el manifiesto {}", path.display()))?;
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    parse(&text, base)
}

pub fn parse(text: &str, base: &Path) -> Result<Vec<Item>> {
    let file: ManifestFile = serde_json::from_str(text).context("manifiesto JSON inválido")?;
    let raw = match file {
        ManifestFile::Wrapped { items } => items,
        ManifestFile::List(items) => items,
    };
    if raw.is_empty() {
        bail!("el manifiesto no tiene ítems");
    }
    let mut out = Vec::with_capacity(raw.len());
    for (i, r) in raw.into_iter().enumerate() {
        out.push(resolve(r, base, i)?);
    }
    // Los ids identifican el ítem en el informe: dos ítems con el mismo id harían ambigua la tabla.
    let mut seen = std::collections::HashSet::new();
    for item in &out {
        if !seen.insert(item.id.as_str()) {
            bail!(
                "id duplicado en el manifiesto: '{}' (cada ítem necesita un id único)",
                item.id
            );
        }
    }
    Ok(out)
}

fn resolve(r: RawItem, base: &Path, index: usize) -> Result<Item> {
    let n = index + 1;
    let source = match (r.image, r.pdf, r.page) {
        (Some(img), None, None) => Source::Image(base.join(img)),
        (None, Some(pdf), Some(page)) => {
            if page == 0 {
                bail!("ítem {n}: 'page' es 1-based (la primera página es 1)");
            }
            Source::Pdf {
                path: base.join(pdf),
                page0: page - 1,
            }
        }
        (None, Some(_), None) => bail!("ítem {n}: un 'pdf' necesita 'page'"),
        (Some(_), Some(_), _) => bail!("ítem {n}: usa 'image' o 'pdf', no ambos"),
        (Some(_), None, Some(_)) => bail!("ítem {n}: 'page' solo aplica a 'pdf'"),
        (None, None, _) => bail!("ítem {n}: falta 'image' o 'pdf'"),
    };
    let id = match r.id {
        Some(id) if !id.trim().is_empty() => id,
        _ => default_id(&source),
    };
    Ok(Item {
        id,
        source,
        reference: base.join(r.reference),
        language: r.language,
    })
}

fn default_id(source: &Source) -> String {
    match source {
        Source::Image(p) => stem(p),
        Source::Pdf { path, page0 } => format!("{}_p{}", stem(path), page0 + 1),
    }
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> PathBuf {
        PathBuf::from("C:/bench")
    }

    #[test]
    fn parses_wrapped_and_list_forms() {
        let wrapped = r#"{"items":[{"image":"a.png","reference":"a.txt","language":"es"}]}"#;
        let list = r#"[{"image":"a.png","reference":"a.txt","language":"es"}]"#;
        let a = parse(wrapped, &base()).unwrap();
        let b = parse(list, &base()).unwrap();
        assert_eq!(a, b);
        assert_eq!(a[0].id, "a");
        assert_eq!(a[0].source, Source::Image(base().join("a.png")));
        assert_eq!(a[0].reference, base().join("a.txt"));
    }

    #[test]
    fn pdf_page_is_one_based_in_manifest_and_zero_based_after_load() {
        let json = r#"[{"pdf":"inv.pdf","page":3,"reference":"inv3.txt","language":"en"}]"#;
        let items = parse(json, &base()).unwrap();
        assert_eq!(
            items[0].source,
            Source::Pdf {
                path: base().join("inv.pdf"),
                page0: 2
            }
        );
        assert_eq!(items[0].id, "inv_p3");
    }

    #[test]
    fn rejects_invalid_items() {
        let cases = [
            r#"[{"image":"a.png","pdf":"a.pdf","page":1,"reference":"a.txt"}]"#,
            r#"[{"pdf":"a.pdf","reference":"a.txt"}]"#,
            r#"[{"pdf":"a.pdf","page":0,"reference":"a.txt"}]"#,
            r#"[{"image":"a.png","page":1,"reference":"a.txt"}]"#,
            r#"[{"reference":"a.txt"}]"#,
            r#"[{"image":"a.png","reference":"a.txt","idioma":"es"}]"#,
            r#"[]"#,
        ];
        for c in cases {
            assert!(parse(c, &base()).is_err(), "debía fallar: {c}");
        }
    }

    #[test]
    fn language_defaults_to_und() {
        let items = parse(r#"[{"image":"a.png","reference":"a.txt"}]"#, &base()).unwrap();
        assert_eq!(items[0].language, "und");
    }

    #[test]
    fn rejects_duplicate_ids() {
        let text = r#"[
            {"id":"bl_01","image":"a.png","reference":"a.txt"},
            {"id":"bl_01","image":"b.png","reference":"b.txt"}
        ]"#;
        let err = parse(text, &base()).unwrap_err().to_string();
        assert!(err.contains("bl_01"), "{err}");
        // Ids distintos aunque sanee igual: son válidos (el nombre de hyp/ lleva el índice).
        let ok = parse(
            r#"[{"id":"a/b","image":"a.png","reference":"a.txt"},{"id":"a_b","image":"b.png","reference":"b.txt"}]"#,
            &base(),
        );
        assert!(ok.is_ok());
    }
}
