//! EPUB: `META-INF/container.xml` → paquete OPF → `spine` en orden. Cada documento XHTML se convierte
//! a Markdown con la misma ruta que `.html` (`html_to_markdown`). Seguridad: sin DTD (se rechazan las
//! declaraciones de entidades), sin red, rutas que salen del ZIP rechazadas con aviso, y los límites
//! del ZIP y de XML de siempre. Un EPUB cuyos documentos están cifrados (`encryption.xml`) → `Encrypted`.
//! Las fuentes y las imágenes no se extraen; solo se cuentan las imágenes que aparecen en el texto.

use std::collections::BTreeMap;
use std::path::Path;

use super::FormatReader;
use super::html::html_to_markdown;
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding;
use crate::error::{corrupt, limit};
use crate::model::{Block, Doc};
use crate::xmldom::{self, Element};
use crate::zipio;

pub(crate) struct Epub;

/// Manifiesto del OPF: id → (href relativo al OPF, tipo MIME en minúsculas).
type Manifest = BTreeMap<String, (String, String)>;

impl FormatReader for Epub {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let mut zip = zipio::open(path, ctx)?;
        let container_bytes = zipio::read_entry(&mut zip, "META-INF/container.xml", ctx)?
            .ok_or_else(|| corrupt("epub: falta META-INF/container.xml"))?;
        let container = xmldom::parse(&container_bytes)?;
        let opf_href = container
            .find_descendant("rootfile")
            .and_then(|r| r.attr("full-path"))
            .ok_or_else(|| corrupt("epub: container.xml sin rootfile"))?;
        let opf_path = resolve("", opf_href).ok_or_else(|| corrupt("epub: ruta del paquete no válida"))?;
        let opf_bytes = zipio::read_entry(&mut zip, &opf_path, ctx)?
            .ok_or_else(|| corrupt(format_args!("epub: falta {opf_path}")))?;
        let opf = xmldom::parse(&opf_bytes)?;
        let base = opf_path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();

        let manifest = manifest(&opf);
        let mut documents: Vec<String> = Vec::new();
        for id in spine_ids(&opf) {
            let Some((href, media)) = manifest.get(&id) else {
                ctx.warn("epubMissingItem");
                continue;
            };
            if !matches!(media.as_str(), "application/xhtml+xml" | "text/html") {
                continue;
            }
            match resolve(&base, href) {
                Some(part) => documents.push(part),
                None => ctx.warn("epubUnsafePath"),
            }
        }

        if let Some(enc) = zipio::read_entry(&mut zip, "META-INF/encryption.xml", ctx)? {
            let enc = xmldom::parse(&enc)?;
            let mut uris = Vec::new();
            cipher_uris(&enc, &mut uris);
            // Las URI de encryption.xml son relativas a la raíz del contenedor.
            let encrypted = uris
                .iter()
                .filter_map(|u| resolve("", u))
                .any(|part| documents.contains(&part));
            if encrypted {
                return Err(ConvertError::Encrypted);
            }
        }

        let mut out = Doc::default();
        for part in documents {
            ctx.check()?;
            let Some(bytes) = zipio::read_entry(&mut zip, &part, ctx)? else {
                ctx.warn("epubMissingItem");
                continue;
            };
            if bytes.windows(b"<!ENTITY".len()).any(|w| w == b"<!ENTITY") {
                return Err(limit("xmlEntities"));
            }
            let decoded = encoding::decode(&bytes);
            if decoded.lossy && !ctx.report.warnings.iter().any(|w| w == "encodingLossy") {
                ctx.warn("encodingLossy");
            }
            let markdown = match html_to_markdown(decoded.text.as_str()) {
                Ok(markdown) => markdown,
                Err(ConvertError::Limit(name)) => return Err(ConvertError::Limit(name)),
                Err(_) => {
                    ctx.warn("epubChapterFailed");
                    continue;
                }
            };
            let images = markdown.matches("![").count();
            ctx.report.images_found = ctx
                .report
                .images_found
                .saturating_add(u32::try_from(images).unwrap_or(u32::MAX));
            if !markdown.trim().is_empty() {
                out.push(Block::Markdown { text: markdown });
            }
        }
        Ok(out)
    }
}

/// Manifiesto del OPF (`opf:manifest/opf:item`).
fn manifest(opf: &Element) -> Manifest {
    let mut map = Manifest::new();
    if let Some(list) = opf.child("manifest") {
        for item in list.elements("item") {
            if let (Some(id), Some(href)) = (item.attr("id"), item.attr("href")) {
                let media = item.attr("media-type").unwrap_or("").to_ascii_lowercase();
                map.insert(id.to_owned(), (href.to_owned(), media));
            }
        }
    }
    map
}

