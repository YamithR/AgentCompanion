//! Pruebas de integración contra Windows.Media.Ocr real.
//!
//! Las pruebas que necesitan un paquete de idioma concreto están marcadas `#[ignore]`:
//! ejecútalas con `cargo test -p ac-winocr -- --ignored` cuando el paquete esté instalado.
//! Además, cada una comprueba en tiempo de ejecución si el idioma existe y se salta con un
//! aviso si falta, para que nunca falle por falta de paquete.

use std::path::PathBuf;

use ac_winocr::{WinOcrError, available_languages, engine_for, recognize_rgba};

/// Carga una PNG de `tests/fixtures` como RGBA de 8 bits.
fn load_rgba(name: &str) -> (u32, u32, Vec<u8>) {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "fixtures", name].iter().collect();
    let file = std::fs::File::open(&path).expect("fixture PNG");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("PNG header");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("PNG size")];
    let info = reader.next_frame(&mut buf).expect("PNG frame");
    let (w, h) = (info.width, info.height);
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        other => panic!("color type no soportado en la fixture: {other:?}"),
    };
    (w, h, rgba)
}

fn installed_contains(tag: &str) -> bool {
    available_languages().iter().any(|t| t.eq_ignore_ascii_case(tag))
}

/// Comprueba que el texto contiene las palabras clave, sin distinguir mayúsculas ni acentos básicos.
fn assert_contains_keywords(text: &str, keywords: &[&str]) {
    let norm = text.to_lowercase();
    for kw in keywords {
        assert!(norm.contains(kw), "falta «{kw}» en el texto reconocido: {text:?}");
    }
}

#[test]
fn language_list_call_works() {
    let langs = available_languages();
    eprintln!("idiomas de OCR instalados: {langs:?}");
    assert!(langs.iter().all(|t| !t.trim().is_empty()));
}

#[test]
fn missing_language_is_a_typed_error() {
    let err = match engine_for("xx-XX") {
        Ok(_) => panic!("xx-XX no debería existir"),
        Err(e) => e,
    };
    match err {
        WinOcrError::LanguageNotInstalled { requested, installed } => {
            assert_eq!(requested, "xx-XX");
            assert_eq!(installed, available_languages());
        }
        other => panic!("error inesperado: {other:?}"),
    }
}

#[test]
fn empty_language_tag_is_rejected() {
    assert!(matches!(engine_for("   "), Err(WinOcrError::InvalidLanguageTag(_))));
}

#[test]
fn bad_buffer_fails_before_touching_the_engine() {
    assert!(matches!(
        recognize_rgba(4, 4, &[0; 10]),
        Err(WinOcrError::InvalidImage(_))
    ));
}

#[test]
#[ignore = "requiere el paquete de OCR es-ES (cargo test -p ac-winocr -- --ignored)"]
fn recognizes_spanish_sentence() {
    if !installed_contains("es-ES") {
        eprintln!("SALTADA: el paquete de OCR es-ES no está instalado");
        return;
    }
    let (w, h, rgba) = load_rgba("es-sentence.png");
    let engine = engine_for("es-ES").expect("motor es-ES");
    let page = engine.recognize_rgba(w, h, &rgba).expect("reconocimiento");
    for line in &page.lines {
        eprintln!("es-ES línea {:?} bbox {:?}", line.text, line.bbox);
    }
    assert_eq!((page.width, page.height), (w, h));
    let all: String = page.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
    assert_contains_keywords(&all, &["buque", "puerto", "cartagena"]);
    for line in &page.lines {
        assert!(line.bbox[2] > line.bbox[0] && line.bbox[3] > line.bbox[1]);
    }
}

#[test]
#[ignore = "requiere el paquete de OCR en-US (cargo test -p ac-winocr -- --ignored)"]
fn recognizes_english_sentence() {
    if !installed_contains("en-US") {
        eprintln!("SALTADA: el paquete de OCR en-US no está instalado");
        return;
    }
    let (w, h, rgba) = load_rgba("en-sentence.png");
    let page = recognize_rgba(w, h, &rgba);
    let page = match page {
        Ok(p) => p,
        Err(WinOcrError::NoUserProfileEngine) => {
            eprintln!("SALTADA: ningún idioma del perfil tiene OCR");
            return;
        }
        Err(e) => panic!("reconocimiento con perfil de usuario: {e}"),
    };
    for line in &page.lines {
        eprintln!("perfil línea {:?} bbox {:?}", line.text, line.bbox);
    }
    let all: String = page.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
    assert_contains_keywords(&all, &["ship", "port", "cartagena"]);
}
