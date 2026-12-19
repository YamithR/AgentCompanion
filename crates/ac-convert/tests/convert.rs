//! Pruebas de integración: formatos, límites, codificaciones, nombres y determinismo.

mod common;

use ac_convert::{ConvertError, ConvertOptions, Limits, convert_file, output_name};
use ac_core::settings::OutputNaming;
use common::*;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

#[test]
fn docx_headings_lists_tables_and_images() {
    let d = dir();
    let path = write_file(d.path(), "informe.docx", &docx_bytes());
    let out = convert(&path).expect("docx");
    let expected =
        "# Titulo\n\nHola mundo\n\n1. uno\n2. dos\n\n| A\\|1 | B |\n| --- | --- |\n| x | y |\n\n_[imagen: Logo]_\n";
    assert_eq!(out.markdown, expected);
    assert_eq!(out.report.images_found, 1);
    assert!(!out.report.empty_output);
}

#[test]
fn pptx_slides_in_numeric_order() {
    let d = dir();
    // Orden de entrada desordenado y numeración de dos cifras: slide10 va después de slide2.
    let path = write_file(d.path(), "deck.pptx", &pptx_bytes(&[10, 2, 1]));
    let out = convert(&path).expect("pptx");
    let headings: Vec<&str> = out.markdown.lines().filter(|l| l.starts_with("## ")).collect();
    // Sin presentation.xml: orden numérico del nombre y numeración por posición.
    assert_eq!(headings, ["## Diapositiva 1", "## Diapositiva 2", "## Diapositiva 3"]);
    assert_eq!(out.report.images_found, 1);
}

#[test]
fn xlsx_sheets_tables_and_empty_sheet_skipped() {
    let d = dir();
    let path = write_file(d.path(), "datos.xlsx", &xlsx_bytes());
    let out = convert(&path).expect("xlsx");
    assert_eq!(
        out.markdown,
        "## Datos\n\n| Nombre | Valor |\n| --- | --- |\n| x | 3 |\n"
    );
}

#[test]
fn zip_bomb_declared_size_is_refused() {
    let d = dir();
    let big = vec![b'a'; 2 * 1024 * 1024];
    let bytes = zip_bytes(&[("word/document.xml", big.as_slice())]);
    let path = write_file(d.path(), "bomba.docx", &bytes);
    let opts = ConvertOptions {
        limits: Limits {
            max_uncompressed_bytes: 1024 * 1024,
            ..Limits::default()
        },
        pdf: None,
        ..Default::default()
    };
    assert_eq!(
        convert_with(&path, &opts).unwrap_err(),
        ConvertError::Limit("uncompressedBytes".into())
    );
}

#[test]
fn zip_entry_count_is_limited() {
    let d = dir();
    let bytes = zip_bytes(&[("a.xml", b"<a/>"), ("b.xml", b"<b/>"), ("c.xml", b"<c/>")]);
    let path = write_file(d.path(), "muchos.docx", &bytes);
    let opts = ConvertOptions {
        limits: Limits {
            max_zip_entries: 2,
            ..Limits::default()
        },
        pdf: None,
        ..Default::default()
    };
    assert_eq!(
        convert_with(&path, &opts).unwrap_err(),
        ConvertError::Limit("zipEntries".into())
    );
}

#[test]
fn truncated_zip_is_corrupt_and_never_panics() {
    let d = dir();
    let full = docx_bytes();
    for cut in [full.len() / 2, full.len() - 10, 30] {
        let path = write_file(d.path(), "trunc.docx", &full[..cut]);
        let err = convert(&path).unwrap_err();
        assert!(matches!(err, ConvertError::Corrupt(_)), "cut {cut}: {err:?}");
    }
}

#[test]
fn ole_container_with_office_extension_is_encrypted() {
    let d = dir();
    let mut bytes = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    bytes.extend_from_slice(&[0u8; 64]);
    let path = write_file(d.path(), "secreto.docx", &bytes);
    assert_eq!(convert(&path).unwrap_err(), ConvertError::Encrypted);
}

#[test]
fn xml_entity_declarations_are_refused() {
    let d = dir();
    let xml = br#"<?xml version="1.0"?><!DOCTYPE r [<!ENTITY e "boom">]><r>&e;&e;</r>"#;
    let path = write_file(d.path(), "entidades.xml", xml);
    assert_eq!(convert(&path).unwrap_err(), ConvertError::Limit("xmlEntities".into()));
}

