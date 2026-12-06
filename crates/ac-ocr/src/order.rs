//! Orden de lectura de las líneas de una página.
//!
//! Corrige el orden desordenado del OCR en bruto. Pasos:
//! 1. Se busca un hueco vertical (gutter) que no cruza ninguna línea. Si hay exactamente uno, con al menos
//!    [`MIN_COLUMN_LINES`] líneas a cada lado, ancho ≥ 2 × altura mediana de línea y las dos columnas ocupando
//!    el mismo tramo vertical (ver `columns_span_together`), la página tiene dos columnas: se lee la izquierda
//!    entera y después la derecha. Con cero o con más de un hueco se lee como una sola columna (es el caso de
//!    las tablas, que se leen fila a fila).
//! 2. Dentro de cada bloque, las líneas se agrupan en filas: una línea entra en la fila si la distancia entre
//!    su centro vertical y el centro medio de la fila es ≤ la mitad de la altura mediana de línea.
//! 3. Filas de arriba abajo; dentro de cada fila, de izquierda a derecha.
//!
//! Límite conocido: una página de dos columnas con un título a todo el ancho no tiene hueco limpio y se lee
//! fila a fila.

use crate::types::{OcrLine, Rect};

/// Mínimo de líneas a cada lado de un hueco para considerarlo una columna.
pub const MIN_COLUMN_LINES: usize = 5;

/// Devuelve los índices de `lines` en orden de lectura.
pub fn reading_order(lines: &[OcrLine]) -> Vec<usize> {
    if lines.is_empty() {
        return Vec::new();
    }
    let tol = 0.5 * median_height(lines).max(1.0);
    let gutter_min = 2.0 * median_height(lines);
    let all: Vec<usize> = (0..lines.len()).collect();

    if let Some(split) = single_column_split(lines, gutter_min) {
        let (left, right): (Vec<usize>, Vec<usize>) = all.iter().partition(|&&i| lines[i].bbox.right() <= split);
        let mut order = rows_in_order(lines, &left, tol);
        order.extend(rows_in_order(lines, &right, tol));
        return order;
    }
    rows_in_order(lines, &all, tol)
}

/// Texto de la página en orden de lectura, una línea por cada línea reconocida.
pub fn ordered_texts(lines: &[OcrLine]) -> Vec<&str> {
    reading_order(lines)
        .into_iter()
        .map(|i| lines[i].text.as_str())
        .collect()
}

fn median_height(lines: &[OcrLine]) -> f32 {
    let mut hs: Vec<f32> = lines.iter().map(|l| l.bbox.h).filter(|h| h.is_finite()).collect();
    if hs.is_empty() {
        return 0.0;
    }
    hs.sort_by(|a, b| a.total_cmp(b));
    let n = hs.len();
    if n % 2 == 1 {
        hs[n / 2]
    } else {
        (hs[n / 2 - 1] + hs[n / 2]) / 2.0
    }
}

/// Huecos horizontales entre el conjunto de líneas. Devuelve la posición de corte del único hueco que
/// cumple el ancho mínimo y deja al menos [`MIN_COLUMN_LINES`] líneas a cada lado; `None` si hay otro número
/// de huecos o el único no cumple el criterio.
fn single_column_split(lines: &[OcrLine], gutter_min: f32) -> Option<f32> {
    let mut spans: Vec<(f32, f32)> = lines.iter().map(|l| (l.bbox.x, l.bbox.right())).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut gaps: Vec<(f32, f32)> = Vec::new(); // (inicio del hueco, fin del hueco)
    let mut reach = spans[0].1;
    for &(x0, x1) in &spans[1..] {
        if x0 > reach {
            gaps.push((reach, x0));
        }
        reach = reach.max(x1);
    }

    let wide: Vec<(f32, f32)> = gaps.into_iter().filter(|(a, b)| b - a >= gutter_min).collect();
    if wide.len() != 1 {
        return None;
    }
    let (start, end) = wide[0];
    let split = (start + end) / 2.0;
    let left = lines.iter().filter(|l| l.bbox.right() <= split).count();
    let right = lines.len() - left;
    if left < MIN_COLUMN_LINES || right < MIN_COLUMN_LINES {
        return None;
    }
    columns_span_together(lines, split).then_some(split)
}

