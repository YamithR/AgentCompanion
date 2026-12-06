//! Pruebas de OCR del convertidor con motores falsos (sin worker, sin ORT ni pdfium).

mod common;

use ac_convert::{ConvertError, ConvertOptions, OcrSource, PageGeometry, PdfTextSource, convert_file};
use common::*;
use std::sync::atomic::AtomicBool;

/// Motor OCR de imágenes falso: `texts[frame]` por fotograma, o error en todas las llamadas.
#[derive(Default)]
struct FakeOcr {
    frames: u32,
    texts: Vec<Option<String>>,
    fail: bool,
}

impl OcrSource for FakeOcr {
    fn image_frames(&self, _image: &[u8]) -> Result<u32, ConvertError> {
        if self.fail {
            return Err(ConvertError::Corrupt("ocr roto".into()));
        }
        Ok(self.frames)
    }
    fn image_text(&self, _image: &[u8], frame: u32, _embedded: bool) -> Result<Option<String>, ConvertError> {
        if self.fail {
            return Err(ConvertError::Corrupt("ocr roto".into()));
        }
        Ok(self.texts.get(frame as usize).cloned().flatten())
    }
}

/// PDF falso con geometría y OCR por página.
struct FakePdfOcr {
    pages: Vec<String>,
    geometry: Vec<PageGeometry>,
    ocr: Vec<Result<String, ConvertError>>,
}

impl PdfTextSource for FakePdfOcr {
    fn page_count(&self) -> Result<u32, ConvertError> {
        Ok(self.pages.len() as u32)
    }
    fn page_text(&self, index: u32) -> Result<String, ConvertError> {
        Ok(self.pages[index as usize].clone())
    }
    fn page_geometry(&self, index: u32) -> Result<PageGeometry, ConvertError> {
        Ok(self.geometry.get(index as usize).copied().unwrap_or_default())
    }
    fn page_ocr_text(&self, index: u32) -> Result<String, ConvertError> {
        self.ocr[index as usize].clone()
    }
}

/// Geometría de una página A4 con `image` pt² de imagen (la página mide 100 000 pt²).
fn geometry(image: f32) -> PageGeometry {
    PageGeometry {
        area_pt2: 100_000.0,
        image_area_pt2: image,
    }
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

fn run(path: &std::path::Path, opts: &ConvertOptions<'_>) -> Result<ac_convert::ConvertedFile, ConvertError> {
    convert_file(path, opts, &AtomicBool::new(false))
}

fn pdf_path(dir: &std::path::Path) -> std::path::PathBuf {
    write_file(dir, "doc.pdf", b"%PDF-1.4\n%fake\n")
}

#[test]
fn pdf_page_without_native_text_uses_ocr() {
    let d = dir();
    let path = pdf_path(d.path());
    let pdf = FakePdfOcr {
        pages: vec!["".into(), "Hola".into()],
        geometry: vec![],
        ocr: vec![
            Ok("Texto OCR\n\n  con   espacios ".into()),
            Err(ConvertError::OcrUnavailable),
        ],
    };
    let ocr = FakeOcr::default();
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, "Texto OCR\ncon espacios\n\n---\n\nHola\n");
    assert_eq!(out.report.ocr_pages, vec![1]);
    assert!(out.report.pages_without_text.is_empty());
    assert!(out.report.warnings.is_empty(), "{:?}", out.report.warnings);
}

#[test]
fn pdf_without_ocr_source_keeps_pages_without_text() {
    let d = dir();
    let path = pdf_path(d.path());
    let pdf = FakePdfOcr {
        pages: vec!["".into(), "Hola".into()],
        geometry: vec![geometry(0.0), geometry(0.0)],
        ocr: vec![Ok("no debe usarse".into()), Ok("no debe usarse".into())],
    };
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, "Hola\n");
    assert_eq!(out.report.pages_without_text, vec![1]);
    assert!(out.report.ocr_pages.is_empty());
}

