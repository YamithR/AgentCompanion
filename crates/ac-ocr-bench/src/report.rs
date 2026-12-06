//! Resultados por ítem, resumen agregado (general y por idioma), CSV, JSON y tabla de consola.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::metrics::{Stats, stats};

#[derive(Debug, Clone)]
pub struct Row {
    pub index: usize,
    pub id: String,
    pub language: String,
    pub source: String,
    pub ref_chars: usize,
    pub hyp_chars: usize,
    pub cer: Option<f64>,
    pub wer: Option<f64>,
    pub ms: f64,
    pub error: Option<String>,
}

/// Agregado de un grupo de filas (general o un idioma).
#[derive(Debug, Clone)]
pub struct Group {
    pub name: String,
    pub ok: usize,
    pub failed: usize,
    pub cer: Option<Stats>,
    pub wer: Option<Stats>,
    pub ms: Option<Stats>,
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub engine: String,
    pub overall: Group,
    pub by_language: Vec<Group>,
    /// Media de tiempo por página sin la primera (que incluye la carga del modelo).
    pub ms_mean_excluding_first: Option<f64>,
}

fn group(name: &str, rows: &[&Row]) -> Group {
    let ok: Vec<&Row> = rows.iter().copied().filter(|r| r.error.is_none()).collect();
    let cers: Vec<f64> = ok.iter().filter_map(|r| r.cer).collect();
    let wers: Vec<f64> = ok.iter().filter_map(|r| r.wer).collect();
    let ms: Vec<f64> = ok.iter().map(|r| r.ms).collect();
    Group {
        name: name.to_string(),
        ok: ok.len(),
        failed: rows.len() - ok.len(),
        cer: stats(&cers),
        wer: stats(&wers),
        ms: stats(&ms),
    }
}

pub fn summarize(engine: &str, rows: &[Row]) -> Summary {
    let all: Vec<&Row> = rows.iter().collect();
    let mut langs: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for r in rows {
        langs.entry(r.language.as_str()).or_default().push(r);
    }
    let by_language = langs.iter().map(|(l, rs)| group(l, rs)).collect();
    let warm: Vec<f64> = rows
        .iter()
        .filter(|r| r.index > 0 && r.error.is_none())
        .map(|r| r.ms)
        .collect();
    let ms_mean_excluding_first = stats(&warm).map(|s| s.mean);
    Summary {
        engine: engine.to_string(),
        overall: group("ALL", &all),
        by_language,
        ms_mean_excluding_first,
    }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn opt(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.6}")).unwrap_or_default()
}

pub fn to_csv(rows: &[Row]) -> String {
    let mut s = String::from("index,id,language,source,ref_chars,hyp_chars,cer,wer,ms,error\n");
    for r in rows {
        let _ = writeln!(
            s,
            "{},{},{},{},{},{},{},{},{:.1},{}",
            r.index,
            csv_field(&r.id),
            csv_field(&r.language),
            csv_field(&r.source),
            r.ref_chars,
            r.hyp_chars,
            opt(r.cer),
            opt(r.wer),
            r.ms,
            csv_field(r.error.as_deref().unwrap_or("")),
        );
    }
    s
}

fn stats_json(s: Option<Stats>) -> Value {
    match s {
        Some(s) => json!({"n": s.n, "mean": s.mean, "median": s.median, "p90": s.p90}),
        None => Value::Null,
    }
}

fn group_json(g: &Group) -> Value {
    json!({
        "items_ok": g.ok,
        "items_failed": g.failed,
        "cer": stats_json(g.cer),
        "wer": stats_json(g.wer),
        "ms_per_page": stats_json(g.ms),
    })
}

pub fn to_json(s: &Summary) -> Value {
    let mut langs = serde_json::Map::new();
    for g in &s.by_language {
        langs.insert(g.name.clone(), group_json(g));
    }
    json!({
        "engine": s.engine,
        "overall": group_json(&s.overall),
        "by_language": Value::Object(langs),
        "ms_mean_excluding_first": s.ms_mean_excluding_first,
        "metric_notes": "CER = Levenshtein(caracteres) / caracteres de referencia; WER = Levenshtein(palabras) / palabras de referencia; texto normalizado (espacios colapsados, sin cambiar mayúsculas ni puntuación).",
    })
}

