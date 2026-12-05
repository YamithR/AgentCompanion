//! Pruebas contra el `ac-worker` real. Se omiten (sin fallar) si no está compilado o faltan modelos.
//!
//! Búsqueda del exe: `AC_WORKER_EXE`; si no, `target/{debug,release}/ac-worker.exe` del workspace.
//! La traducción usa el sidecar con `mt-ct2` (`cargo xtask build-worker`, o `AC_WORKER_MT_EXE`) y
//! `vendor/models/mt/es-en` (o `AC_WORKER_RESOURCES`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ac_workerhost::{Role, WorkerError, WorkerHandle, WorkerSpec, WorkerStatus};
use serde_json::json;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn first_file(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|p| p.is_file())
}

fn worker_exe() -> Option<PathBuf> {
    let env = std::env::var_os("AC_WORKER_EXE").map(PathBuf::from);
    let r = root();
    first_file(env.into_iter().chain([
        r.join("target/debug/ac-worker.exe"),
        r.join("target/release/ac-worker.exe"),
        r.join("target/worker/debug/ac-worker.exe"),
        r.join("target/worker/release/ac-worker.exe"),
    ]))
}

fn mt_exe() -> Option<PathBuf> {
    let env = std::env::var_os("AC_WORKER_MT_EXE").map(PathBuf::from);
    first_file(
        env.into_iter()
            .chain([root().join("apps/desktop/src-tauri/binaries/ac-worker-x86_64-pc-windows-msvc.exe")]),
    )
}

fn resources() -> PathBuf {
    std::env::var_os("AC_WORKER_RESOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::path::absolute(root().join("vendor")).unwrap())
}

fn debug_spec(exe: PathBuf, role: Role) -> WorkerSpec {
    let mut s = WorkerSpec::new(exe, role, resources());
    s.env
        .push((OsString::from("AC_WORKER_DEBUG_CMDS"), OsString::from("1")));
    s.request_timeout = Duration::from_secs(30);
    s
}

macro_rules! skip_unless {
    ($opt:expr, $what:literal) => {
        match $opt {
            Some(v) => v,
            None => {
                eprintln!("OMITIDA: {} no disponible", $what);
                return;
            }
        }
    };
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_worker_ping_unknown_crash_timeout() {
    let exe = skip_unless!(worker_exe(), "ac-worker.exe (cargo build -p ac-worker)");
    eprintln!("usando {}", exe.display());
    let h = WorkerHandle::new(debug_spec(exe, Role::Ocr));

    let pong = h.ping().await.unwrap();
    assert_eq!(pong["pong"], json!(true));
    assert_eq!(pong["role"], json!("ocr"));
    assert!(pong["mt_models"].is_object(), "{pong}");
    assert_eq!(h.status(), WorkerStatus::Ready);
    #[cfg(windows)]
    assert_eq!(h.in_job_object(), Some(true));
    let pid1 = h.pid().unwrap();

    let e = h.request(json!({"cmd": "no_such_cmd"})).await.unwrap_err();
    assert_eq!(e.remote_code(), Some("unknown_cmd"), "{e:?}");

    // Caída → Crashed y relanzamiento automático.
    assert_eq!(
        h.request(json!({"cmd": "debug_exit", "code": 9})).await.unwrap_err(),
        WorkerError::Crashed
    );
    assert_eq!(h.ping().await.unwrap()["pong"], json!(true));
    let pid2 = h.pid().unwrap();
    assert_ne!(pid1, pid2);

    // Timeout → se mata y la siguiente petición va a un proceso nuevo.
    let e = h
        .request_with_timeout(json!({"cmd": "debug_sleep", "ms": 20_000}), Duration::from_millis(500))
        .await
        .unwrap_err();
    assert_eq!(e, WorkerError::Timeout);
    assert_eq!(h.ping().await.unwrap()["pong"], json!(true));
    assert_ne!(h.pid().unwrap(), pid2);

    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_worker_debug_cmds_hidden_without_env() {
    let exe = skip_unless!(worker_exe(), "ac-worker.exe (cargo build -p ac-worker)");
    let h = WorkerHandle::new(WorkerSpec::new(exe, Role::Mt, resources()));
    let e = h.request(json!({"cmd": "debug_exit"})).await.unwrap_err();
    assert_eq!(e.remote_code(), Some("unknown_cmd"));
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_worker_translate_batch_es_en() {
    let exe = skip_unless!(mt_exe(), "sidecar con mt-ct2 (cargo xtask build-worker)");
    let model = resources().join("models/mt/es-en");
    if !model.join("model.bin").is_file() {
        eprintln!("OMITIDA: falta el modelo {}", model.display());
        return;
    }
    let mut spec = WorkerSpec::new(exe, Role::Mt, resources());
    spec.request_timeout = Duration::from_secs(120);
    let h = WorkerHandle::new(spec);
    let pong = h.ping().await.unwrap();
    if pong["mt_available"] != json!(true) {
        eprintln!("OMITIDA: el sidecar no incluye mt-ct2: {pong}");
        return;
    }
    if !pong["mt_models"].is_object() {
        eprintln!("OMITIDA: sidecar desactualizado (sin translate_batch); ejecutar `cargo xtask build-worker`");
        return;
    }
    assert_eq!(pong["mt_models"]["es-en"]["installed"], json!(true));
    assert_eq!(pong["mt_models"]["es-en"]["loaded"], json!(false));

    let segments = [
        "Hola, ¿cómo estás?",
        "El barco llegó al puerto.\n\nLa carga está lista.",
        "",
        "Gracias.",
    ];
    let r = h
        .request(json!({"cmd": "translate_batch", "segments": segments, "src": "es", "tgt": "en"}))
        .await
        .unwrap();
    let out: Vec<String> = serde_json::from_value(r["translations"].clone()).unwrap();
    eprintln!("traducciones: {out:?} ({} ms)", r["ms"]);
    assert_eq!(out.len(), segments.len());
    assert!(out[0].to_lowercase().contains("how are you"), "{out:?}");
    assert_eq!(out[1].split('\n').count(), 3, "conserva las líneas: {out:?}");
    assert_eq!(out[1].split('\n').nth(1), Some(""));
    assert_eq!(out[2], "");
    assert!(out[3].to_lowercase().contains("thank"), "{out:?}");

    let pong = h.ping().await.unwrap();
    assert_eq!(pong["mt_models"]["es-en"]["loaded"], json!(true));

    let e = h
        .request(json!({"cmd": "translate_batch", "segments": ["a"], "src": "es", "tgt": "fr"}))
        .await
        .unwrap_err();
    assert_eq!(e.remote_code(), Some("unsupported_pair"));
    h.shutdown().await;
}
