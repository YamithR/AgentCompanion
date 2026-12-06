//! Servidor JSONL de un rol (`ocr` o `mt`). Procesa una petición a la vez en el hilo principal
//! (pdfium no es thread-safe; cancelar = matar el proceso). Las respuestas salen por el hilo escritor.
//!
//! Comandos:
//! - todos: `ping` → `{pong, version, role, mt_available, mt_models}`, donde
//!   `mt_models = {"es-en": {installed, loaded}, "en-es": {..}}` (`installed`: los archivos del modelo
//!   están en disco; `loaded`: ya está cargado en este proceso). Un par está listo para traducir sin
//!   error si `mt_available && installed`. `shutdown` → `{}` y termina.
//! - `ocr`: `ocr_image {path}` → `{lines:[{text,bbox,confidence}], text, ms}`;
//!   `pdf_text {path, page?}` → `{pages:[{index,width_pt,height_pt,text}]}` (límites: `limit_pages`
//!   sin `page` si hay más de `pdf::MAX_PAGES_PER_REQUEST` páginas; `limit_lines` si el texto supera
//!   `pdf::MAX_TEXT_LINES_PER_REQUEST` líneas);
//!   `pdf_render {path, page?, dpi?, out}` → `{out, width, height}` (PNG);
//!   `ocr_pdf_page {path, page?, dpi?}` → como `ocr_image`.
//! - `mt`: `translate {text, src, tgt}` → `{text, ms}`;
//!   `translate_batch {segments:[..], src, tgt}` → `{translations:[..], ms}` (mismo orden y longitud;
//!   cada segmento conserva sus saltos de línea; todas las líneas van juntas al modelo);
//!   `mt_load {src, tgt}` → `{loaded:true, ms}` (precarga el modelo).
//! - Solo con la variable de entorno `AC_WORKER_DEBUG_CMDS=1` (pruebas del gestor de workers):
//!   `debug_sleep {ms}` → `{slept_ms}` y `debug_exit {code?}` (termina el proceso sin responder).

use std::collections::HashMap;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use serde_json::{Map, Value, json};

use crate::ocr::{OcrEngine, PaddleEngine};
use crate::pdf::{self, PdfEngine};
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

/// Variable de entorno que habilita los comandos `debug_*` (solo pruebas).
pub const DEBUG_CMDS_ENV: &str = "AC_WORKER_DEBUG_CMDS";

/// Máximo de segmentos por `translate_batch` (el cliente parte lotes mayores).
pub const MAX_BATCH_SEGMENTS: usize = 4096;

/// `page` opcional (índice desde 0). Un valor fuera del rango de `i32` es `bad_request`, no se trunca.
fn optional_page_arg(req: &Request) -> Result<Option<i32>, ProtoError> {
    match req.args.get("page") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => page_arg(req).map(Some),
    }
}

/// `page` obligatorio con valor por defecto 0 (índice desde 0, rango `i32`).
fn page_arg(req: &Request) -> Result<i32, ProtoError> {
    let p = req.u64_arg("page", 0)?;
    i32::try_from(p).map_err(|_| ProtoError::new("bad_request", "'page' fuera de rango"))
}

/// Convierte un error de PDF: los límites conservan su código (`limit_pages`, `limit_lines`).
fn pdf_error(e: anyhow::Error) -> ProtoError {
    match e.downcast::<pdf::LimitExceeded>() {
        Ok(l) => ProtoError::new(l.code, l.message),
        Err(e) => ProtoError::internal(e),
    }
}

pub struct State {
    role: Role,
    res: Resources,
    ocr: Option<PaddleEngine>,
    pdf: Option<PdfEngine>,
    mt: HashMap<(String, String), mt::Translator>,
    debug_cmds: bool,
}

impl State {
    pub fn new(role: Role, res: Resources) -> Self {
        Self {
            role,
            res,
            ocr: None,
            pdf: None,
            mt: HashMap::new(),
            debug_cmds: std::env::var(DEBUG_CMDS_ENV).is_ok_and(|v| v == "1"),
        }
    }