#[test]
fn xml_is_pretty_printed_in_fence() {
    let d = dir();
    let path = write_file(d.path(), "nota.xml", b"<nota><a>1</a><b x=\"2\"/></nota>");
    let out = convert(&path).expect("xml");
    assert_eq!(
        out.markdown,
        "```xml\n<nota>\n  <a>1</a>\n  <b x=\"2\"/>\n</nota>\n```\n"
    );
}

#[test]
fn json_is_pretty_printed_in_fence() {
    let d = dir();
    let path = write_file(d.path(), "datos.json", br#"{"b":1,"a":[true,null]}"#);
    let out = convert(&path).expect("json");
    assert!(
        out.markdown
            .starts_with("```json\n{\n  \"b\": 1,\n  \"a\": [\n    true,\n    null\n  ]\n}\n"),
        "{}",
        out.markdown
    );
    assert!(out.markdown.ends_with("}\n```\n"));
}

#[test]
fn txt_utf16_bom_round_trip() {
    let d = dir();
    let mut bytes = vec![0xFF, 0xFE];
    for u in "Año\n\nLínea ✓".encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let path = write_file(d.path(), "u16.txt", &bytes);
    let out = convert(&path).expect("txt");
    assert_eq!(out.markdown, "Año\n\nLínea ✓\n");
    assert!(out.report.warnings.is_empty());
}

#[test]
fn txt_windows_1252_fallback() {
    let d = dir();
    let path = write_file(d.path(), "cp1252.txt", b"Espa\xF1ol \x80");
    let out = convert(&path).expect("txt");
    assert_eq!(out.markdown, "Español €\n");
}

#[test]
fn csv_cells_escape_pipes_and_newlines() {
    let d = dir();
    let path = write_file(
        d.path(),
        "tabla.csv",
        "nombre,nota\n\"a|b\",\"línea1\nlínea2\"\n".as_bytes(),
    );
    let out = convert(&path).expect("csv");
    assert_eq!(
        out.markdown,
        "| nombre | nota |\n| --- | --- |\n| a\\|b | línea1<br>línea2 |\n"
    );
}

#[test]
fn html_drops_scripts_and_keeps_tables() {
    let d = dir();
    let html = b"<html><head><style>p{color:red}</style></head><body><script>alert(1)</script><h1>Hola</h1><table><tr><th>A</th></tr><tr><td>1</td></tr></table></body></html>";
    let path = write_file(d.path(), "pagina.html", html);
    let out = convert(&path).expect("html");
    assert!(out.markdown.contains("Hola"), "{}", out.markdown);
    assert!(!out.markdown.contains("alert"), "{}", out.markdown);
    assert!(!out.markdown.contains("color:red"), "{}", out.markdown);
    assert!(out.markdown.contains("| A |"), "{}", out.markdown);
}

#[test]
fn eml_multipart_with_attachment() {
    let d = dir();
    let eml = concat!(
        "From: Ana <ana@example.com>\r\n",
        "To: bob@example.com\r\n",
        "Subject: Prueba\r\n",
        "Date: Mon, 1 Jan 2024 10:00:00 +0000\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=\"B\"\r\n",
        "\r\n",
        "--B\r\n",
        "Content-Type: multipart/alternative; boundary=\"A\"\r\n",
        "\r\n",
        "--A\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "Hola texto\r\n",
        "--A\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<p>Hola html</p>\r\n",
        "--A--\r\n",
        "--B\r\n",
        "Content-Type: application/pdf; name=\"informe.pdf\"\r\n",
        "Content-Disposition: attachment; filename=\"informe.pdf\"\r\n",
        "Content-Transfer-Encoding: base64\r\n",
        "\r\n",
        "JVBERi0=\r\n",
        "--B--\r\n",
    );
    let path = write_file(d.path(), "mensaje.eml", eml.as_bytes());
    let out = convert(&path).expect("eml");
    let md = &out.markdown;
    assert!(md.starts_with("# Prueba\n"), "{md}");
    // El `<` de la dirección se escapa: sin escapar, Markdown lo tomaría como autolink HTML.
    assert!(md.contains("| De | Ana \\<ana@example.com> |"), "{md}");
    assert!(md.contains("| Para | bob@example.com |"), "{md}");
    assert!(md.contains("Hola texto"), "{md}");
    assert!(!md.contains("Hola html"), "{md}");
    assert!(md.ends_with("## Adjuntos\n\n- informe.pdf\n"), "{md}");
}

#[test]
fn pdf_pages_without_text_are_reported() {
    let d = dir();
    let path = write_file(d.path(), "doc.pdf", b"%PDF-1.4\n%fake\n");
    let source = FakePdf {
        pages: vec!["Hola".into(), "  ".into(), "Fin".into()],
    };
    let opts = ConvertOptions {
        limits: Limits::default(),
        pdf: Some(&source),
        ..Default::default()
    };
    let out = convert_with(&path, &opts).expect("pdf");
    assert_eq!(out.markdown, "Hola\n\n---\n\nFin\n");
    assert_eq!(out.report.pages_without_text, vec![2]);
}

#[test]
fn pdf_without_text_source_is_unsupported() {
    let d = dir();
    let path = write_file(d.path(), "doc.pdf", b"%PDF-1.4\n");
    assert_eq!(convert(&path).unwrap_err(), ConvertError::Unsupported("pdf".into()));
}

#[test]
fn msg_garbage_gives_warning_not_panic() {
    let d = dir();
    let path = write_file(d.path(), "roto.msg", b"not a compound file at all");
    let out = convert(&path).expect("msg");
    assert_eq!(out.markdown, "");
    assert!(out.report.empty_output);
    assert!(out.report.warnings.iter().any(|w| w == "msgUnreadable"));
}

#[test]
fn output_is_deterministic() {
    let d = dir();
    let path = write_file(d.path(), "informe.docx", &docx_bytes());
    let first = convert(&path).expect("first");
    let second = convert(&path).expect("second");
    assert_eq!(first.markdown.as_bytes(), second.markdown.as_bytes());
    assert_eq!(first.report, second.report);
}

#[test]
fn cancelled_before_start_returns_cancelled() {
    let d = dir();
    let path = write_file(d.path(), "a.txt", b"hola");
    let cancel = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(
        convert_file(&path, &ConvertOptions::default(), &cancel).unwrap_err(),
        ConvertError::Cancelled
    );
}

#[test]
fn unsupported_and_oversized_inputs() {
    let d = dir();
    let exe = write_file(d.path(), "programa.EXE", b"MZ");
    assert_eq!(convert(&exe).unwrap_err(), ConvertError::Unsupported("exe".into()));

    let txt = write_file(d.path(), "grande.txt", &vec![b'x'; 2048]);
    let opts = ConvertOptions {
        limits: Limits {
            max_input_bytes: 1024,
            ..Limits::default()
        },
        pdf: None,
        ..Default::default()
    };
    assert_eq!(convert_with(&txt, &opts).unwrap_err(), ConvertError::TooLarge);
}

#[test]
fn error_serializes_with_kind_tag() {
    let v = serde_json::to_value(ConvertError::Limit("zipEntries".into())).unwrap();
    assert_eq!(v, serde_json::json!({"kind": "limit", "detail": "zipEntries"}));
    let v = serde_json::to_value(ConvertError::TooLarge).unwrap();
    assert_eq!(v, serde_json::json!({"kind": "tooLarge"}));
}

#[test]
fn output_names_do_not_collide_in_a_batch() {
    let mut reserved: Vec<String> = Vec::new();
    for input in ["informe.pdf", "informe.docx", "INFORME.pdf", "informe.pdf"] {
        let name = output_name(input, OutputNaming::StemThenFullName, |c| {
            reserved.iter().any(|r| r.eq_ignore_ascii_case(c))
        });
        reserved.push(name);
    }
    assert_eq!(
        reserved,
        ["informe.md", "informe.docx.md", "INFORME.pdf.md", "informe.pdf-2.md"]
    );
}

#[test]
fn supported_extensions_are_lowercase_and_include_core_formats() {
    let exts = ac_convert::supported_extensions();
    for e in [
        "docx", "pptx", "xlsx", "xls", "ods", "pdf", "eml", "msg", "csv", "html", "json", "xml", "txt",
    ] {
        assert!(exts.contains(&e), "falta {e}");
    }
    assert!(exts.iter().all(|e| e.chars().all(|c| c.is_ascii_lowercase())));
}

#[test]
fn ods_sheet_becomes_table() {
    let d = dir();
    let content = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet><table:table table:name="Hoja1"><table:table-row><table:table-cell office:value-type="string"><text:p>Col</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="2.5"><text:p>2.5</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#;
    let bytes = zip_bytes(&[
        ("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"),
        (
            "META-INF/manifest.xml",
            b"<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"/>",
        ),
        ("content.xml", content),
    ]);
    let path = write_file(d.path(), "hoja.ods", &bytes);
    let out = convert(&path).expect("ods");
    assert_eq!(out.markdown, "## Hoja1\n\n| Col | 2.5 |\n| --- | --- |\n");
}

#[test]
fn msg_with_subject_body_and_attachment() {
    use std::io::Cursor;
    let d = dir();
    let mut comp = cfb::CompoundFile::create(Cursor::new(Vec::new())).expect("cfb create");
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
    let streams: Vec<(&str, Vec<u8>)> = vec![
        ("/__substg1.0_0037001F", utf16("Reunion")),
        ("/__substg1.0_0C1A001F", utf16("Ana")),
        ("/__substg1.0_1000001F", utf16("Cuerpo del correo")),
    ];
    for (path, data) in &streams {
        let mut s = comp.create_new_stream(path).expect("stream");
        std::io::Write::write_all(&mut s, data).expect("write");
    }
    comp.create_storage("/__attach_00000000").expect("storage");
    {
        let mut s = comp
            .create_new_stream("/__attach_00000000/__substg1.0_3707001F")
            .expect("attach name");
        std::io::Write::write_all(&mut s, &utf16("plano.pdf")).expect("write");
    }
    comp.flush().expect("flush");
    let bytes = comp.into_inner().into_inner();
    let path = write_file(d.path(), "correo.msg", &bytes);
    let out = convert(&path).expect("msg");
    assert!(out.markdown.starts_with("# Reunion\n"), "{}", out.markdown);
    assert!(out.markdown.contains("| De | Ana |"), "{}", out.markdown);
    assert!(out.markdown.contains("Cuerpo del correo"), "{}", out.markdown);
    assert!(
        out.markdown.ends_with("## Adjuntos\n\n- plano.pdf\n"),
        "{}",
        out.markdown
    );
}

#[test]
fn html_headerless_table_keeps_rows_and_columns() {
    let d = dir();
    let html = b"<table><tbody><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></tbody></table>";
    let path = write_file(d.path(), "tabla.html", html);
    let out = convert(&path).expect("html");
    assert_eq!(out.markdown, "| a | b |\n| --- | --- |\n| c | d |\n");
}

#[test]
fn html_br_inside_cell_becomes_line_break_marker() {
    let d = dir();
    let html = b"<table><tr><th>x</th></tr><tr><td>x<br>y</td></tr></table>";
    let path = write_file(d.path(), "celda.html", html);
    let out = convert(&path).expect("html");
    assert!(out.markdown.contains("| x<br>y |"), "{}", out.markdown);
}

#[test]
fn eml_html_only_body_drops_style_and_script() {
    let d = dir();
    let eml = concat!(
        "From: ana@example.com\r\n",
        "Subject: Hola\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<html><head><style>.x{color:red}</style></head><body><script>var a=1;</script><p>Cuerpo visible</p></body></html>",
    );
    let path = write_file(d.path(), "html.eml", eml.as_bytes());
    let out = convert(&path).expect("eml");
    assert!(out.markdown.contains("Cuerpo visible"), "{}", out.markdown);
    assert!(!out.markdown.contains("color:red"), "{}", out.markdown);
    assert!(!out.markdown.contains("var a"), "{}", out.markdown);
}

#[test]
fn xlsx_many_leading_empty_rows_convert_in_linear_time() {
    // Una celda vacía en A1 y texto en la fila 100 000: 99 999 filas vacías al principio.
    let d = dir();
    let data = r#"<row r="1"><c r="A1" t="inlineStr"><is><t></t></is></c></row><row r="100000"><c r="A100000" t="inlineStr"><is><t>fin</t></is></c></row>"#;
    let path = write_file(d.path(), "vacias.xlsx", &xlsx_single_sheet(data, None));
    let started = std::time::Instant::now();
    let out = convert(&path).expect("xlsx");
    let elapsed = started.elapsed();
    assert_eq!(out.markdown, "## Hoja1\n\n| fin |\n| --- |\n");
    assert!(elapsed < std::time::Duration::from_secs(20), "tardó {elapsed:?}");
}

#[test]
fn xlsx_date_cells_are_iso_dates_and_error_cells_are_excel_text() {
    let d = dir();
    let data = r#"<row r="1"><c r="A1" s="1"><v>44927</v></c><c r="B1" t="e"><v>#DIV/0!</v></c><c r="C1" t="e"><v>#N/A</v></c></row>"#;
    let path = write_file(
        d.path(),
        "fechas.xlsx",
        &xlsx_single_sheet(data, Some(&styles_with_date())),
    );
    let out = convert(&path).expect("xlsx");
    assert!(
        out.markdown.contains("| 2023-01-01 | #DIV/0! | #N/A |"),
        "{}",
        out.markdown
    );
}

#[test]
fn xlsx_sparse_huge_area_is_refused_before_allocation() {
    // A1 y CV1000000 ocupan un rango denso de 100 M celdas.
    let d = dir();
    let data = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c></row><row r="1000000"><c r="CV1000000" t="inlineStr"><is><t>y</t></is></c></row>"#;
    let path = write_file(d.path(), "disperso.xlsx", &xlsx_single_sheet(data, None));
    let err = convert(&path).unwrap_err();
    assert_eq!(err, ConvertError::Limit("sheetArea".to_owned()));
}

#[test]
fn json_keeps_key_order_and_number_text() {
    let d = dir();
    let path = write_file(
        d.path(),
        "orden.json",
        br#"{"zeta":1.10,"alfa":1e3,"grande":12345678901234567890}"#,
    );
    let out = convert(&path).expect("json");
    let zeta = out.markdown.find("\"zeta\"").expect("zeta");
    let alfa = out.markdown.find("\"alfa\"").expect("alfa");
    assert!(zeta < alfa, "{}", out.markdown);
    assert!(out.markdown.contains("\"zeta\": 1.10"), "{}", out.markdown);
    assert!(out.markdown.contains("\"alfa\": 1e+3"), "{}", out.markdown);
    assert!(out.markdown.contains("12345678901234567890"), "{}", out.markdown);
    assert!(out.report.warnings.is_empty());
}

/// Un JSON hostil no debe tumbar el proceso por desbordamiento de pila (el convertidor corre
/// dentro de la app de bandeja). Con `cargo test --workspace` se unifican las features de
/// serde_json igual que en la app (Tauri activa `raw_value`).
#[test]
fn json_deep_nesting_is_rejected_not_overflowed() {
    let d = dir();
    let depth = 200_000;
    let text = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let path = write_file(d.path(), "profundo.json", text.as_bytes());
    assert!(
        convert(&path).is_err(),
        "un anidamiento de {depth} niveles debe rechazarse"
    );
}

/// RUSTSEC-2026-0650: el marcador privado de RawValue saltaba el límite de anidamiento.
#[test]
fn json_raw_value_marker_does_not_overflow_stack() {
    let mut nested = "1".to_string();
    for _ in 0..120 {
        let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120))
            .replace('\\', "\\u005c")
            .replace('"', "\\u0022");
        nested = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
    }
    let d = dir();
    let path = write_file(d.path(), "rawvalue.json", nested.as_bytes());
    // Puede convertirse o rechazarse; lo que no puede es abortar el proceso.
    let _ = convert(&path);
}

