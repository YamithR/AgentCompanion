//! Logging a archivo con rotación diaria y retención limitada, más panic hook que registra el fallo.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

/// Días de logs que se conservan.
pub const RETENTION_FILES: usize = 7;

/// Variable de entorno con directivas de filtro (`EnvFilter`), p. ej. `debug` o `info,ac_worker=trace`.
pub const LOG_ENV: &str = "AC_LOG";

/// Nivel por defecto cuando `AC_LOG` no está definida.
pub const DEFAULT_LEVEL: &str = "info";

/// Directivas que silencian el ruido de ONNX Runtime: `ort` reenvía sus propios logs a `tracing` bajo
/// el target `ort::logging` (en `info` registra cada inicializador eliminado y cada reserva de
/// BFCArena: miles de líneas por sesión). Se conserva `ort::load_dynamic` en `info` (ruta y versión de
/// la DLL cargada, útil en diagnósticos). Se añaden salvo que `AC_LOG` ya mencione `ort`.
pub const ORT_QUIET_DIRECTIVES: &str = "ort=warn,ort::load_dynamic=info";

/// Líneas de log de escritorio incluidas en "Copiar diagnóstico".
pub const DIAG_DESKTOP_LINES: usize = 200;
/// Líneas de log de los workers incluidas en "Copiar diagnóstico".
pub const DIAG_WORKER_LINES: usize = 40;

/// Bytes máximos leídos del final de cada archivo de log (acota memoria con logs inundados).
const TAIL_READ_BYTES: u64 = 1024 * 1024;
/// Caracteres máximos por línea en el diagnóstico.
const MAX_LINE_CHARS: usize = 1000;

/// Prefijo de archivo del proceso de escritorio.
pub const DESKTOP_PREFIX: &str = "desktop";
/// Prefijo común de los archivos de los workers (`worker-ocr`, `worker-mt`, `worker-selftest`…).
pub const WORKER_PREFIX: &str = "worker";

/// Directivas efectivas de filtro a partir del valor de `AC_LOG` (si existe).
pub fn filter_directives(env: Option<&str>) -> String {
    let base = env.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_LEVEL);
    let mentions_ort = base.split(',').any(|d| {
        d.trim()
            .split(['=', '['])
            .next()
            .is_some_and(|t| t == "ort" || t.starts_with("ort::"))
    });
    if mentions_ort {
        base.to_string()
    } else {
        format!("{base},{ORT_QUIET_DIRECTIVES}")
    }
}

/// Inicializa tracing. `prefix` distingue procesos (`desktop`, `worker-ocr`…).
/// Mantener vivo el `WorkerGuard` devuelto mientras dure el proceso.
pub fn init(logs_dir: &Path, prefix: &str) -> Result<WorkerGuard> {
    std::fs::create_dir_all(logs_dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(prefix)
        .filename_suffix("log")
        .max_log_files(RETENTION_FILES)
        .build(logs_dir)?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let env = std::env::var(LOG_ENV).ok();
    let directives = filter_directives(env.as_deref());
    let filter = EnvFilter::try_new(&directives).unwrap_or_else(|e| {
        eprintln!("{LOG_ENV} inválida ({e}); se usa '{DEFAULT_LEVEL}'");
        EnvFilter::new(filter_directives(None))
    });
    let file_layer = fmt::layer().with_writer(writer).with_ansi(false).with_target(true);
    let registry = tracing_subscriber::registry().with(filter).with(file_layer);
    // En debug también a stderr.
    if cfg!(debug_assertions) {
        let _ = registry.with(fmt::layer().with_writer(std::io::stderr)).try_init();
    } else {
        let _ = registry.try_init();
    }
    install_panic_hook();
    Ok(guard)
}

/// Registra los pánicos en el log (además del comportamiento por defecto).
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<sin mensaje>".into());
        tracing::error!(%location, "PANIC: {msg}");
        default(info);
    }));
}

/// Colas de log para "Copiar diagnóstico", separadas por proceso y en orden cronológico.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiagnosticsTail {
    /// Últimas líneas de `desktop.*.log` (a través de los días rotados).
    pub desktop: String,
    /// Últimas líneas de `worker-*.log` (todos los roles, intercaladas por marca de tiempo).
    pub worker: String,
}