    fn mt_models(&self) -> Value {
        let mut m = Map::new();
        for (src, tgt) in mt::PAIRS {
            let installed = mt::model_installed(&self.res.mt_dir(src, tgt));
            let loaded = self.mt.contains_key(&(src.to_string(), tgt.to_string()));
            m.insert(
                format!("{src}-{tgt}"),
                json!({"installed": installed, "loaded": loaded}),
            );
        }
        Value::Object(m)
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
                out.insert("mt_models".into(), self.mt_models());
            }
            (_, "shutdown") => {}
            (_, "debug_sleep") if self.debug_cmds => {
                let ms = req.u64_arg("ms", 0)?;
                std::thread::sleep(std::time::Duration::from_millis(ms));
                out.insert("slept_ms".into(), json!(ms));
            }
            (_, "debug_exit") if self.debug_cmds => {
                let code = req.u64_arg("code", 3)?;
                tracing::warn!(code, "debug_exit: saliendo sin responder");
                std::process::exit(code as i32);
            }
            (Role::Ocr, "ocr_image") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let img = image::open(&path)
                    .map_err(|e| ProtoError::new("bad_input", format!("no se pudo leer {}: {e}", path.display())))?;
                self.ocr_into(&img, &mut out)?;
            }
            (Role::Ocr, "pdf_text") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let page = optional_page_arg(req)?;
                let pages = self.pdf_engine()?.extract_text(&path, page).map_err(pdf_error)?;
                out.insert(
                    "pages".into(),
                    serde_json::to_value(pages).map_err(anyhow::Error::from)?,
                );
            }
            (Role::Ocr, "pdf_render") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let dst = PathBuf::from(req.str_arg("out")?);
                let page = page_arg(req)?;
                let dpi = req.u64_arg("dpi", 300)? as f32;
                let img = self.pdf_engine()?.render_page(&path, page, dpi).map_err(pdf_error)?;
                img.save(&dst)
                    .map_err(|e| ProtoError::new("io", format!("{}: {e}", dst.display())))?;
                out.insert("out".into(), json!(dst));
                out.insert("width".into(), json!(img.width()));
                out.insert("height".into(), json!(img.height()));
            }
            (Role::Ocr, "ocr_pdf_page") => {
                let path = PathBuf::from(req.str_arg("path")?);
                let page = page_arg(req)?;
                let dpi = req.u64_arg("dpi", 300)? as f32;
                let img = self.pdf_engine()?.render_page(&path, page, dpi).map_err(pdf_error)?;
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
            (Role::Mt, "translate_batch") => {
                let segments = segments_arg(req)?;
                let src = req.str_arg("src")?.to_string();
                let tgt = req.str_arg("tgt")?.to_string();
                let t = Instant::now();
                // Se valida el par (y se carga el modelo) aunque el lote venga vacío.
                let tr = self.translator(&src, &tgt)?;
                let translations = if segments.is_empty() {
                    Vec::new()
                } else {
                    tr.translate_batch(&segments)?
                };
                tracing::debug!(
                    segments = segments.len(),
                    ms = t.elapsed().as_millis() as u64,
                    "lote MT"
                );
                out.insert("translations".into(), json!(translations));
                out.insert("ms".into(), json!(t.elapsed().as_millis() as u64));
            }
            (Role::Mt, "mt_load") => {
                let src = req.str_arg("src")?.to_string();
                let tgt = req.str_arg("tgt")?.to_string();
                let t = Instant::now();
                self.translator(&src, &tgt)?;
                out.insert("loaded".into(), json!(true));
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

/// `segments`: lista de textos (como mucho [`MAX_BATCH_SEGMENTS`]).
fn segments_arg(req: &Request) -> Result<Vec<String>, ProtoError> {
    let arr = req
        .args
        .get("segments")
        .and_then(Value::as_array)
        .ok_or_else(|| ProtoError::new("bad_request", "falta la lista 'segments'"))?;
    if arr.len() > MAX_BATCH_SEGMENTS {
        return Err(ProtoError::new(
            "bad_request",
            format!("demasiados segmentos ({} > {MAX_BATCH_SEGMENTS})", arr.len()),
        ));
    }
    arr.iter()
        .enumerate()
        .map(|(i, v)| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| ProtoError::new("bad_request", format!("segments[{i}] debe ser texto")))
        })
        .collect()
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
    fn ping_reports_mt_models() {
        let mut s = state(Role::Mt);
        let body = s.handle(&Request::parse(r#"{"id":1,"cmd":"ping"}"#).unwrap()).unwrap();
        assert_eq!(body["mt_models"]["es-en"], json!({"installed": false, "loaded": false}));
        assert_eq!(body["mt_models"]["en-es"]["installed"], json!(false));
    }

    #[test]
    fn translate_batch_validates_args() {
        let mut s = state(Role::Mt);
        let bad = [
            r#"{"id":1,"cmd":"translate_batch","src":"es","tgt":"en"}"#,
            r#"{"id":1,"cmd":"translate_batch","segments":"a","src":"es","tgt":"en"}"#,
            r#"{"id":1,"cmd":"translate_batch","segments":["a",2],"src":"es","tgt":"en"}"#,
            r#"{"id":1,"cmd":"translate_batch","segments":["a"],"src":"es"}"#,
        ];
        for b in bad {
            assert_eq!(
                s.handle(&Request::parse(b).unwrap()).unwrap_err().code,
                "bad_request",
                "{b}"
            );
        }
        let r = Request::parse(r#"{"id":1,"cmd":"translate_batch","segments":["a"],"src":"es","tgt":"fr"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unsupported_pair");
        let r = Request::parse(r#"{"id":1,"cmd":"translate_batch","segments":[],"src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "mt_unavailable");
        let r = Request::parse(r#"{"id":1,"cmd":"mt_load","src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "mt_unavailable");
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"translate_batch","segments":[],"src":"es","tgt":"en"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
    }

    #[test]
    fn too_many_segments_rejected() {
        let mut s = state(Role::Mt);
        let segs = vec![""; MAX_BATCH_SEGMENTS + 1];
        let line = json!({"id":1,"cmd":"translate_batch","segments":segs,"src":"es","tgt":"en"}).to_string();
        assert_eq!(
            s.handle(&Request::parse(&line).unwrap()).unwrap_err().code,
            "bad_request"
        );
    }

    #[test]
    fn debug_cmds_are_hidden_by_default() {
        let mut s = state(Role::Mt);
        s.debug_cmds = false;
        let r = Request::parse(r#"{"id":1,"cmd":"debug_sleep","ms":1}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
        let r = Request::parse(r#"{"id":1,"cmd":"debug_exit"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "unknown_cmd");
        s.debug_cmds = true;
        let r = Request::parse(r#"{"id":1,"cmd":"debug_sleep","ms":1}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap()["slept_ms"], json!(1));
    }

    #[test]
    fn page_argument_is_validated_not_truncated() {
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf","page":4294967296}"#).unwrap();
        assert_eq!(page_arg(&r).unwrap_err().code, "bad_request");
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf","page":"uno"}"#).unwrap();
        assert_eq!(optional_page_arg(&r).unwrap_err().code, "bad_request");
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf"}"#).unwrap();
        assert_eq!(optional_page_arg(&r).unwrap(), None);
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf","page":3}"#).unwrap();
        assert_eq!(optional_page_arg(&r).unwrap(), Some(3));
    }

    #[test]
    fn pdf_limits_keep_their_code_over_the_protocol() {
        let e: anyhow::Error = pdf::check_page_count(u32::MAX).unwrap_err().into();
        assert_eq!(pdf_error(e).code, "limit_pages");
        let e: anyhow::Error = pdf::check_text_lines(usize::MAX).unwrap_err().into();
        assert_eq!(pdf_error(e).code, "limit_lines");
        assert_eq!(pdf_error(anyhow::anyhow!("otro")).code, "internal");
    }

    #[test]
    fn missing_dll_is_reported_not_panicking() {
        let mut s = state(Role::Ocr);
        let r = Request::parse(r#"{"id":1,"cmd":"pdf_text","path":"x.pdf"}"#).unwrap();
        assert_eq!(s.handle(&r).unwrap_err().code, "pdf_unavailable");
    }
}
