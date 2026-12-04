//! Servidor JSONL de un rol (`ocr` o `mt`). Procesa una petición a la vez en el hilo principal
//! (pdfium no es thread-safe; cancelar = matar el proceso). Las respuestas salen por el hilo escritor.
//!
//! Comandos:
//! - todos: `ping` → `{pong, version, role, mt_available}`; `shutdown` → `{}` y termina.
//! - `ocr`: `ocr_image {path}` → `{lines:[{text,bbox,confidence}], text, ms}`;
//!   `pdf_text {path, page?}` → `{pages:[{index,width_pt,height_pt,text}]}`;
//!   `pdf_render {path, page?, dpi?, out}` → `{out, width, height}` (PNG);
//!   `ocr_pdf_page {path, page?, dpi?}` → como `ocr_image`.
//! - `mt`: `translate {text, src, tgt}` → `{text, ms}`.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use serde_json::{Map, Value, json};

use crate::ocr::{OcrEngine, PaddleEngine};
use crate::pdf::PdfEngine;
use crate::protocol::{ProtoError, Request, Writer, error_response, ok_response};
use crate::resources::Resources;
use crate::{mt, ocr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Ocr,
    Mt,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ocr" => Some(Self::Ocr),
            "mt" => Some(Self::Mt),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::Mt => "mt",
        }
    }
}

pub struct State {
    role: Role,
    res: Resources,
    ocr: Option<PaddleEngine>,
    pdf: Option<PdfEngine>,
    mt: HashMap<(String, String), mt::Translator>,
}

impl State {
    pub fn new(role: Role, res: Resources) -> Self {
        Self {
            role,
            res,
            ocr: None,
            pdf: None,
            mt: HashMap::new(),
        }
    }

    fn ocr_engine(&mut self) -> Result<&mut PaddleEngine, ProtoError> {
        if self.ocr.is_none() {
            ocr::init_ort(&self.res.ort_dll()).map_err(|e| ProtoError::new("ocr_unavailable", format!("{e:#}")))?;
            let t = Instant::now();
            let eng = PaddleEngine::new(&self.res.ocr_dir())
                .map_err(|e| ProtoError::new("ocr_unavailable", format!("{e:#}")))?;
            tracing::info!(ms = t.elapsed().as_millis() as u64, "motor OCR listo");
            self.ocr = Some(eng);
        }
        Ok(self.ocr.as_mut().expect("inicializado"))
    }

    fn pdf_engine(&mut self) -> Result<&PdfEngine, ProtoError> {
        if self.pdf.is_none() {
            let eng = PdfEngine::new(&self.res.pdfium_dll())
                .map_err(|e| ProtoError::new("pdf_unavailable", format!("{e:#}")))?;
            self.pdf = Some(eng);
        }
        Ok(self.pdf.as_ref().expect("inicializado"))
    }

    fn translator(&mut self, src: &str, tgt: &str) -> Result<&mt::Translator, ProtoError> {
        if !mt::is_supported(src, tgt) {
            return Err(ProtoError::new(
                "unsupported_pair",
                format!("par no soportado: {src}->{tgt}"),
            ));
        }
        let key = (src.to_string(), tgt.to_string());
        if !self.mt.contains_key(&key) {
            let dir = self.res.mt_dir(src, tgt);
            let t = Instant::now();
            let tr = mt::Translator::new(&dir).map_err(|e| ProtoError::new("mt_unavailable", format!("{e:#}")))?;
            tracing::info!(pair = %format!("{src}-{tgt}"), ms = t.elapsed().as_millis() as u64, "modelo MT cargado");
            self.mt.insert(key.clone(), tr);
        }
        Ok(&self.mt[&key])
    }