/// Comprueba que las dos columnas que separa `split` ocupan el mismo tramo vertical. Un bloque a la derecha
/// que solo ocupa la parte alta de la página (una dirección, un sello) no es una columna: se rechaza si
/// (a) los dos tramos se solapan menos de la mitad del tramo más corto, o (b) el tramo más corto mide
/// menos de la mitad del más largo.
fn columns_span_together(lines: &[OcrLine], split: f32) -> bool {
    let mut left = (f32::INFINITY, f32::NEG_INFINITY);
    let mut right = (f32::INFINITY, f32::NEG_INFINITY);
    for l in lines {
        let g = if l.bbox.right() <= split { &mut left } else { &mut right };
        g.0 = g.0.min(l.bbox.y);
        g.1 = g.1.max(l.bbox.y + l.bbox.h);
    }
    let span_l = left.1 - left.0;
    let span_r = right.1 - right.0;
    let shorter = span_l.min(span_r);
    let longer = span_l.max(span_r);
    let overlap = left.1.min(right.1) - left.0.max(right.0);
    shorter > 0.0 && overlap >= 0.5 * shorter && shorter >= 0.5 * longer
}

/// Agrupa `idx` en filas y devuelve los índices fila a fila.
fn rows_in_order(lines: &[OcrLine], idx: &[usize], tol: f32) -> Vec<usize> {
    let mut sorted = idx.to_vec();
    sorted.sort_by(|&a, &b| bbox(lines, a).center_y().total_cmp(&bbox(lines, b).center_y()));

    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut sums: Vec<f32> = Vec::new();
    for i in sorted {
        let cy = bbox(lines, i).center_y();
        let joins = match (rows.last(), sums.last()) {
            (Some(row), Some(sum)) => (cy - sum / row.len() as f32).abs() <= tol,
            _ => false,
        };
        if joins {
            if let (Some(row), Some(sum)) = (rows.last_mut(), sums.last_mut()) {
                row.push(i);
                *sum += cy;
            }
        } else {
            rows.push(vec![i]);
            sums.push(cy);
        }
    }

    let mut order = Vec::with_capacity(idx.len());
    for mut row in rows {
        row.sort_by(|&a, &b| bbox(lines, a).x.total_cmp(&bbox(lines, b).x));
        order.extend(row);
    }
    order
}

