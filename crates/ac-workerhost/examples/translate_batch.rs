//! Prueba manual de extremo a extremo: lanza `ac-worker --role mt` bajo el supervisor y traduce un lote.
//!
//! ```text
//! cargo run -p ac-workerhost --example translate_batch -- <ac-worker.exe> <resources> [es en] [--hold]
//! ```
//! Con `--hold`, tras traducir imprime los PID y espera (para comprobar el Job Object matando este proceso).

use std::time::{Duration, Instant};

use ac_workerhost::{Role, WorkerHandle, WorkerSpec};
use serde_json::json;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let hold = args.iter().any(|a| a == "--hold");
    let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    if pos.len() < 2 {
        eprintln!("uso: translate_batch <ac-worker.exe> <resources> [src tgt] [--hold]");
        std::process::exit(2);
    }
    let (src, tgt) = (
        pos.get(2).map_or("es", |s| s.as_str()),
        pos.get(3).map_or("en", |s| s.as_str()),
    );
    let mut spec = WorkerSpec::new(pos[0], Role::Mt, pos[1]);
    spec.request_timeout = Duration::from_secs(120);
    let h = WorkerHandle::new(spec);

    let t = Instant::now();
    let pong = h.ping().await.expect("ping");
    println!("ping ({} ms): {pong}", t.elapsed().as_millis());
    println!(
        "pid={:?} in_job_object={:?} status={:?}",
        h.pid(),
        h.in_job_object(),
        h.status()
    );

    let segments = [
        "Hola, ¿cómo estás?",
        "El buque atracó en el puerto de Cartagena esta mañana.\n\nLa carga se descargará mañana.",
        "",
        "Por favor, envíe el conocimiento de embarque antes del viernes.",
        "Gracias por su ayuda.",
    ];
    for round in 1..=2 {
        let t = Instant::now();
        let r = h
            .request(json!({"cmd": "translate_batch", "segments": segments, "src": src, "tgt": tgt}))
            .await
            .expect("translate_batch");
        println!(
            "ronda {round}: {} ms total (worker {} ms)",
            t.elapsed().as_millis(),
            r["ms"]
        );
        for (s, o) in segments.iter().zip(r["translations"].as_array().expect("translations")) {
            println!("  {s:?}\n    -> {o}");
        }
    }
    println!("ping: {}", h.ping().await.expect("ping")["mt_models"]);

    if hold {
        println!("HOLD host_pid={} worker_pid={:?}", std::process::id(), h.pid());
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
    h.shutdown().await;
    println!("status final: {:?}", h.status());
}