#[test]
fn pdf_ocr_unavailable_is_not_a_warning() {
    let d = dir();
    let path = pdf_path(d.path());
    let pdf = FakePdfOcr {
        pages: vec!["".into()],
        geometry: vec![],
        ocr: vec![Err(ConvertError::OcrUnavailable)],
    };
    let ocr = FakeOcr::default();
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, "");
    assert!(out.report.empty_output);
    assert_eq!(out.report.pages_without_text, vec![1]);
    assert!(out.report.warnings.is_empty());
}

#[test]
fn pdf_ocr_error_gives_warning_and_empty_page() {
    let d = dir();
    let path = pdf_path(d.path());
    let pdf = FakePdfOcr {
        pages: vec!["Hola".into(), "".into()],
        geometry: vec![],
        ocr: vec![Ok(String::new()), Err(ConvertError::Corrupt("fallo".into()))],
    };
    let ocr = FakeOcr::default();
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, "Hola\n");
    assert_eq!(out.report.warnings, vec!["ocrPageError:2".to_owned()]);
    assert_eq!(out.report.pages_without_text, vec![2]);
}

#[test]
fn mixed_page_takes_ocr_text_when_it_has_as_many_characters() {
    let d = dir();
    let path = pdf_path(d.path());
    let native = "a".repeat(400);
    let pdf = FakePdfOcr {
        pages: vec![native],
        geometry: vec![geometry(60_000.0)],
        ocr: vec![Ok("b".repeat(500))],
    };
    let ocr = FakeOcr::default();
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, format!("{}\n", "b".repeat(500)));
    assert_eq!(out.report.ocr_pages, vec![1]);
    assert_eq!(out.report.warnings, vec!["ocrPageFallback:1".to_owned()]);
}

#[test]
fn mixed_page_keeps_native_text_when_ocr_is_shorter() {
    let d = dir();
    let path = pdf_path(d.path());
    let native = "a".repeat(400);
    let pdf = FakePdfOcr {
        pages: vec![native.clone()],
        geometry: vec![geometry(60_000.0)],
        ocr: vec![Ok("c".repeat(50))],
    };
    let ocr = FakeOcr::default();
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, format!("{native}\n"));
    assert!(out.report.ocr_pages.is_empty());
    assert!(out.report.warnings.is_empty());
}

#[test]
fn standalone_image_without_ocr_is_unavailable() {
    let d = dir();
    let path = write_file(d.path(), "foto.PNG", b"\x89PNG fake");
    assert_eq!(convert(&path).unwrap_err(), ConvertError::OcrUnavailable);
}

#[test]
fn standalone_image_frames_are_separated_by_page_breaks() {
    let d = dir();
    let path = write_file(d.path(), "escaneo.tiff", b"II*\0fake");
    let ocr = FakeOcr {
        frames: 3,
        texts: vec![Some("Primera".into()), None, Some("  Tercera\n\n  linea ".into())],
        fail: false,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("image");
    assert_eq!(out.markdown, "Primera\n\n---\n\nTercera\nlinea\n");
    assert_eq!(out.report.ocr_images, 3);
    assert!(!out.report.empty_output);
}

#[test]
fn standalone_image_without_text_is_empty_output() {
    let d = dir();
    let path = write_file(d.path(), "blanco.jpg", b"\xff\xd8 fake");
    let ocr = FakeOcr {
        frames: 1,
        texts: vec![Some(" ".into())],
        fail: false,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("image");
    assert_eq!(out.markdown, "");
    assert!(out.report.empty_output);
}

/// DOCX con una imagen (`rId5` → `word/media/image1.png`) entre dos párrafos.
fn docx_with_picture() -> Vec<u8> {
    let document = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#,
        r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
        r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
        "<w:body>",
        "<w:p><w:r><w:t>Antes</w:t></w:r></w:p>",
        "<w:p><w:r><w:drawing><wp:docPr xmlns:wp=\"x\" id=\"1\" name=\"Logo\" descr=\"Logo\"/>",
        "<a:graphic><a:graphicData><a:blip r:embed=\"rId5\"/></a:graphicData></a:graphic>",
        "</w:drawing></w:r></w:p>",
        "</w:body></w:document>",
    );
    let rels = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#,
        "</Relationships>",
    );
    zip_bytes(&[
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/media/image1.png", b"PNGDATA"),
    ])
}