/// Identificadores de `spine/itemref` en el orden de lectura.
fn spine_ids(opf: &Element) -> Vec<String> {
    opf.child("spine")
        .map(|spine| {
            spine
                .elements("itemref")
                .filter_map(|r| r.attr("idref").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Valores `URI` de todos los `CipherReference` del árbol.
fn cipher_uris(el: &Element, out: &mut Vec<String>) {
    for child in el.child_elements() {
        if child.name == "CipherReference"
            && let Some(uri) = child.attr("URI")
        {
            out.push(uri.to_owned());
        }
        cipher_uris(child, out);
    }
}

/// Ruta dentro del ZIP a partir del directorio `base` (sin barra final, vacío = raíz) y una
/// referencia relativa del paquete. `None` si la referencia es absoluta, tiene esquema o
/// sale de la raíz con `..`. Quita fragmentos y consultas y decodifica `%XX`.
fn resolve(base: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next().unwrap_or_default();
    let decoded = percent_decode(href);
    if decoded.starts_with('/') || decoded.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Decodifica secuencias `%XX`. Las secuencias no válidas se dejan tal cual.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::{ConvertOptions, convert_file};

    fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("start_file");
            writer.write_all(data.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish").into_inner()
    }

    fn write(dir: &tempfile::TempDir, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join("libro.epub");
        std::fs::write(&path, bytes).expect("write epub");
        path
    }

    fn convert(path: &Path) -> Result<crate::ConvertedFile, ConvertError> {
        convert_file(path, &ConvertOptions::default(), &AtomicBool::new(false))
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

    fn opf(extra_manifest: &str, spine: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest><item id="c1" href="cap1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="sub/cap2.xhtml" media-type="application/xhtml+xml"/>{extra_manifest}</manifest><spine>{spine}</spine></package>"#
        )
    }

    fn chapter(title: &str, body: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>{title}</title><style>p {{ color: red }}</style></head><body><h1>{title}</h1><p>{body}</p></body></html>"#
        )
    }

    #[test]
    fn resolve_handles_relative_encoded_and_unsafe_paths() {
        assert_eq!(
            resolve("OEBPS", "sub/a%20b.xhtml").as_deref(),
            Some("OEBPS/sub/a b.xhtml")
        );
        assert_eq!(resolve("OEBPS", "../x.xhtml").as_deref(), Some("x.xhtml"));
        assert_eq!(
            resolve("OEBPS", "./cap.xhtml#ancla").as_deref(),
            Some("OEBPS/cap.xhtml")
        );
        assert_eq!(resolve("OEBPS", "../../x.xhtml"), None);
        assert_eq!(resolve("", "/abs.xhtml"), None);
        assert_eq!(resolve("", "https://ejemplo.org/a.xhtml"), None);
        assert_eq!(resolve("OEBPS", "..\\x.xhtml"), None);
    }

    #[test]
    fn chapters_follow_spine_order_not_manifest_order() {
        let d = tempfile::tempdir().expect("tempdir");
        let bytes = zip_of(&[
            ("META-INF/container.xml", CONTAINER),
            (
                "OEBPS/content.opf",
                &opf("", r#"<itemref idref="c2"/><itemref idref="c1"/>"#),
            ),
            ("OEBPS/cap1.xhtml", &chapter("Uno", "Texto uno")),
            ("OEBPS/sub/cap2.xhtml", &chapter("Dos", "Texto dos")),
        ]);
        let out = convert(&write(&d, &bytes)).expect("epub");
        let dos = out.markdown.find("# Dos").expect("capítulo Dos");
        let uno = out.markdown.find("# Uno").expect("capítulo Uno");
        assert!(dos < uno, "{}", out.markdown);
        assert!(out.markdown.contains("Texto uno"));
        assert!(!out.markdown.contains("color: red"), "style debe descartarse");
    }

    #[test]
    fn manifest_paths_escaping_the_package_are_skipped_with_warning() {
        let d = tempfile::tempdir().expect("tempdir");
        let extra = r#"<item id="malo" href="../../secreto.xhtml" media-type="application/xhtml+xml"/>"#;
        let bytes = zip_of(&[
            ("META-INF/container.xml", CONTAINER),
            (
                "OEBPS/content.opf",
                &opf(extra, r#"<itemref idref="malo"/><itemref idref="c1"/>"#),
            ),
            ("OEBPS/cap1.xhtml", &chapter("Uno", "Solo este")),
            ("secreto.xhtml", &chapter("Secreto", "No debe aparecer")),
        ]);
        let out = convert(&write(&d, &bytes)).expect("epub");
        assert!(out.report.warnings.iter().any(|w| w == "epubUnsafePath"));
        assert!(!out.markdown.contains("No debe aparecer"));
        assert!(out.markdown.contains("Solo este"));
    }

    #[test]
    fn encrypted_chapters_are_reported_as_encrypted() {
        let d = tempfile::tempdir().expect("tempdir");
        let enc = r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:CipherData><enc:CipherReference URI="OEBPS/cap1.xhtml"/></enc:CipherData></enc:EncryptedData></encryption>"#;
        let bytes = zip_of(&[
            ("META-INF/container.xml", CONTAINER),
            ("META-INF/encryption.xml", enc),
            ("OEBPS/content.opf", &opf("", r#"<itemref idref="c1"/>"#)),
            ("OEBPS/cap1.xhtml", &chapter("Uno", "Cifrado")),
        ]);
        assert_eq!(convert(&write(&d, &bytes)).unwrap_err(), ConvertError::Encrypted);
    }

    #[test]
    fn entity_declarations_in_a_chapter_are_refused() {
        let d = tempfile::tempdir().expect("tempdir");
        let bomba = "<!DOCTYPE html [<!ENTITY a \"aaaa\">]><html><body><p>&a;</p></body></html>";
        let bytes = zip_of(&[
            ("META-INF/container.xml", CONTAINER),
            ("OEBPS/content.opf", &opf("", r#"<itemref idref="c1"/>"#)),
            ("OEBPS/cap1.xhtml", bomba),
        ]);
        assert_eq!(convert(&write(&d, &bytes)).unwrap_err(), limit("xmlEntities"));
    }

    #[test]
    fn missing_container_is_corrupt() {
        let d = tempfile::tempdir().expect("tempdir");
        let bytes = zip_of(&[("OEBPS/content.opf", &opf("", ""))]);
        assert!(matches!(convert(&write(&d, &bytes)), Err(ConvertError::Corrupt(_))));
    }
}
