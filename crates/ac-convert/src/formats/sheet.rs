//! XLSX, XLS y ODS con calamine. Cada hoja no vacía es un encabezado (nombre de la hoja) y una
//! tabla GFM. Las fórmulas se muestran como su último valor calculado.
//!
//! Seguridad: en XLSX, antes de que calamine construya el rango denso de una hoja, se recorren
//! sus posiciones de celda (con presupuesto de bytes y nodos) y se rechaza el libro si el área
//! filas × columnas supera `MAX_SHEET_AREA`. Así una hoja con `A1` y `CV1000000` no reserva ~3 GB.

use std::path::Path;

use calamine::{Data, ExcelDateTime, Range, Reader, open_workbook_auto};
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;

use super::FormatReader;
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::error::{corrupt, limit};
use crate::limits::MAX_XML_NODES;
use crate::model::{Block, Builder, Doc};
use crate::zipio::{self, Package};

/// Celdas de área máxima (filas × columnas, contando desde la primera celda con datos) por hoja.
/// 10 M celdas son unos 320 MB en memoria; una hoja de Excel llena cabe en la mitad de ese límite.
const MAX_SHEET_AREA: u64 = 10_000_000;
/// Filas entre comprobaciones de cancelación al convertir una hoja grande.
const ROWS_PER_CANCEL_CHECK: usize = 4096;

pub(crate) struct Sheet;

impl FormatReader for Sheet {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if ext != "xls" {
            // XLSX y ODS son ZIP: se comprueban límites antes de que calamine los descomprima.
            let mut zip = zipio::open(path, ctx)?;
            let media_prefix = if ext == "ods" { "Pictures/" } else { "xl/media/" };
            let media = zipio::names(&zip)
                .iter()
                .filter(|n| n.starts_with(media_prefix))
                .count();
            ctx.report.images_found = u32::try_from(media).unwrap_or(u32::MAX);
            if ext == "xlsx" {
                check_xlsx_extent(&mut zip, ctx)?;
            }
        }

        let mut workbook = open_workbook_auto(path).map_err(|e| corrupt(format_args!("hoja de cálculo: {e}")))?;
        let mut out = Builder::default();
        for name in workbook.sheet_names() {
            ctx.check()?;
            let range = match workbook.worksheet_range(&name) {
                Ok(range) => range,
                Err(_) => {
                    ctx.warn(format!("sheetUnreadable:{name}"));
                    continue;
                }
            };
            let rows = trimmed_rows(&range, ctx)?;
            if rows.is_empty() {
                continue;
            }
            out.block(Block::Heading { level: 2, text: name });
            out.block(Block::Table { rows });
        }
        Ok(out.finish())
    }
}

/// Filas como texto, sin filas ni columnas vacías en los bordes. Vacío si la hoja no tiene datos.
fn trimmed_rows(range: &Range<Data>, ctx: &Ctx<'_>) -> Result<Vec<Vec<String>>, ConvertError> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (i, row) in range.rows().enumerate() {
        if i % ROWS_PER_CANCEL_CHECK == 0 {
            ctx.check()?;
        }
        rows.push(row.iter().map(cell_text).collect());
    }
    while rows.last().is_some_and(|r| r.iter().all(String::is_empty)) {
        rows.pop();
    }
    // Una sola pasada: quitar N filas del principio con `remove(0)` en un bucle es O(N²).
    let leading = rows
        .iter()
        .position(|r| !r.iter().all(String::is_empty))
        .unwrap_or(rows.len());
    rows.drain(..leading);
    let width = rows
        .iter()
        .map(|r| r.iter().rposition(|c| !c.is_empty()).map_or(0, |i| i + 1))
        .max()
        .unwrap_or(0);
    for row in &mut rows {
        row.truncate(width);
        row.resize(width, String::new());
    }
    if width == 0 {
        rows.clear();
    }
    Ok(rows)
}

fn cell_text(value: &Data) -> String {
    match value {
        Data::Empty => String::new(),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Float(f) => format_number(*f),
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Data::DateTime(dt) if dt.is_duration() => format_number(dt.as_f64()),
        Data::DateTime(dt) => iso_datetime(dt),
        // Texto de Excel tal cual (`#DIV/0!`, `#N/A`, `#REF!`...).
        Data::Error(e) => e.to_string(),
    }
}