#[test]
fn json_duplicate_keys_warn() {
    let d = dir();
    let path = write_file(d.path(), "dup.json", br#"{"a":1,"b":[{"x":1,"x":2}],"a":3}"#);
    let out = convert(&path).expect("json");
    assert_eq!(out.report.warnings, ["duplicateKeys"]);
}

#[test]
fn pptx_order_follows_presentation_slide_list() {
    // Presentación reordenada: la diapositiva 3 va primero aunque su archivo se llame slide3.xml.
    let d = dir();
    let presentation = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="{P_NS}" xmlns:r="{R_NS}"><p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId1"/></p:sldIdLst></p:presentation>"#
    );
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="x" Target="slides/slide1.xml"/>
<Relationship Id="rId3" Type="x" Target="slides/slide3.xml"/>
</Relationships>"#;
    let s1 = slide_xml(1);
    let s3 = slide_xml(3);
    let bytes = zip_bytes(&[
        ("ppt/presentation.xml", presentation.as_bytes()),
        ("ppt/_rels/presentation.xml.rels", rels.as_bytes()),
        ("ppt/slides/slide1.xml", s1.as_slice()),
        ("ppt/slides/slide3.xml", s3.as_slice()),
    ]);
    let path = write_file(d.path(), "reordenada.pptx", &bytes);
    let out = convert(&path).expect("pptx");
    assert!(
        out.markdown
            .starts_with("## Diapositiva 1\n\nTitulo 3\n\n## Diapositiva 2\n\nTitulo 1"),
        "{}",
        out.markdown
    );
}

