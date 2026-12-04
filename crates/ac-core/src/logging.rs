//! Logging a archivo con rotación diaria y retención limitada, más panic hook que registra el fallo.

use std::path::Path;

use anyhow::Result;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

/// Días de logs que se conservan.
pub const RETENTION_FILES: usize = 7;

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
    let filter = EnvFilter::try_from_env("AC_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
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

/// Devuelve las últimas `max_lines` líneas de los logs más recientes (para "Copiar diagnóstico").
pub fn tail_recent(logs_dir: &Path, max_lines: usize) -> String {
    let mut files: Vec<_> = std::fs::read_dir(logs_dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .collect();
    files.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
    let mut lines: Vec<String> = Vec::new();
    for f in files.iter().rev() {
        let Ok(text) = std::fs::read_to_string(f.path()) else {
            continue;
        };
        let mut chunk: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        chunk.append(&mut lines);
        lines = chunk;
        if lines.len() >= max_lines {
            break;
        }
    }
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}