/// Escribe `results.csv`, `summary.json` y `hyp/<id>.txt` (hipótesis del OCR) en `out`.
pub fn write_all(out: &Path, rows: &[Row], summary: &Summary, hyps: &[(String, String)]) -> Result<()> {
    std::fs::create_dir_all(out.join("hyp"))?;
    std::fs::write(out.join("results.csv"), to_csv(rows)).context("results.csv")?;
    let json = serde_json::to_string_pretty(&to_json(summary))?;
    std::fs::write(out.join("summary.json"), json + "\n").context("summary.json")?;
    for (name, text) in hyps {
        std::fs::write(out.join("hyp").join(format!("{name}.txt")), text).with_context(|| format!("hyp/{name}.txt"))?;
    }
    Ok(())
}

fn pct(v: Option<f64>) -> String {
    v.map(|x| format!("{:.2}%", x * 100.0)).unwrap_or_else(|| "-".into())
}

/// Tabla de consola: una fila por ítem y luego el resumen general y por idioma.
pub fn table(rows: &[Row], summary: &Summary) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{:<22} {:<5} {:>9} {:>9} {:>9}  estado",
        "id", "lang", "CER", "WER", "ms"
    );
    for r in rows {
        let status = r.error.as_deref().unwrap_or("ok");
        let _ = writeln!(
            s,
            "{:<22} {:<5} {:>9} {:>9} {:>9.0}  {}",
            truncate(&r.id, 22),
            truncate(&r.language, 5),
            pct(r.cer),
            pct(r.wer),
            r.ms,
            truncate(status, 60)
        );
    }
    let line = |g: &Group| {
        let c = g.cer;
        let w = g.wer;
        format!(
            "{:<22} {:<5} CER media {} mediana {} p90 {} | WER media {} | ok {} fallidos {}",
            truncate(&g.name, 22),
            "",
            pct(c.map(|s| s.mean)),
            pct(c.map(|s| s.median)),
            pct(c.map(|s| s.p90)),
            pct(w.map(|s| s.mean)),
            g.ok,
            g.failed
        )
    };
    let _ = writeln!(s, "\nMotor: {}", summary.engine);
    let _ = writeln!(s, "{}", line(&summary.overall));
    for g in &summary.by_language {
        let _ = writeln!(s, "{}", line(g));
    }
    if let Some(ms) = summary.ms_mean_excluding_first {
        let _ = writeln!(s, "Tiempo medio por página (sin la primera): {ms:.0} ms");
    }
    s
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: usize, lang: &str, cer: Option<f64>, ms: f64, err: Option<&str>) -> Row {
        Row {
            index,
            id: format!("p{index}"),
            language: lang.into(),
            source: "x.png".into(),
            ref_chars: 10,
            hyp_chars: 10,
            cer,
            wer: cer,
            ms,
            error: err.map(str::to_owned),
        }
    }

    #[test]
    fn csv_quotes_fields_with_commas_and_quotes() {
        let mut r = row(0, "es", Some(0.5), 12.0, Some("falta, \"x\""));
        r.id = "a,b".into();
        let csv = to_csv(&[r]);
        let line = csv.lines().nth(1).unwrap();
        assert!(line.starts_with("0,\"a,b\",es,x.png,10,10,0.500000,0.500000,12.0,"));
        assert!(line.ends_with("\"falta, \"\"x\"\"\""));
    }

    #[test]
    fn summary_excludes_failed_rows_and_first_item_timing() {
        let rows = vec![
            row(0, "es", Some(0.9), 5000.0, None),
            row(1, "es", Some(0.1), 1000.0, None),
            row(2, "en", None, 0.0, Some("falla")),
            row(3, "en", Some(0.3), 3000.0, None),
        ];
        let s = summarize("paddle", &rows);
        assert_eq!(s.overall.ok, 3);
        assert_eq!(s.overall.failed, 1);
        assert_eq!(s.by_language.len(), 2);
        assert_eq!(s.by_language[0].name, "en");
        assert!((s.overall.cer.unwrap().mean - 0.433333).abs() < 1e-5);
        assert_eq!(s.ms_mean_excluding_first, Some(2000.0));
        let j = to_json(&s);
        assert_eq!(j["overall"]["items_failed"], 1);
        assert_eq!(j["engine"], "paddle");
    }

    #[test]
    fn table_has_one_line_per_item_plus_summary() {
        let rows = vec![row(0, "es", Some(0.01), 900.0, None)];
        let s = summarize("paddle", &rows);
        let t = table(&rows, &s);
        assert!(t.contains("1.00%"));
        assert!(t.contains("Motor: paddle"));
    }
}
