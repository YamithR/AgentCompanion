//! CSV: una tabla GFM. La primera fila hace de cabecera. Separador `,` o `;`, elegido por estructura.

use std::path::Path;

use super::{FormatReader, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding;
use crate::error::corrupt;
use crate::model::{Block, Doc};

pub(crate) struct Csv;

impl FormatReader for Csv {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
        let decoded = encoding::decode(&bytes);
        if decoded.lossy {
            ctx.warn("encodingLossy");
        }
        let delimiter = detect_delimiter(&decoded.text);
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(delimiter)
            .from_reader(decoded.text.as_bytes());
        let mut rows: Vec<Vec<String>> = Vec::new();
        for (i, record) in reader.records().enumerate() {
            if i % 1024 == 0 {
                ctx.check()?;
            }
            let record = record.map_err(|e| corrupt(format_args!("csv: {e}")))?;
            if record.iter().all(|c| c.trim().is_empty()) {
                continue;
            }
            rows.push(record.iter().map(str::to_owned).collect());
        }
        let mut doc = Doc::default();
        if !rows.is_empty() {
            doc.push(Block::Table { rows });
        }
        Ok(doc)
    }
}

/// Registros que se miran para elegir el separador.
const SAMPLE_RECORDS: usize = 20;

/// Elige `,` o `;` por estructura: el que da más registros con el mismo número de columnas (y ese
/// número es mayor que uno). Una cabecera como `Nombre;Ciudad, País` no engaña: con `,` las filas
/// `Ana;Madrid` tienen una sola columna. En empate gana `,`, que era el valor por defecto.
fn detect_delimiter(text: &str) -> u8 {
    let mut best: (u8, usize, usize) = (b',', 0, 0); // (separador, registros coherentes, columnas)
    for delimiter in *b",;" {
        let widths: Vec<usize> = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(delimiter)
            .from_reader(text.as_bytes())
            .records()
            .take(SAMPLE_RECORDS)
            .filter_map(Result::ok)
            .map(|r| r.len())
            .collect();
        let Some(columns) = most_common(&widths).filter(|&c| c > 1) else {
            continue;
        };
        let consistent = widths.iter().filter(|&&w| w == columns).count();
        if (consistent, columns) > (best.1, best.2) {
            best = (delimiter, consistent, columns);
        }
    }
    best.0
}

/// Valor más frecuente; en empate, el mayor.
fn most_common(values: &[usize]) -> Option<usize> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted
        .chunk_by(|a, b| a == b)
        .map(|run| (run.len(), run[0]))
        .max()
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semicolon_csv_with_comma_in_header_is_detected() {
        assert_eq!(
            detect_delimiter("Nombre;Ciudad, País\nAna;Madrid\nLuis;Lima, Perú\n"),
            b';'
        );
    }

    #[test]
    fn comma_csv_and_plain_text_keep_comma() {
        assert_eq!(detect_delimiter("a,b,c\n1,2,3\n"), b',');
        assert_eq!(detect_delimiter("una linea sin separadores\n"), b',');
        assert_eq!(detect_delimiter(""), b',');
    }

    #[test]
    fn decimal_commas_in_semicolon_csv_keep_semicolon() {
        assert_eq!(detect_delimiter("Precio;Cantidad\n1,5;2\n2,25;3\n"), b';');
    }
}