fn bbox(lines: &[OcrLine], i: usize) -> Rect {
    lines[i].bbox
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32, w: f32, h: f32) -> OcrLine {
        OcrLine {
            text: text.to_owned(),
            bbox: Rect { x, y, w, h },
            confidence: 0.9,
        }
    }

    /// Permutación determinista para desordenar la entrada.
    fn shuffled<T: Clone>(v: &[T]) -> Vec<T> {
        let n = v.len();
        (0..n).map(|i| v[(i * 7 + 3) % n].clone()).collect()
    }

    fn texts(lines: &[OcrLine]) -> Vec<String> {
        reading_order(lines)
            .into_iter()
            .map(|i| lines[i].text.clone())
            .collect()
    }

    #[test]
    fn empty_input_gives_empty_order() {
        assert!(reading_order(&[]).is_empty());
    }

    #[test]
    fn single_column_is_read_top_to_bottom() {
        let base: Vec<OcrLine> = (0..8)
            .map(|i| line(&format!("l{i}"), 40.0, 30.0 * i as f32, 300.0, 20.0))
            .collect();
        let input = shuffled(&base);
        let expected: Vec<String> = (0..8).map(|i| format!("l{i}")).collect();
        assert_eq!(texts(&input), expected);
    }

    #[test]
    fn two_columns_read_left_then_right() {
        // Columna izquierda: x 20..240. Gutter de 80 px. Columna derecha: x 320..540, desplazada 7 px en vertical.
        let mut lines = Vec::new();
        for i in 0..6 {
            lines.push(line(&format!("L{i}"), 20.0, 30.0 * i as f32, 220.0, 20.0));
        }
        for i in 0..6 {
            lines.push(line(&format!("R{i}"), 320.0, 30.0 * i as f32 + 7.0, 220.0, 20.0));
        }
        let input = shuffled(&lines);
        let expected: Vec<String> = (0..6)
            .map(|i| format!("L{i}"))
            .chain((0..6).map(|i| format!("R{i}")))
            .collect();
        assert_eq!(texts(&input), expected);
    }

    #[test]
    fn two_columns_need_enough_lines_on_each_side() {
        // Hueco claro, pero la derecha solo tiene 3 líneas: se lee como una sola columna.
        let mut lines = Vec::new();
        for i in 0..6 {
            lines.push(line(&format!("L{i}"), 20.0, 30.0 * i as f32, 220.0, 20.0));
        }
        for i in 0..3 {
            lines.push(line(&format!("R{i}"), 320.0, 30.0 * i as f32, 220.0, 20.0));
        }
        let got = texts(&lines);
        assert_eq!(got[0], "L0");
        assert_eq!(got[1], "R0");
    }

    #[test]
    fn table_grid_is_read_row_by_row() {
        // 3 columnas x 4 filas: dos huecos, así que se lee por filas.
        let mut lines = Vec::new();
        for r in 0..4 {
            for c in 0..3 {
                lines.push(line(
                    &format!("r{r}c{c}"),
                    20.0 + 220.0 * c as f32,
                    40.0 * r as f32,
                    150.0,
                    20.0,
                ));
            }
        }
        let input = shuffled(&lines);
        let expected: Vec<String> = (0..4).flat_map(|r| (0..3).map(move |c| format!("r{r}c{c}"))).collect();
        assert_eq!(texts(&input), expected);
    }

    #[test]
    fn skewed_lines_stay_in_their_row() {
        // Página ligeramente girada: cada fila sube o baja hasta 6 px de izquierda a derecha.
        // La altura mediana es 20 px, así que la tolerancia es 10 px y las piezas de una fila siguen juntas.
        let mut lines = Vec::new();
        for r in 0..4 {
            for (k, x) in [20.0_f32, 130.0, 240.0].iter().enumerate() {
                let drift = 3.0 * k as f32;
                lines.push(line(&format!("r{r}p{k}"), *x, 50.0 * r as f32 + drift, 90.0, 20.0));
            }
        }
        let input = shuffled(&lines);
        let expected: Vec<String> = (0..4).flat_map(|r| (0..3).map(move |k| format!("r{r}p{k}"))).collect();
        assert_eq!(texts(&input), expected);
    }

    #[test]
    fn top_right_block_is_not_a_column() {
        // Bloque de dirección de 6 líneas arriba a la derecha (y 0..120) y cuerpo de 20 líneas a la izquierda
        // (y 0..610). Hay un hueco de 40 px = 2 × altura mediana, pero el bloque ocupa solo ~20 % del tramo
        // vertical del cuerpo: no es una columna, así que el cuerpo no debe leerse entero antes que la dirección.
        let mut lines = Vec::new();
        for i in 0..20 {
            lines.push(line(&format!("B{i}"), 40.0, 30.0 * i as f32, 300.0, 20.0));
        }
        for i in 0..6 {
            lines.push(line(&format!("A{i}"), 380.0, 20.0 * i as f32, 180.0, 20.0));
        }
        let got = texts(&shuffled(&lines));
        let pos_b10 = got.iter().position(|t| t == "B10").unwrap();
        for i in 0..6 {
            let pos_a = got.iter().position(|t| *t == format!("A{i}")).unwrap();
            assert!(pos_a < pos_b10, "A{i} debe aparecer antes de B10: {got:?}");
        }
        let body: Vec<String> = got.iter().filter(|t| t.starts_with('B')).cloned().collect();
        let expected_body: Vec<String> = (0..20).map(|i| format!("B{i}")).collect();
        assert_eq!(body, expected_body);
    }

    #[test]
    fn two_full_height_columns_still_split() {
        // Dos columnas de igual altura (20 líneas cada una): el criterio vertical las acepta.
        let mut lines = Vec::new();
        for i in 0..20 {
            lines.push(line(&format!("L{i}"), 40.0, 30.0 * i as f32, 300.0, 20.0));
            lines.push(line(&format!("R{i}"), 380.0, 30.0 * i as f32, 300.0, 20.0));
        }
        let got = texts(&shuffled(&lines));
        assert_eq!(got[0], "L0");
        assert_eq!(got[19], "L19");
        assert_eq!(got[20], "R0");
    }

    #[test]
    fn median_height_ignores_one_huge_box() {
        // Una caja gigante no debe disparar la tolerancia: la mediana sigue siendo 20.
        let mut lines: Vec<OcrLine> = (0..5)
            .map(|i| line(&format!("l{i}"), 20.0, 30.0 * i as f32, 200.0, 20.0))
            .collect();
        lines.push(line("grande", 20.0, 500.0, 200.0, 400.0));
        let got = texts(&lines);
        assert_eq!(got.last().map(String::as_str), Some("grande"));
        assert_eq!(got[0], "l0");
    }
}