#[test]
fn docx_embedded_image_gets_ocr_text() {
    let d = dir();
    let path = write_file(d.path(), "con_imagen.docx", &docx_with_picture());
    let ocr = FakeOcr {
        frames: 1,
        texts: vec![Some("Texto de la imagen".into())],
        fail: false,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ocr_embedded: true,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Logo]_\n\nTexto de la imagen\n");
    assert_eq!(out.report.ocr_images, 1);
    assert_eq!(out.report.images_found, 1);
    assert!(out.report.warnings.is_empty());
}

#[test]
fn docx_embedded_image_without_ocr_keeps_plain_marker() {
    let d = dir();
    let path = write_file(d.path(), "sin_ocr.docx", &docx_with_picture());
    let out = convert(&path).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Logo]_\n");
    assert_eq!(out.report.ocr_images, 0);
}

#[test]
fn docx_embedded_image_skipped_by_policy_is_counted() {
    let d = dir();
    let path = write_file(d.path(), "pequena.docx", &docx_with_picture());
    let ocr = FakeOcr {
        frames: 1,
        texts: vec![None],
        fail: false,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ocr_embedded: true,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Logo]_\n");
    assert_eq!(out.report.images_skipped, 1);
    assert_eq!(out.report.warnings, vec!["imagesSkipped:1".to_owned()]);
}

/// Motor OCR que siempre responde `OcrUnavailable` y cuenta las peticiones de fotogramas.
#[derive(Default)]
struct UnavailableOcr {
    calls: std::cell::Cell<u32>,
}

impl OcrSource for UnavailableOcr {
    fn image_frames(&self, _image: &[u8]) -> Result<u32, ConvertError> {
        self.calls.set(self.calls.get() + 1);
        Err(ConvertError::OcrUnavailable)
    }
    fn image_text(&self, _image: &[u8], _frame: u32, _embedded: bool) -> Result<Option<String>, ConvertError> {
        self.calls.set(self.calls.get() + 1);
        Err(ConvertError::OcrUnavailable)
    }
}

/// Motor OCR de un TIFF de 3 fotogramas: el primero se reconoce y los siguientes fallan.
struct FlakyFramesOcr;

impl OcrSource for FlakyFramesOcr {
    fn image_frames(&self, _image: &[u8]) -> Result<u32, ConvertError> {
        Ok(3)
    }
    fn image_text(&self, _image: &[u8], frame: u32, _embedded: bool) -> Result<Option<String>, ConvertError> {
        if frame == 0 {
            Ok(Some("Primer fotograma".into()))
        } else {
            Err(ConvertError::Corrupt("fotograma roto".into()))
        }
    }
}

/// DOCX con dos imágenes (`rId5` y `rId6`) entre dos párrafos.
fn docx_with_two_pictures() -> Vec<u8> {
    let document = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#,
        r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
        r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
        "<w:body>",
        "<w:p><w:r><w:t>Antes</w:t></w:r></w:p>",
        "<w:p><w:r><w:drawing><wp:docPr xmlns:wp=\"x\" id=\"1\" name=\"Uno\" descr=\"Uno\"/>",
        "<a:graphic><a:graphicData><a:blip r:embed=\"rId5\"/></a:graphicData></a:graphic>",
        "</w:drawing></w:r></w:p>",
        "<w:p><w:r><w:drawing><wp:docPr xmlns:wp=\"x\" id=\"2\" name=\"Dos\" descr=\"Dos\"/>",
        "<a:graphic><a:graphicData><a:blip r:embed=\"rId6\"/></a:graphicData></a:graphic>",
        "</w:drawing></w:r></w:p>",
        "</w:body></w:document>",
    );
    let rels = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#,
        r#"<Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image2.png"/>"#,
        "</Relationships>",
    );
    zip_bytes(&[
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/media/image1.png", b"PNGDATA1"),
        ("word/media/image2.png", b"PNGDATA2"),
    ])
}

