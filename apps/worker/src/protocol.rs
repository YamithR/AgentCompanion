//! Protocolo JSONL por stdin/stdout.
//!
//! - Petición: una línea JSON `{"id": <cualquier JSON>, "cmd": "<nombre>", ...args}`.
//! - Respuesta: una línea JSON `{"id": <mismo id>, "ok": true, ...}` o
//!   `{"id": .., "ok": false, "error": {"code": "..", "message": ".."}}`.
//! - stdout lo escribe **un único hilo** ([`Writer`]): ninguna otra parte del proceso imprime en stdout
//!   (los logs van a archivo / stderr).

use std::io::Write;
use std::sync::mpsc;
use std::thread::JoinHandle;

use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: Value,
    pub cmd: String,
    #[serde(flatten)]
    pub args: Map<String, Value>,
}

impl Request {
    pub fn parse(line: &str) -> Result<Self, Value> {
        serde_json::from_str::<Request>(line).map_err(|e| {
            // Intenta recuperar el id para que el cliente pueda correlacionar el error.
            let id = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| v.get("id").cloned())
                .unwrap_or(Value::Null);
            error_response(id, "bad_request", &format!("JSON inválido: {e}"))
        })
    }

    pub fn str_arg(&self, key: &str) -> Result<&str, ProtoError> {
        self.args
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| ProtoError::new("bad_request", format!("falta el argumento de texto '{key}'")))
    }

    pub fn u64_arg(&self, key: &str, default: u64) -> Result<u64, ProtoError> {
        match self.args.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => v
                .as_u64()
                .ok_or_else(|| ProtoError::new("bad_request", format!("'{key}' debe ser entero >= 0"))),
        }
    }
}

/// Error con código estable para el cliente.
#[derive(Debug)]
pub struct ProtoError {
    pub code: &'static str,
    pub message: String,
}

impl ProtoError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn internal(e: anyhow::Error) -> Self {
        Self::new("internal", format!("{e:#}"))
    }
}

impl From<anyhow::Error> for ProtoError {
    fn from(e: anyhow::Error) -> Self {
        Self::internal(e)
    }
}

pub fn ok_response(id: Value, mut body: Map<String, Value>) -> Value {
    body.insert("id".into(), id);
    body.insert("ok".into(), Value::Bool(true));
    Value::Object(body)
}

pub fn error_response(id: Value, code: &str, message: &str) -> Value {
    json!({"id": id, "ok": false, "error": {"code": code, "message": message}})
}

/// Hilo escritor único de stdout.
pub struct Writer {
    tx: Option<mpsc::Sender<Value>>,
    handle: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn spawn() -> Self {
        Self::spawn_with(std::io::stdout())
    }

    pub fn spawn_with<W: Write + Send + 'static>(mut out: W) -> Self {
        let (tx, rx) = mpsc::channel::<Value>();
        let handle = std::thread::Builder::new()
            .name("stdout-writer".into())
            .spawn(move || {
                for msg in rx {
                    // Una línea por mensaje; serde_json no emite saltos de línea sin escapar.
                    let line = serde_json::to_string(&msg).unwrap_or_else(|e| {
                        error_response(Value::Null, "internal", &format!("serialización: {e}")).to_string()
                    });
                    if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                        break; // el padre cerró el pipe
                    }
                }
            })
            .expect("no se pudo crear el hilo escritor");
        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    #[cfg(test)]
    pub fn sender(&self) -> mpsc::Sender<Value> {
        self.tx.clone().expect("writer activo")
    }

    pub fn send(&self, v: Value) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(v);
        }
    }

    /// Cierra el canal y espera a que se vacíe.
    pub fn finish(mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn parses_request_with_args() {
        let r = Request::parse(r#"{"id":7,"cmd":"translate","text":"hola","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(r.id, json!(7));
        assert_eq!(r.cmd, "translate");
        assert_eq!(r.str_arg("text").unwrap(), "hola");
        assert!(r.str_arg("nope").is_err());
        assert_eq!(r.u64_arg("page", 0).unwrap(), 0);
    }

    #[test]
    fn string_ids_and_missing_id() {
        assert_eq!(Request::parse(r#"{"id":"a-1","cmd":"ping"}"#).unwrap().id, json!("a-1"));
        assert_eq!(Request::parse(r#"{"cmd":"ping"}"#).unwrap().id, Value::Null);
    }

    #[test]
    fn bad_json_keeps_id_when_possible() {
        let e = Request::parse(r#"{"id":3}"#).unwrap_err(); // falta cmd
        assert_eq!(e["id"], json!(3));
        assert_eq!(e["ok"], json!(false));
        assert_eq!(e["error"]["code"], json!("bad_request"));
        let e = Request::parse("no es json").unwrap_err();
        assert_eq!(e["id"], Value::Null);
    }

    #[test]
    fn responses_shape() {
        let mut m = Map::new();
        m.insert("pong".into(), json!(true));
        let v = ok_response(json!(1), m);
        assert_eq!(v, json!({"id":1,"ok":true,"pong":true}));
    }

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn writer_emits_one_line_per_message_even_with_newlines_in_text() {
        let buf = Buf::default();
        let w = Writer::spawn_with(buf.clone());
        let tx = w.sender();
        let t = std::thread::spawn(move || {
            for i in 0..50 {
                tx.send(json!({"id": i, "text": "línea 1\nlínea 2"})).unwrap();
            }
        });
        for i in 50..100 {
            w.send(json!({"id": i}));
        }
        t.join().unwrap();
        w.finish();
        let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 100);
        for l in lines {
            serde_json::from_str::<Value>(l).unwrap();
        }
    }
}
