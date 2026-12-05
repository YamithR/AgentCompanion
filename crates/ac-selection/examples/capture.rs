//! Prueba manual: espera unos segundos (para que pongas el foco en otra app con texto seleccionado)
//! y captura la selección.
//!
//! ```text
//! cargo run -p ac-selection --example capture              # UIA con caída al portapapeles
//! cargo run -p ac-selection --example capture -- --clipboard   # solo portapapeles
//! cargo run -p ac-selection --example capture -- --uia-only    # solo UIA
//! cargo run -p ac-selection --example capture -- --delay 1     # segundos de espera (3 por defecto)
//! ```
//!
//! Con `RUST_LOG=ac_selection=debug` muestra trazas en stderr.
//!
//! Imprime una línea JSON: `{"ok": {...}, "ms": N, "rect": {...}}` o `{"err": {...}, "ms": N}`.

use std::time::{Duration, Instant};

use ac_selection::{CaptureOptions, capture_selection, foreground_process_name, foreground_window_rect};

fn main() {
    // Trazas de diagnóstico con `RUST_LOG=ac_selection=debug`.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = CaptureOptions::default();
    let mut delay = 3u64;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--clipboard" => opts.skip_uia = true,
            "--uia-only" => opts.allow_clipboard_fallback = false,
            "--delay" => {
                i += 1;
                delay = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(delay);
            }
            other => {
                eprintln!("argumento desconocido: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    eprintln!("capturando en {delay} s: pon el foco en la ventana con texto seleccionado…");
    std::thread::sleep(Duration::from_secs(delay));

    let foreground = foreground_process_name();
    let rect = foreground_window_rect();
    let start = Instant::now();
    let result = capture_selection(&opts);
    let ms = start.elapsed().as_millis();
    let rect = serde_json::to_value(rect).unwrap_or_default();
    let line = match result {
        Ok(c) => serde_json::json!({ "ok": c, "ms": ms, "rect": rect, "foreground": foreground }),
        Err(e) => serde_json::json!({ "err": e, "ms": ms, "rect": rect, "foreground": foreground }),
    };
    println!("{line}");
}