    /// Ejecuta una petición (el bucle termina tras responder a `shutdown`).
    pub fn handle(&mut self, req: &Request) -> Result<Map<String, Value>, ProtoError> {
        let mut out = Map::new();
        match (self.role, req.cmd.as_str()) {
            (_, "ping") => {
                out.insert("pong".into(), json!(true));
                out.insert("version".into(), json!(ac_core::VERSION));
                out.insert("role".into(), json!(self.role.as_str()));
                out.insert("mt_available".into(), json!(mt::AVAILABLE));
            }
            (_, "shutdown") => {}
            (Role::Ocr, "ocr_image") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let img = image::open(&path)
                    .map_err(|e| ProtoError::new("bad_input", format!("no se pudo leer {}: {e}", path.display())))?;
                self.ocr_into(&img, &mut out)?;
            }
            (Role::Ocr, "pdf_text") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let page = req.args.get("page").and_then(Value::as_u64).map(|p| p as i32);
                let pages = self.pdf_engine()?.extract_text(&path, page)?;
                out.insert(
                    "pages".into(),
                    serde_json::to_value(pages).map_err(anyhow::Error::from)?,
                );
            }
            (Role::Ocr, "pdf_render") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let dst = PathBuf::from(req.str_arg("out")?);
                let page = req.u64_arg("page", 0)? as i32;
                let dpi = req.u64_arg("dpi", 300)? as f32;
                let img = self.pdf_engine()?.render_page(&path, page, dpi)?;
                img.save(&dst)
                    .map_err(|e| ProtoError::new("io", format!("{}: {e}", dst.display())))?;
                out.insert("out".into(), json!(dst));
                out.insert("width".into(), json!(img.width()));
                out.insert("height".into(), json!(img.height()));
            }
            (Role::Ocr, "ocr_pdf_page") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let page = req.u64_arg("page", 0)? as i32;
                let dpi = req.u64_arg("dpi", 300)? as f32;
                let img = self.pdf_engine()?.render_page(&path, page, dpi)?;
                self.ocr_into(&img, &mut out)?;
            }
            (Role::Mt, "translate") => {
                let text = req.str_arg("text")?.to_string();
                let src = req.str_arg("src")?.to_string();
                let tgt = req.str_arg("tgt")?.to_string();
                let t = Instant::now();
                let translated = self.translator(&src, &tgt)?.translate(&text)?;
                out.insert("text".into(), json!(translated));
                out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
            }
            (role, cmd) => {
                return Err(ProtoError::new(
                    "unknown_cmd",
                    format!("comando '{cmd}' no disponible en el rol {}", role.as_str()),
                ));
            }
        }
        Ok(out)
    }

    fn ocr_into(&mut self, img: &image::DynamicImage, out: &mut Map<String, Value>) -> Result<(), ProtoError> {
        let t = Instant::now();
        let page = self.ocr_engine()?.recognize(img)?;
        out.insert("text".into(), json!(page.text()));
        out.insert(
            "lines".into(),
            serde_json::to_value(&page.lines).map_err(anyhow::Error::from)?,
        );
        out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
        Ok(())
    }
}

/// Bucle principal: lee stdin línea a línea hasta EOF o `shutdown`.
pub fn run(role: Role, res: Resources) -> Result<()> {
    tracing::info!(role = role.as_str(), bin = %res.bin_dir.display(), models = %res.models_dir.display(), "worker iniciado");
    let writer = Writer::spawn();
    let mut state = State::new(role, res);
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("stdin: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let req = match Request::parse(&line) {
            Ok(r) => r,
            Err(resp) => {
                writer.send(resp);
                continue;
            }
        };
        let t = Instant::now();
        let resp = match state.handle(&req) {
            Ok(body) => ok_response(req.id.clone(), body),
            Err(e) => {
                tracing::warn!(cmd = %req.cmd, code = e.code, "error: {}", e.message);
                error_response(req.id.clone(), e.code, &e.message)
            }
        };
        tracing::debug!(cmd = %req.cmd, ms = t.elapsed().as_millis() as u64, "petición");
        writer.send(resp);
        if req.cmd == "shutdown" {
            break;
        }
    }
    writer.finish();
    tracing::info!("worker terminado");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(role: Role) -> State {
        let d = std::env::temp_dir().join("ac-worker-no-existe");
        State::new(
            role,
            Resources {
                bin_dir: d.clone(),
                models_dir: d,
            },
        )
    }

    #[test]
    fn ping_works_without_native_libs() {
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"ping"}"#).unwrap();
        let body = s.handle(&r).unwrap();
        assert_eq!(body["pong"], json!(true));
        assert_eq!(body["role"], json!("ocr"));
        assert_eq!(body["version"], json!(ac_core::VERSION));
    }

    #[test]
    fn role_gates_commands() {
        let mut s = state(Role::Mt);
        let r = Request::parse(r#"{"id":1,"cmd":"ocr_image","path":"x.png"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"translate","text":"a","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
    }

    #[test]
    fn translate_validates_pair_and_args() {
        let mut s = state(Role::Mt);
        let r = Request::parse(r#"{"id":1,"cmd":"translate","text":"a","src":"es","tgt":"fr"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unsupported_pair");
        let r = Request::parse(r#"{"id":1,"cmd":"translate","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "bad_request");
        let r = Request::parse(r#"{"id":1,"cmd":"translate","text":"a","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "mt_unavailable");
    }

    #[test]
    fn missing_dll_is_reported_not_panicking() {
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "pdf_unavailable");
    }
}