#[test]
fn ocr_unavailable_warns_once_and_stops_asking_for_ocr() {
    let d = dir();
    let path = write_file(d.path(), "dos_imagenes.docx", &docx_with_two_pictures());
    let ocr = UnavailableOcr::default();
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ocr_embedded: true,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Uno]_\n\n_[imagen: Dos]_\n");
    assert_eq!(out.report.warnings, vec!["ocrUnavailable".to_owned()]);
    // Solo la primera imagen llega al motor; la segunda ya no se intenta.
    assert_eq!(ocr.calls.get(), 1);
    assert_eq!(out.report.ocr_images, 0);
}

#[test]
fn embedded_frame_failure_keeps_text_of_previous_frames() {
    let d = dir();
    let path = write_file(d.path(), "tiff_roto.docx", &docx_with_picture());
    let opts = ConvertOptions {
        ocr: Some(&FlakyFramesOcr),
        ocr_embedded: true,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Logo]_\n\nPrimer fotograma\n");
    assert_eq!(out.report.warnings, vec!["ocrImageError:1".to_owned()]);
    // Solo el primer fotograma se reconoció; el fallo en el segundo corta la imagen.
    assert_eq!(out.report.ocr_images, 1);
    assert_eq!(out.report.images_skipped, 0);
}

#[test]
fn pdf_ocr_error_keeps_native_text() {
    let d = dir();
    let path = pdf_path(d.path());
    let pdf = FakePdfOcr {
        pages: vec!["Hola".into()],
        geometry: vec![geometry(0.0)],
        ocr: vec![Err(ConvertError::Corrupt("fallo".into()))],
    };
    let ocr = FakeOcr::default();
    let opts = ConvertOptions {
        pdf: Some(&pdf),
        ocr: Some(&ocr),
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, "Hola\n");
    assert_eq!(out.report.warnings, vec!["ocrPageError:1".to_owned()]);
    assert!(out.report.pages_without_text.is_empty());
    assert!(out.report.ocr_pages.is_empty());
}

#[test]
fn docx_embedded_image_ocr_error_is_warning() {
    let d = dir();
    let path = write_file(d.path(), "roto.docx", &docx_with_picture());
    let ocr = FakeOcr {
        frames: 1,
        texts: vec![],
        fail: true,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ocr_embedded: true,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Logo]_\n");
    assert_eq!(out.report.warnings, vec!["ocrImageError:1".to_owned()]);
}

#[test]
fn pptx_embedded_image_gets_ocr_text() {
    let slide = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#,
        r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#,
        r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        "<p:cSld><p:spTree>",
        "<p:pic><p:nvPicPr><p:cNvPr id=\"2\" name=\"Foto\" descr=\"Foto\"/></p:nvPicPr>",
        "<p:blipFill><a:blip r:embed=\"rId2\"/></p:blipFill></p:pic>",
        "</p:spTree></p:cSld></p:sld>",
    );
    let rels = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#,
        "</Relationships>",
    );
    let d = dir();
    let bytes = zip_bytes(&[
        ("ppt/slides/slide1.xml", slide.as_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", rels.as_bytes()),
        ("ppt/media/image1.png", b"PNGDATA"),
    ]);
    let path = write_file(d.path(), "diapositiva.pptx", &bytes);
    let ocr = FakeOcr {
        frames: 1,
        texts: vec![Some("Texto de la foto".into())],
        fail: false,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ocr_embedded: true,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("pptx");
    assert_eq!(
        out.markdown,
        "## Diapositiva 1\n\n_[imagen: Foto]_\n\nTexto de la foto\n"
    );
    assert_eq!(out.report.ocr_images, 1);
}

#[test]
fn ocr_embedded_flag_off_skips_embedded_ocr() {
    let d = dir();
    let path = write_file(d.path(), "flag.docx", &docx_with_picture());
    let ocr = FakeOcr {
        frames: 1,
        texts: vec![Some("no debe aparecer".into())],
        fail: false,
    };
    let opts = ConvertOptions {
        ocr: Some(&ocr),
        ocr_embedded: false,
        ..Default::default()
    };
    let out = run(&path, &opts).expect("docx");
    assert_eq!(out.markdown, "Antes\n\n_[imagen: Logo]_\n");
    assert_eq!(out.report.ocr_images, 0);
}
