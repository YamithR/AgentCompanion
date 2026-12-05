//! Worker falso para las pruebas de `ac-workerhost` (no forma parte del producto).
//!
//! Habla el mismo JSONL que `ac-worker` y acepta `--role <r> --resources <dir>`. Comandos:
//! `ping`, `echo {..}` (devuelve los argumentos), `args` (argv), `sleep {ms}`, `exit {code}` (sale sin
//! responder), `noise` (escribe una línea no JSON y basura en stderr antes de responder), `fail`
//! (`ok:false`), `shutdown`. Con `FAKE_IGNORE_SHUTDOWN=1` responde a `shutdown` pero no sale.
//! Con `FAKE_CRASH_ON_START=1` sale con código 7 nada más arrancar.

use std::io::{BufRead, Write};

use serde_json::{Map, Value, json};

fn main() {
    if std::env::var("FAKE_CRASH_ON_START").is_ok_and(|v| v == "1") {
        std::process::exit(7);
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let role = argv
        .iter()
        .position(|a| a == "--role")
        .and_then(|i| argv.get(i + 1))
        .cloned()
        .unwrap_or_default();
    let ignore_shutdown = std::env::var("FAKE_IGNORE_SHUTDOWN").is_ok_and(|v| v == "1");
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(Value::Object(mut req)) = serde_json::from_str::<Value>(&line) else {
            let _ = writeln!(
                out,
                "{}",
                json!({"id": null, "ok": false, "error": {"code": "bad_request", "message": "json"}})
            );
            continue;
        };
        let id = req.remove("id").unwrap_or(Value::Null);
        let cmd = req
            .remove("cmd")
            .and_then(|c| c.as_str().map(String::from))
            .unwrap_or_default();
        let mut body = Map::new();
        let mut ok = true;
        let mut exit_after = false;
        match cmd.as_str() {
            "ping" => {
                body.insert("pong".into(), json!(true));
                body.insert("version".into(), json!("fake"));
                body.insert("role".into(), json!(role));
                body.insert("pid".into(), json!(std::process::id()));
            }
            "echo" => body = req,
            "args" => {
                body.insert("argv".into(), json!(argv));
            }
            "sleep" => {
                let ms = req.get("ms").and_then(Value::as_u64).unwrap_or(0);
                std::thread::sleep(std::time::Duration::from_millis(ms));
                body.insert("slept_ms".into(), json!(ms));
            }
            "exit" => {
                let code = req.get("code").and_then(Value::as_i64).unwrap_or(3);
                std::process::exit(code as i32);
            }
            "noise" => {
                let _ = writeln!(out, "esto no es JSON");
                let _ = writeln!(out, "[1,2,3]");
                let _ = writeln!(out, "{}", json!({"id": "texto", "ok": true}));
                let _ = writeln!(out, "{}", json!({"id": 999_999_999u64, "ok": true}));
                for i in 0..2000 {
                    eprintln!("ruido en stderr {i} ................................................");
                }
                body.insert("noisy".into(), json!(true));
            }
            "fail" => {
                ok = false;
                body.insert("error".into(), json!({"code": "boom", "message": "falló a propósito"}));
            }
            "shutdown" => exit_after = !ignore_shutdown,
            other => {
                ok = false;
                body.insert(
                    "error".into(),
                    json!({"code": "unknown_cmd", "message": format!("comando '{other}' no disponible")}),
                );
            }
        }
        body.insert("id".into(), id);
        body.insert("ok".into(), json!(ok));
        let _ = writeln!(out, "{}", Value::Object(body));
        let _ = out.flush();
        if exit_after {
            break;
        }
    }
}