/// Fecha y hora ISO 8601: `2023-01-01`, con `HH:MM:SS` solo si la hora no es medianoche.
/// Un valor menor que 1 es solo hora y se escribe `HH:MM:SS`.
fn iso_datetime(dt: &ExcelDateTime) -> String {
    let (year, month, day, hour, minute, second, _millis) = dt.to_ymd_hms_milli();
    let time = format!("{hour:02}:{minute:02}:{second:02}");
    if dt.as_f64() < 1.0 {
        return time;
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    if hour == 0 && minute == 0 && second == 0 {
        date
    } else {
        format!("{date} {time}")
    }
}

/// Número sin ceros decimales innecesarios (`3` en lugar de `3.0`).
fn format_number(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

/// Recorre las celdas de cada hoja XLSX y rechaza el libro si alguna supera `MAX_SHEET_AREA`.
fn check_xlsx_extent(zip: &mut Package, ctx: &mut Ctx<'_>) -> Result<(), ConvertError> {
    let parts: Vec<String> = zipio::names(zip)
        .into_iter()
        .filter(|n| n.starts_with("xl/worksheets/") && n.ends_with(".xml"))
        .collect();
    for name in parts {
        ctx.check()?;
        let Some(bytes) = zipio::read_entry(zip, &name, ctx)? else {
            continue;
        };
        if extent_area(&bytes)? > MAX_SHEET_AREA {
            return Err(limit("sheetArea"));
        }
    }
    Ok(())
}

/// Área (filas × columnas) que ocupan las celdas de una hoja, contada desde la esquina superior
/// izquierda de su rango de posiciones, igual que calamine.
fn extent_area(xml: &[u8]) -> Result<u64, ConvertError> {
    let mut reader = XmlReader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let (mut min_row, mut max_row) = (u64::MAX, 0u64);
    let (mut min_col, mut max_col) = (u64::MAX, 0u64);
    let mut nodes = 0usize;
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| corrupt(format_args!("hoja: {e}")))?
        {
            Event::Start(start) | Event::Empty(start) => {
                nodes += 1;
                if nodes > MAX_XML_NODES {
                    return Err(limit("xmlNodes"));
                }
                if start.local_name().as_ref() == "c" {
                    for attr in start.attributes().flatten() {
                        if attr.key.as_ref() == "r"
                            && let Some((col, row)) = parse_cell_ref(attr.value.as_bytes())
                        {
                            min_row = min_row.min(row);
                            max_row = max_row.max(row);
                            min_col = min_col.min(col);
                            max_col = max_col.max(col);
                        }
                    }
                }
            }
            Event::DocType(_) => return Err(limit("xmlEntities")),
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if max_row == 0 && max_col == 0 {
        return Ok(0);
    }
    Ok((max_row - min_row + 1).saturating_mul(max_col - min_col + 1))
}

/// Posición de una referencia de celda (`B12`) como (columna, fila), base 1. Las letras pasan de
/// una cifra en las columnas de Excel; se satura para no desbordar.
fn parse_cell_ref(reference: &[u8]) -> Option<(u64, u64)> {
    let letters = reference.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let digits = &reference[letters..];
    if letters == 0 || digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let col = reference[..letters].iter().fold(0u64, |acc, b| {
        acc.saturating_mul(26)
            .saturating_add(u64::from(b.to_ascii_uppercase() - b'A' + 1))
    });
    let row = digits.iter().fold(0u64, |acc, b| {
        acc.saturating_mul(10).saturating_add(u64::from(b - b'0'))
    });
    Some((col, row))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_drop_needless_decimals() {
        assert_eq!(format_number(3.0), "3");
        assert_eq!(format_number(-2.0), "-2");
        assert_eq!(format_number(2.5), "2.5");
    }

    #[test]
    fn cell_refs_parse_columns_and_rows() {
        assert_eq!(parse_cell_ref(b"A1"), Some((1, 1)));
        assert_eq!(parse_cell_ref(b"Z10"), Some((26, 10)));
        assert_eq!(parse_cell_ref(b"AA2"), Some((27, 2)));
        assert_eq!(parse_cell_ref(b"12"), None);
        assert_eq!(parse_cell_ref(b"A"), None);
    }

    #[test]
    fn extent_is_rows_times_columns_of_used_cells() {
        let xml = br#"<worksheet><sheetData><row r="1"><c r="A1"/></row><row r="1000000"><c r="CV1000000"/></row></sheetData></worksheet>"#;
        // A1 y CV1000000: 1 000 000 filas × 100 columnas (C=3, V=22 -> 3×26+22 = 100).
        assert_eq!(extent_area(xml).expect("extent"), 100_000_000);
    }
}
