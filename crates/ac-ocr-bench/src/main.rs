//! ocr-bench: mide CER y WER del OCR sobre páginas con transcripción exacta.
//!
//! ```text
//! ocr-bench --manifest <file.json> --engine paddle|winocr --out <dir>
//!           [--worker <ac-worker.exe> --resources <dir>] [--dpi 300]
//! ocr-bench gen-fixtures [--out <dir>] [--font <ttf>]
//! ```

mod engine;
mod fixtures;
mod manifest;
mod metrics;
mod report;
#[cfg(windows)]
mod winocr;
mod worker;

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};

use crate::engine::Kind;
use crate::report::Row;

const USAGE: &str = "uso:
  ocr-bench --manifest <file.json> --engine paddle|winocr --out <dir>
            [--worker <ac-worker.exe> --resources <dir>] [--dpi 300]
  ocr-bench gen-fixtures [--out <dir>] [--font <ttf>]

  paddle  exige --worker y --resources (ac-worker --role ocr).
  winocr  usa Windows.Media.Ocr; con PDF necesita --worker y --resources para renderizar la página.
  Salida: results.csv, summary.json, hyp/<id>.txt y worker.log dentro de --out.";

/// Lee `--clave valor` pares y rechaza claves no permitidas.
pub fn main_flags(args: &[String], allowed: &[&str]) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let name = arg
            .strip_prefix("--")
            .with_context(|| format!("argumento inesperado '{arg}'\n\n{USAGE}"))?;
        if !allowed.contains(&name) {
            bail!("opción desconocida --{name}\n\n{USAGE}");
        }
        let value = it.next().with_context(|| format!("falta el valor de --{name}"))?;
        map.insert(name.to_string(), value.clone());
    }
    Ok(map)
}

fn required<'a>(flags: &'a HashMap<String, String>, key: &str) -> Result<&'a str> {
    flags
        .get(key)
        .map(String::as_str)
        .with_context(|| format!("falta --{key}\n\n{USAGE}"))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("gen-fixtures") => fixtures::run_cli(&args[1..]),
        Some(_) => run_bench(&main_flags(
            &args,
            &["manifest", "engine", "out", "worker", "resources", "dpi"],
        )?),
    }
}

fn run_bench(flags: &HashMap<String, String>) -> Result<()> {
    let manifest = PathBuf::from(required(flags, "manifest")?);
    let out = PathBuf::from(required(flags, "out")?);
    let kind = Kind::parse(required(flags, "engine")?)?;
    let dpi: f32 = match flags.get("dpi") {
        Some(d) => d.parse().context("--dpi debe ser un número")?,
        None => 300.0,
    };
    let worker = flags.get("worker").map(PathBuf::from);
    let resources = flags.get("resources").map(PathBuf::from);

    let items = manifest::load(&manifest)?;
    std::fs::create_dir_all(&out).with_context(|| format!("no se pudo crear {}", out.display()))?;
    let mut runner = engine::Runner::new(kind, worker.as_deref(), resources.as_deref(), dpi, &out)?;

    let mut rows = Vec::with_capacity(items.len());
    let mut hyps: Vec<(String, String)> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        eprint!("[{}/{}] {} ... ", index + 1, items.len(), item.id);
        let _ = std::io::stderr().flush();
        let t = Instant::now();
        let outcome = runner.recognize(index, item);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let row = match outcome {
            Ok(hyp) => match std::fs::read_to_string(&item.reference) {
                Ok(raw) => {
                    let reference = raw.trim_start_matches('\u{feff}').to_string();
                    let s = metrics::score(&reference, &hyp);
                    let error = s.cer().is_none().then(|| "referencia vacía".to_string());
                    let row = Row {
                        index,
                        id: item.id.clone(),
                        language: item.language.clone(),
                        source: source_label(&item.source),
                        ref_chars: s.ref_chars,
                        hyp_chars: s.hyp_chars,
                        cer: s.cer(),
                        wer: s.wer(),
                        ms,
                        error,
                    };
                    hyps.push((hyp_file_stem(index, &item.id), hyp));
                    row
                }
                Err(e) => failed_row(
                    index,
                    item,
                    ms,
                    format!("referencia ilegible {}: {e}", item.reference.display()),
                ),
            },
            Err(e) => failed_row(index, item, ms, format!("{e:#}")),
        };
        match &row.error {
            None => eprintln!("CER {:.2}% ({:.0} ms)", row.cer.unwrap_or(0.0) * 100.0, ms),
            Some(e) => eprintln!("ERROR {e}"),
        }
        rows.push(row);
    }

    let summary = report::summarize(kind.as_str(), &rows);
    report::write_all(&out, &rows, &summary, &hyps)?;
    print!("{}", report::table(&rows, &summary));
    println!("\nResultados en {}", out.display());
    Ok(())
}

fn failed_row(index: usize, item: &manifest::Item, ms: f64, error: String) -> Row {
    Row {
        index,
        id: item.id.clone(),
        language: item.language.clone(),
        source: source_label(&item.source),
        ref_chars: 0,
        hyp_chars: 0,
        cer: None,
        wer: None,
        ms,
        error: Some(error),
    }
}

/// Nombre base de `hyp/<nombre>.txt`: el índice del ítem (único) más el id saneado. El prefijo evita colisiones
/// entre ids que se sanean igual (`a/b` y `a_b`) y nombres reservados de Windows (`CON`, `NUL`, `COM1`...), que
/// no se pueden usar como nombre de fichero aunque tengan extensión.
fn hyp_file_stem(index: usize, id: &str) -> String {
    let safe: String = engine::sanitize(id).chars().take(80).collect();
    format!("{:04}_{safe}", index + 1)
}

fn source_label(s: &manifest::Source) -> String {
    match s {
        manifest::Source::Image(p) => p.display().to_string(),
        manifest::Source::Pdf { path, page0 } => format!("{}#p{}", path.display(), page0 + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::hyp_file_stem;

    #[test]
    fn ids_that_sanitize_alike_get_distinct_files() {
        assert_ne!(hyp_file_stem(0, "a/b"), hyp_file_stem(1, "a_b"));
        assert_eq!(hyp_file_stem(0, "a/b"), "0001_a_b");
    }

    #[test]
    fn reserved_device_names_are_not_used_as_is() {
        // Con el prefijo de índice el nombre nunca es un dispositivo reservado (CON, NUL, COM1...).
        for id in ["CON", "NUL", "COM1", "LPT9"] {
            let stem = hyp_file_stem(4, id);
            assert_eq!(stem, format!("0005_{id}"));
        }
    }
}
