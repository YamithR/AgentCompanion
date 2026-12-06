//! Utilidades de prueba: construcción de paquetes ZIP/OOXML/PDF de ejemplo en memoria.

#![allow(dead_code)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use ac_convert::{ConvertError, ConvertOptions, ConvertedFile, PdfTextSource, convert_file};

pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
pub const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub const S_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// ZIP en memoria con las entradas dadas (nombre, contenido).
pub fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("start_file");
        writer.write_all(data).expect("write entry");
    }
    writer.finish().expect("finish zip").into_inner()
}

/// Escribe `bytes` en `dir/name` y devuelve la ruta.
pub fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write sample");
    path
}

/// Conversión con límites por defecto y sin cancelar.
pub fn convert(path: &Path) -> Result<ConvertedFile, ConvertError> {
    convert_with(path, &ConvertOptions::default())
}

pub fn convert_with(path: &Path, opts: &ConvertOptions<'_>) -> Result<ConvertedFile, ConvertError> {
    let cancel = AtomicBool::new(false);
    convert_file(path, opts, &cancel)
}

/// Fuente de PDF de prueba: páginas con texto fijo.
pub struct FakePdf {
    pub pages: Vec<String>,
}

impl PdfTextSource for FakePdf {
    fn page_count(&self) -> Result<u32, ConvertError> {
        Ok(self.pages.len() as u32)
    }
    fn page_text(&self, index: u32) -> Result<String, ConvertError> {
        self.pages
            .get(index as usize)
            .cloned()
            .ok_or_else(|| ConvertError::Corrupt("página fuera de rango".into()))
    }
}

/// DOCX mínimo con estilos, numeración, tabla e imagen.
pub fn docx_bytes() -> Vec<u8> {
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{W_NS}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
<w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Titulo</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Hola </w:t></w:r><w:r><w:t>mundo</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>uno</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>dos</w:t></w:r></w:p>
<w:tbl>
<w:tr><w:tc><w:p><w:r><w:t>A|1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>y</w:t></w:r></w:p></w:tc></w:tr>
</w:tbl>
<w:p><w:r><w:drawing><wp:inline><wp:docPr id="1" name="Imagen 1" descr="Logo"/></wp:inline></w:drawing></w:r></w:p>
</w:body>
</w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="{W_NS}"><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style></w:styles>"#
    );
    let numbering = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="{W_NS}">
<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
</w:numbering>"#
    );
    zip_bytes(&[
        ("word/document.xml", document.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/numbering.xml", numbering.as_bytes()),
        ("word/media/image1.png", b"\x89PNG fake"),
    ])
}

/// Diapositiva PPTX con título y un párrafo.
pub fn slide_xml(n: u32) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="{P_NS}" xmlns:a="{A_NS}"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:cNvPr id="2" name="Titulo"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>
<p:txBody><a:bodyPr/><a:p><a:r><a:t>Titulo {n}</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld></p:sld>"#
    )
    .into_bytes()
}

/// PPTX con las diapositivas indicadas (en el orden dado).
pub fn pptx_bytes(numbers: &[u32]) -> Vec<u8> {
    let names: Vec<String> = numbers.iter().map(|n| format!("ppt/slides/slide{n}.xml")).collect();
    let slides: Vec<Vec<u8>> = numbers.iter().map(|n| slide_xml(*n)).collect();
    let mut entries: Vec<(&str, &[u8])> = Vec::new();
    for (name, data) in names.iter().zip(slides.iter()) {
        entries.push((name.as_str(), data.as_slice()));
    }
    entries.push(("ppt/media/image1.png", b"fake"));
    zip_bytes(&entries)
}

/// XLSX con una hoja con datos (una fórmula con valor calculado) y una hoja vacía.
pub fn xlsx_bytes() -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="{S_NS}" xmlns:r="{R_NS}"><sheets>
<sheet name="Datos" sheetId="1" r:id="rId1"/><sheet name="Vacia" sheetId="2" r:id="rId2"/>
</sheets></workbook>"#
    );
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#;
    let sheet1 = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="{S_NS}"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>Nombre</t></is></c><c r="B1" t="inlineStr"><is><t>Valor</t></is></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>x</t></is></c><c r="B2"><f>1+2</f><v>3</v></c></row>
</sheetData></worksheet>"#
    );
    let sheet2 = format!(r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="{S_NS}"><sheetData/></worksheet>"#);
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    zip_bytes(&[
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
    ])
}

/// XLSX con una sola hoja "Hoja1". `sheet_data` es el contenido de `<sheetData>` y `styles`, si
/// hay, el `styles.xml` (necesario para formatos de fecha).
pub fn xlsx_single_sheet(sheet_data: &str, styles: Option<&str>) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="{S_NS}" xmlns:r="{R_NS}"><sheets><sheet name="Hoja1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let wb_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="{S_NS}"><sheetData>{sheet_data}</sheetData></worksheet>"#
    );
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ];
    if let Some(styles) = styles {
        entries.push(("xl/styles.xml", styles.as_bytes()));
    }
    zip_bytes(&entries)
}

/// `styles.xml` con un formato de fecha (`numFmtId` 14) en el estilo 1.
pub fn styles_with_date() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="{S_NS}"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>"#
    )
}