#[test]
fn msg_html_only_body_is_converted_and_rtf_only_is_warned() {
    use std::io::Cursor;
    let d = dir();
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
    let mut comp = cfb::CompoundFile::create(Cursor::new(Vec::new())).expect("cfb create");
    let html = b"<html><head><style>.x{color:red}</style></head><body><p>Hola desde HTML</p></body></html>";
    for (path, data) in [
        ("/__substg1.0_0037001F", utf16("Solo HTML")),
        ("/__substg1.0_10130102", html.to_vec()),
    ] {
        let mut s = comp.create_new_stream(path).expect("stream");
        std::io::Write::write_all(&mut s, &data).expect("write");
    }
    comp.flush().expect("flush");
    let path = write_file(d.path(), "html.msg", &comp.into_inner().into_inner());
    let out = convert(&path).expect("msg");
    assert!(out.markdown.contains("Hola desde HTML"), "{}", out.markdown);
    assert!(!out.markdown.contains("color:red"), "{}", out.markdown);

    let mut comp = cfb::CompoundFile::create(Cursor::new(Vec::new())).expect("cfb create");
    {
        let mut s = comp.create_new_stream("/__substg1.0_0037001F").expect("stream");
        std::io::Write::write_all(&mut s, &utf16("Solo RTF")).expect("write");
    }
    {
        let mut s = comp.create_new_stream("/__substg1.0_10090102").expect("stream");
        std::io::Write::write_all(&mut s, b"{\rtf1 hola}").expect("write");
    }
    comp.flush().expect("flush");
    let path = write_file(d.path(), "rtf.msg", &comp.into_inner().into_inner());
    let out = convert(&path).expect("msg");
    assert!(
        out.report.warnings.iter().any(|w| w == "msgBodyRtfOnly"),
        "{:?}",
        out.report.warnings
    );
}