/// Devuelve las últimas `desktop_lines` líneas del escritorio y las últimas `worker_lines` de los
/// workers, cada bloque en orden cronológico (para "Copiar diagnóstico").
pub fn tail_recent(logs_dir: &Path, desktop_lines: usize, worker_lines: usize) -> DiagnosticsTail {
    DiagnosticsTail {
        desktop: tail_matching(logs_dir, |p| p == DESKTOP_PREFIX, desktop_lines).join("\n"),
        worker: tail_matching(logs_dir, is_worker_prefix, worker_lines).join("\n"),
    }
}

fn is_worker_prefix(prefix: &str) -> bool {
    prefix == WORKER_PREFIX || prefix.starts_with("worker-")
}

/// Últimas `max_lines` líneas de los archivos `*.log` cuyo prefijo (parte del nombre antes de la
/// fecha de rotación) cumple `matches`. Los archivos de un mismo prefijo se ordenan por fecha; las
/// líneas de prefijos distintos se intercalan por su marca de tiempo inicial (las líneas sin marca,
/// p. ej. continuaciones, quedan pegadas a la anterior).
pub fn tail_matching(logs_dir: &Path, matches: impl Fn(&str) -> bool, max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    // prefijo -> [(fecha, ruta)]
    let mut groups: BTreeMap<String, Vec<(String, PathBuf)>> = BTreeMap::new();
    for entry in std::fs::read_dir(logs_dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some((prefix, date)) = split_log_name(&path) else {
            continue;
        };
        if matches(&prefix) && path.is_file() {
            groups.entry(prefix).or_default().push((date, path));
        }
    }
    // (clave de orden, línea)
    let mut all: Vec<(String, String)> = Vec::new();
    for files in groups.values_mut() {
        files.sort();
        let mut group: Vec<(String, String)> = Vec::new();
        for (date, path) in files.iter().rev() {
            let Some(text) = read_tail(path) else {
                continue;
            };
            let mut chunk = keyed_lines(&text, date);
            chunk.append(&mut group);
            group = chunk;
            if group.len() >= max_lines {
                break;
            }
        }
        let start = group.len().saturating_sub(max_lines);
        all.extend(group.drain(start..));
    }
    // Orden estable: conserva el orden dentro de cada archivo con claves iguales.
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let start = all.len().saturating_sub(max_lines);
    all.drain(start..).map(|(_, l)| l).collect()
}

/// `desktop.2026-12-04.log` -> (`desktop`, `2026-12-04`); `x.log` -> (`x`, ``).
fn split_log_name(path: &Path) -> Option<(String, String)> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".log")?;
    Some(match stem.rsplit_once('.') {
        Some((prefix, date)) => (prefix.to_string(), date.to_string()),
        None => (stem.to_string(), String::new()),
    })
}

/// Lee como mucho los últimos [`TAIL_READ_BYTES`] del archivo (descartando la primera línea parcial).
fn read_tail(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_READ_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        match text.find('\n') {
            Some(i) => {
                text.drain(..=i);
            }
            None => text.clear(),
        }
    }
    Some(text)
}

/// Asigna a cada línea su marca de tiempo inicial (RFC 3339 de `tracing`), o la de la línea anterior;
/// antes de la primera marca se usa la fecha del archivo (ordena antes que cualquier hora de ese día).
fn keyed_lines(text: &str, file_date: &str) -> Vec<(String, String)> {
    let mut key = file_date.to_string();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            if let Some(ts) = leading_timestamp(l) {
                key = ts.to_string();
            }
            (key.clone(), truncate_chars(l, MAX_LINE_CHARS))
        })
        .collect()
}

fn leading_timestamp(line: &str) -> Option<&str> {
    let token = line.split_whitespace().next()?;
    let b = token.as_bytes();
    let looks = b.len() >= 19
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':';
    looks.then_some(token)
}

fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, lines: &[&str]) {
        let mut s = lines.join("\n");
        s.push('\n');
        std::fs::write(dir.join(name), s).unwrap();
    }

    fn line(ts: &str, msg: &str) -> String {
        format!("2026-12-{ts}Z  INFO ac: {msg}")
    }

    #[test]
    fn filter_quiets_ort_by_default() {
        assert_eq!(filter_directives(None), "info,ort=warn,ort::load_dynamic=info");
        assert_eq!(filter_directives(Some("  ")), "info,ort=warn,ort::load_dynamic=info");
        assert_eq!(
            filter_directives(Some("debug")),
            "debug,ort=warn,ort::load_dynamic=info"
        );
        // Si el usuario pide ort explícitamente, se respeta.
        assert_eq!(filter_directives(Some("info,ort=debug")), "info,ort=debug");
        assert_eq!(filter_directives(Some("ort::logging=info")), "ort::logging=info");
        // `ortho` no es `ort`.
        assert_eq!(
            filter_directives(Some("ortho=debug")),
            "ortho=debug,ort=warn,ort::load_dynamic=info"
        );
        for d in [filter_directives(None), filter_directives(Some("debug"))] {
            assert!(EnvFilter::try_new(&d).is_ok(), "{d}");
        }
    }

    #[test]
    fn desktop_tail_is_chronological_across_rotated_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        // El archivo más nuevo se escribe primero (mtime no debe influir).
        write(
            d,
            "desktop.2026-12-04.log",
            &[
                &line("04T01:00:00.000000", "new-1"),
                &line("04T02:00:00.000000", "new-2"),
            ],
        );
        write(
            d,
            "desktop.2026-12-03.log",
            &[
                &line("03T22:00:00.000000", "old-1"),
                &line("03T23:00:00.000000", "old-2"),
            ],
        );
        let all = tail_matching(d, |p| p == DESKTOP_PREFIX, 10);
        let msgs: Vec<_> = all.iter().map(|l| l.rsplit(' ').next().unwrap()).collect();
        assert_eq!(msgs, ["old-1", "old-2", "new-1", "new-2"]);
        // Solo las últimas N, aunque crucen el límite de archivo.
        let last3 = tail_matching(d, |p| p == DESKTOP_PREFIX, 3);
        let msgs: Vec<_> = last3.iter().map(|l| l.rsplit(' ').next().unwrap()).collect();
        assert_eq!(msgs, ["old-2", "new-1", "new-2"]);
    }

    #[test]
    fn sections_are_filtered_by_prefix_and_worker_lines_interleave() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        write(d, "desktop.2026-12-04.log", &[&line("04T01:00:00.000000", "desk")]);
        write(
            d,
            "worker-ocr.2026-12-04.log",
            &[
                &line("04T00:00:01.000000", "ocr-1"),
                "  continuación ocr-1",
                &line("04T00:00:03.000000", "ocr-3"),
            ],
        );
        write(d, "worker-mt.2026-12-04.log", &[&line("04T00:00:02.000000", "mt-2")]);
        write(d, "workerish.2026-12-04.log", &[&line("04T00:00:05.000000", "other")]);
        write(d, "desktop-notes.txt", &["not a log"]);
        let t = tail_recent(d, 200, 40);
        assert_eq!(t.desktop, line("04T01:00:00.000000", "desk"));
        let w: Vec<_> = t.worker.lines().collect();
        assert_eq!(
            w,
            [
                line("04T00:00:01.000000", "ocr-1").as_str(),
                "  continuación ocr-1",
                line("04T00:00:02.000000", "mt-2").as_str(),
                line("04T00:00:03.000000", "ocr-3").as_str(),
            ]
        );
        assert!(!t.worker.contains("desk") && !t.desktop.contains("ocr"));
        let t = tail_recent(d, 0, 1);
        assert_eq!(t.desktop, "");
        assert_eq!(t.worker, line("04T00:00:03.000000", "ocr-3"));
    }

    #[test]
    fn missing_dir_and_long_lines_are_bounded() {
        let t = tail_recent(Path::new("Z:/no/existe/ac-logs"), 10, 10);
        assert_eq!(t, DiagnosticsTail::default());
        let dir = tempfile::tempdir().unwrap();
        let long = "é".repeat(MAX_LINE_CHARS + 50);
        write(dir.path(), "desktop.2026-12-04.log", &[&long]);
        let out = tail_matching(dir.path(), |p| p == DESKTOP_PREFIX, 5);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].chars().count(), MAX_LINE_CHARS + 1);
    }

    #[test]
    fn large_file_reads_only_the_tail() {
        let dir = tempfile::tempdir().unwrap();
        let n = 40_000; // ~2 MiB > TAIL_READ_BYTES
        let lines: Vec<String> = (0..n)
            .map(|i| line("04T00:00:00.000000", &format!("n{i:06}")))
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write(dir.path(), "worker-ocr.2026-12-04.log", &refs);
        let out = tail_matching(dir.path(), is_worker_prefix, 3);
        assert_eq!(out, lines[n - 3..].to_vec());
    }
}
