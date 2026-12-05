//! Pruebas del supervisor contra el worker falso (`tests/support/fake_worker.rs`).

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ac_workerhost::{DisabledReason, Role, WorkerError, WorkerHandle, WorkerSpec, WorkerStatus};
use serde_json::{Value, json};

fn fake_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ac-fake-worker"))
}

fn spec() -> WorkerSpec {
    let mut s = WorkerSpec::new(fake_exe(), Role::Mt, std::env::temp_dir().join("ac-workerhost-res"));
    s.request_timeout = Duration::from_secs(10);
    s
}

fn with_env(mut s: WorkerSpec, k: &str, v: &str) -> WorkerSpec {
    s.env.push((OsString::from(k), OsString::from(v)));
    s
}

async fn wait_status(h: &WorkerHandle, max: Duration, pred: impl Fn(&WorkerStatus) -> bool) -> WorkerStatus {
    let t = Instant::now();
    loop {
        let s = h.status();
        if pred(&s) || t.elapsed() > max {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lazy_start_ping_args_and_job_object() {
    let h = WorkerHandle::new(spec());
    assert_eq!(h.status(), WorkerStatus::Stopped);
    assert_eq!(h.pid(), None);
    let pong = h.ping().await.unwrap();
    assert_eq!(pong["pong"], json!(true));
    assert_eq!(pong["role"], json!("mt"));
    assert!(pong.get("id").is_none() && pong.get("ok").is_none());
    assert_eq!(h.status(), WorkerStatus::Ready);
    assert_eq!(h.pid(), pong["pid"].as_u64().map(|p| p as u32));
    #[cfg(windows)]
    assert_eq!(h.in_job_object(), Some(true), "el worker debe estar en el Job Object");
    let argv = h.request(json!({"cmd": "args"})).await.unwrap()["argv"].clone();
    let argv: Vec<String> = serde_json::from_value(argv).unwrap();
    let res = std::env::temp_dir().join("ac-workerhost-res");
    assert_eq!(
        argv,
        vec![
            "--role".to_string(),
            "mt".into(),
            "--resources".into(),
            res.display().to_string()
        ]
    );
    h.shutdown().await;
    assert_eq!(
        wait_status(&h, Duration::from_secs(3), |s| *s == WorkerStatus::Stopped).await,
        WorkerStatus::Stopped
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_errors_and_bad_requests() {
    let h = WorkerHandle::new(spec());
    assert_eq!(
        h.request(json!({"cmd": "fail"})).await.unwrap_err(),
        WorkerError::Remote {
            code: "boom".into(),
            message: "falló a propósito".into()
        }
    );
    let e = h.request(json!({"cmd": "nope"})).await.unwrap_err();
    assert_eq!(e.remote_code(), Some("unknown_cmd"));
    assert!(matches!(
        h.request(json!({"x": 1})).await.unwrap_err(),
        WorkerError::Protocol(_)
    ));
    assert!(matches!(
        h.request(json!([1])).await.unwrap_err(),
        WorkerError::Protocol(_)
    ));
    // Un id del llamador se ignora; los argumentos llegan intactos (incluidos saltos de línea).
    let r = h
        .request(json!({"cmd": "echo", "id": "mío", "text": "a\nb", "n": 3}))
        .await
        .unwrap();
    assert_eq!(r, json!({"text": "a\nb", "n": 3}));
    assert_eq!(h.status(), WorkerStatus::Ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_are_matched_by_id() {
    let h = WorkerHandle::new(spec());
    let mut tasks = Vec::new();
    for i in 0..64 {
        let h = h.clone();
        tasks.push(tokio::spawn(async move {
            let r = h.request(json!({"cmd": "echo", "i": i})).await.unwrap();
            assert_eq!(r["i"], json!(i));
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    // Un único proceso para todas.
    assert!(h.pid().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_json_stdout_and_stderr_noise_are_ignored() {
    let h = WorkerHandle::new(spec());
    let r = h.request(json!({"cmd": "noise"})).await.unwrap();
    assert_eq!(r["noisy"], json!(true));
    assert_eq!(h.ping().await.unwrap()["pong"], json!(true));
    assert_eq!(h.status(), WorkerStatus::Ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_fails_pending_then_auto_restarts() {
    let h = WorkerHandle::new(spec());
    let pid1 = h.ping().await.unwrap()["pid"].clone();
    assert_eq!(
        h.request(json!({"cmd": "exit", "code": 5})).await.unwrap_err(),
        WorkerError::Crashed
    );
    let st = wait_status(&h, Duration::from_secs(3), |s| {
        matches!(s, WorkerStatus::Crashed { .. })
    })
    .await;
    assert_eq!(st, WorkerStatus::Crashed { count: 1 });
    // Relanzamiento automático (tras el backoff de 250 ms).
    let t = Instant::now();
    let pid2 = h.ping().await.unwrap()["pid"].clone();
    assert_ne!(pid1, pid2);
    assert!(t.elapsed() >= Duration::from_millis(150), "debe respetar el backoff");
    assert_eq!(h.status(), WorkerStatus::Ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_fails_all_pending_with_crashed() {
    let h = WorkerHandle::new(spec());
    h.ping().await.unwrap();
    let h2 = h.clone();
    let crash = tokio::spawn(async move { h2.request(json!({"cmd": "exit"})).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Encoladas detrás de `exit`: nunca se responderán.
    let mut queued = Vec::new();
    for _ in 0..3 {
        let h = h.clone();
        queued.push(tokio::spawn(async move { h.request(json!({"cmd": "ping"})).await }));
    }
    assert_eq!(crash.await.unwrap().unwrap_err(), WorkerError::Crashed);
    for q in queued {
        // O bien llegaron al proceso caído (Crashed), o bien llegaron después y lo relanzaron (Ok).
        match q.await.unwrap() {
            Ok(v) => assert_eq!(v["pong"], json!(true)),
            Err(e) => assert_eq!(e, WorkerError::Crashed),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_kills_and_respawns_without_counting_as_crash() {
    let h = WorkerHandle::new(spec());
    let pid1 = h.ping().await.unwrap()["pid"].clone();
    let t = Instant::now();
    let e = h
        .request_with_timeout(json!({"cmd": "sleep", "ms": 10_000}), Duration::from_millis(300))
        .await
        .unwrap_err();
    assert_eq!(e, WorkerError::Timeout);
    assert!(t.elapsed() < Duration::from_secs(2));
    // El proceso colgado no bloquea: la siguiente petición va a un proceso nuevo, sin backoff de caída.
    let t = Instant::now();
    let pid2 = h.ping().await.unwrap()["pid"].clone();
    assert_ne!(pid1, pid2);
    assert!(t.elapsed() < Duration::from_secs(3));
    assert_eq!(h.status(), WorkerStatus::Ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_victims_are_aborted_not_cancelled() {
    let h = WorkerHandle::new(spec());
    h.ping().await.unwrap();
    let h2 = h.clone();
    let slow = tokio::spawn(async move {
        h2.request_with_timeout(json!({"cmd": "sleep", "ms": 10_000}), Duration::from_millis(400))
            .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let victim = h.request(json!({"cmd": "echo", "x": 1})).await;
    assert_eq!(slow.await.unwrap().unwrap_err(), WorkerError::Timeout);
    // La víctima no pidió nada: `Aborted` (reintentable), no `Cancelled` (que la UI trataría como obsoleta).
    assert_eq!(victim.unwrap_err(), WorkerError::Aborted);
}

/// Carrera N/N+1 del traductor: la generación N tiene un lote en curso, N+1 envía el suyo y entonces N se
/// cancela. Cancelar N no debe hacer fallar a N+1 (antes, `cancel_all` mataba el proceso compartido y
/// N+1 recibía `Cancelled` con su generación aún vigente).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scoped_cancel_does_not_abort_newer_request() {
    let h = WorkerHandle::new(spec());
    let pid1 = h.ping().await.unwrap()["pid"].clone();
    let cancel_n = std::sync::Arc::new(tokio::sync::Notify::new());
    let (h2, c2) = (h.clone(), cancel_n.clone());
    let gen_n = tokio::spawn(async move {
        h2.request_until(
            json!({"cmd": "sleep", "ms": 600}),
            Duration::from_secs(10),
            c2.notified(),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let h3 = h.clone();
    let gen_n1 = tokio::spawn(async move {
        h3.request_until(
            json!({"cmd": "echo", "x": 2}),
            Duration::from_secs(10),
            std::future::pending(),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel_n.notify_one();
    assert_eq!(gen_n.await.unwrap().unwrap_err(), WorkerError::Cancelled);
    let r = gen_n1.await.unwrap().expect("N+1 debe completarse");
    assert_eq!(r["x"], json!(2));
    // El proceso no se mató.
    assert_eq!(h.ping().await.unwrap()["pid"], pid1);
}

/// Si la petición cancelada es la única en curso, se mata el proceso (no se gasta CPU en balde) y la
/// siguiente petición va a uno nuevo.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scoped_cancel_kills_when_alone() {
    let h = WorkerHandle::new(spec());
    let pid1 = h.ping().await.unwrap()["pid"].clone();
    let t = Instant::now();
    let e = h
        .request_until(
            json!({"cmd": "sleep", "ms": 10_000}),
            Duration::from_secs(30),
            tokio::time::sleep(Duration::from_millis(150)),
        )
        .await
        .unwrap_err();
    assert_eq!(e, WorkerError::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(2));
    let pid2 = h.ping().await.unwrap()["pid"].clone();
    assert_ne!(pid1, pid2);
    assert_eq!(h.status(), WorkerStatus::Ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_all_kills_and_next_request_respawns() {
    let h = WorkerHandle::new(spec());
    let pid1 = h.ping().await.unwrap()["pid"].clone();
    let h2 = h.clone();
    let slow = tokio::spawn(async move { h2.request(json!({"cmd": "sleep", "ms": 10_000})).await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let t = Instant::now();
    h.cancel_all();
    assert_eq!(slow.await.unwrap().unwrap_err(), WorkerError::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(2));
    assert_eq!(
        wait_status(&h, Duration::from_secs(2), |s| *s == WorkerStatus::Stopped).await,
        WorkerStatus::Stopped
    );
    let pid2 = h.ping().await.unwrap()["pid"].clone();
    assert_ne!(pid1, pid2);
    // Cancelar sin proceso no hace nada.
    h.shutdown().await;
    h.cancel_all();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn circuit_breaker_disables_then_reset() {
    let mut s = with_env(spec(), "FAKE_CRASH_ON_START", "1");
    s.max_restarts_window = (2, Duration::from_secs(60));
    let h = WorkerHandle::new(s);
    for i in 1..=3u32 {
        let e = h.ping().await.unwrap_err();
        assert_eq!(e, WorkerError::Crashed, "intento {i}");
    }
    let st = wait_status(&h, Duration::from_secs(3), |s| matches!(s, WorkerStatus::Disabled(_))).await;
    assert!(
        matches!(
            st,
            WorkerStatus::Disabled(DisabledReason::TooManyCrashes { count: 3, window_s: 60 })
        ),
        "{st:?}"
    );
    let t = Instant::now();
    assert!(matches!(h.ping().await.unwrap_err(), WorkerError::Unavailable(_)));
    assert!(
        t.elapsed() < Duration::from_millis(200),
        "deshabilitado = falla al instante"
    );
    h.reset();
    assert_eq!(h.status(), WorkerStatus::Stopped);
    // Tras el reset se vuelve a intentar (y se vuelve a caer).
    assert_eq!(h.ping().await.unwrap_err(), WorkerError::Crashed);
    assert_eq!(
        wait_status(&h, Duration::from_secs(2), |s| matches!(
            s,
            WorkerStatus::Crashed { .. }
        ))
        .await,
        WorkerStatus::Crashed { count: 1 }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_timeout_shuts_down_gracefully_and_restarts_lazily() {
    let mut s = spec();
    s.idle_timeout = Duration::from_millis(300);
    let h = WorkerHandle::new(s);
    let pid1 = h.ping().await.unwrap()["pid"].clone();
    // Una petición más larga que idle_timeout no se interrumpe.
    let r = h.request(json!({"cmd": "sleep", "ms": 600})).await.unwrap();
    assert_eq!(r["slept_ms"], json!(600));
    let st = wait_status(&h, Duration::from_secs(3), |s| *s == WorkerStatus::Stopped).await;
    assert_eq!(st, WorkerStatus::Stopped);
    assert_eq!(h.pid(), None);
    let pid2 = h.ping().await.unwrap()["pid"].clone();
    assert_ne!(pid1, pid2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_kill_when_shutdown_is_ignored() {
    let mut s = with_env(spec(), "FAKE_IGNORE_SHUTDOWN", "1");
    s.idle_timeout = Duration::from_millis(200);
    let h = WorkerHandle::new(s);
    h.ping().await.unwrap();
    let t = Instant::now();
    let st = wait_status(&h, Duration::from_secs(6), |s| *s == WorkerStatus::Stopped).await;
    assert_eq!(st, WorkerStatus::Stopped);
    // 200 ms de inactividad + 2 s de gracia.
    assert!(t.elapsed() >= Duration::from_millis(1800), "{:?}", t.elapsed());
    assert_eq!(h.ping().await.unwrap()["pong"], json!(true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_exe_is_unavailable() {
    let h = WorkerHandle::new(WorkerSpec::new(
        std::env::temp_dir().join("no-existe-ac-worker.exe"),
        Role::Ocr,
        std::env::temp_dir(),
    ));
    assert!(matches!(h.ping().await.unwrap_err(), WorkerError::Unavailable(_)));
    assert!(matches!(
        h.status(),
        WorkerStatus::Disabled(DisabledReason::ExeMissing { ref path }) if path.ends_with("no-existe-ac-worker.exe")
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_is_observable() {
    let h = WorkerHandle::new(spec());
    let mut rx = h.subscribe();
    let watcher = tokio::spawn(async move {
        let mut seen: Vec<Value> = Vec::new();
        while rx.changed().await.is_ok() {
            let s = rx.borrow_and_update().clone();
            seen.push(serde_json::to_value(&s).unwrap());
            if s == WorkerStatus::Stopped {
                break;
            }
        }
        seen
    });
    h.ping().await.unwrap();
    h.shutdown().await;
    let seen = tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        seen,
        vec![
            json!({"state": "starting"}),
            json!({"state": "ready"}),
            json!({"state": "stopped"})
        ]
    );
}