#[test]
fn docx_list_defined_by_paragraph_style_is_a_list() {
    // La lista viene del estilo (y de un estilo `basedOn`), no de un `w:numPr` directo del párrafo.
    let d = dir();
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="{W_NS}"><w:body>
<w:p><w:pPr><w:pStyle w:val="ListNumber"/></w:pPr><w:r><w:t>uno</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Derivado"/></w:pPr><w:r><w:t>dos</w:t></w:r></w:p>
<w:p><w:r><w:t>Parrafo normal</w:t></w:r></w:p>
</w:body></w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="{W_NS}">
<w:style w:type="paragraph" w:styleId="ListNumber"><w:name w:val="List Number"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Derivado"><w:basedOn w:val="ListNumber"/></w:style>
</w:styles>"#
    );
    let numbering = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="{W_NS}">
<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
</w:numbering>"#
    );
    let bytes = zip_bytes(&[
        ("word/document.xml", document.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/numbering.xml", numbering.as_bytes()),
    ]);
    let path = write_file(d.path(), "estilos.docx", &bytes);
    let out = convert(&path).expect("docx");
    assert_eq!(out.markdown, "1. uno\n2. dos\n\nParrafo normal\n");
}

#[test]
fn pptx_placeholder_bullets_are_inherited_from_master() {
    let d = dir();
    let slide = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="{P_NS}" xmlns:a="{A_NS}"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:cNvPr id="3" name="Contenido"/><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr><p:spPr/>
<p:txBody><a:bodyPr/>
<a:p><a:r><a:t>Item A</a:t></a:r></a:p>
<a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>Sin viñeta</a:t></a:r></a:p>
</p:txBody></p:sp>
</p:spTree></p:cSld></p:sld>"#
    );
    let master = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:p="{P_NS}" xmlns:a="{A_NS}"><p:txStyles><p:bodyStyle><a:lvl1pPr><a:buChar char="•"/></a:lvl1pPr></p:bodyStyle></p:txStyles></p:sldMaster>"#
    );
    let presentation = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="{P_NS}" xmlns:r="{R_NS}"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
    );
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="x" Target="slides/slide1.xml"/>
</Relationships>"#;
    let bytes = zip_bytes(&[
        ("ppt/presentation.xml", presentation.as_bytes()),
        ("ppt/_rels/presentation.xml.rels", rels.as_bytes()),
        ("ppt/slides/slide1.xml", slide.as_bytes()),
        ("ppt/slideMasters/slideMaster1.xml", master.as_bytes()),
    ]);
    let path = write_file(d.path(), "viñetas.pptx", &bytes);
    let out = convert(&path).expect("pptx");
    assert_eq!(out.markdown, "## Diapositiva 1\n\n- Item A\n\nSin viñeta\n");
}
