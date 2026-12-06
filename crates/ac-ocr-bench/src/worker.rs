//! Cliente JSONL mínimo para `ac-worker --role ocr`, con la misma convención que `ac-workerhost`:
//! `ac-worker --role ocr --resources <dir>`, una petición JSON por línea en stdin y una respuesta
//! por línea en stdout. El stderr (logs de ORT y del worker) se guarda en un fichero.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

pub struct Worker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Worker {
    /// Lanza `<exe> --role ocr --resources <resources>`. `log` recibe el stderr del proceso.
    pub fn spawn(exe: &Path, resources: &Path, log: File) -> Result<Self> {
        if !exe.is_file() {
            bail!("no existe el worker {}", exe.display());
        }
        if !resources.is_dir() {
            bail!("no existe el directorio de recursos {}", resources.display());
        }
        let mut child = Command::new(exe)
            .arg("--role")
            .arg("ocr")
            .arg("--resources")
            .arg(resources)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log))
            .spawn()
            .with_context(|| format!("no se pudo lanzar {}", exe.display()))?;
        let stdin = child.stdin.take().context("stdin del worker")?;
        let stdout = BufReader::new(child.stdout.take().context("stdout del worker")?);
        Ok(Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        })
    }

    /// Envía una petición y devuelve el cuerpo de la respuesta (sin `id` ni `ok`).
    pub fn request(&mut self, cmd: &str, mut args: Map<String, Value>) -> Result<Map<String, Value>> {
        let id = self.next_id;
        self.next_id += 1;
        args.insert("id".into(), json!(id));
        args.insert("cmd".into(), json!(cmd));
        let line = serde_json::to_string(&Value::Object(args))?;
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;

        let mut buf = String::new();
        if self.stdout.read_line(&mut buf)? == 0 {
            bail!(
                "el worker cerró stdout (código de salida: {:?})",
                self.child.try_wait().ok().flatten()
            );
        }
        let mut body: Map<String, Value> =
            serde_json::from_str(buf.trim()).with_context(|| format!("respuesta no JSON: {}", buf.trim()))?;
        if body.get("id") != Some(&json!(id)) {
            bail!("respuesta con id inesperado: {}", buf.trim());
        }
        if body.get("ok").and_then(Value::as_bool) != Some(true) {
            let code = body["error"]["code"].as_str().unwrap_or("error");
            let msg = body["error"]["message"].as_str().unwrap_or("");
            bail!("worker: {code}: {msg}");
        }
        body.remove("id");
        body.remove("ok");
        Ok(body)
    }

    /// OCR de una imagen. Devuelve el texto (líneas unidas por `\n`).
    pub fn ocr_image(&mut self, path: &Path) -> Result<String> {
        let mut args = Map::new();
        args.insert("path".into(), json!(absolute(path)?));
        let body = self.request("ocr_image", args)?;
        text_of(&body)
    }

    /// OCR de una página de PDF (página 0-based, DPI de renderizado).
    pub fn ocr_pdf_page(&mut self, path: &Path, page0: u32, dpi: f32) -> Result<String> {
        let mut args = Map::new();
        args.insert("path".into(), json!(absolute(path)?));
        args.insert("page".into(), json!(page0));
        args.insert("dpi".into(), json!(dpi));
        let body = self.request("ocr_pdf_page", args)?;
        text_of(&body)
    }

    /// Renderiza una página de PDF a PNG en `out` (para motores que solo leen imágenes).
    pub fn pdf_render(&mut self, path: &Path, page0: u32, dpi: f32, out: &Path) -> Result<PathBuf> {
        let mut args = Map::new();
        args.insert("path".into(), json!(absolute(path)?));
        args.insert("page".into(), json!(page0));
        args.insert("dpi".into(), json!(dpi));
        args.insert("out".into(), json!(absolute(out)?));
        self.request("pdf_render", args)?;
        Ok(out.to_path_buf())
    }
}

fn text_of(body: &Map<String, Value>) -> Result<String> {
    body.get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .context("la respuesta del worker no trae 'text'")
}

fn absolute(p: &Path) -> Result<String> {
    let abs = std::path::absolute(p).with_context(|| format!("ruta no válida {}", p.display()))?;
    abs.into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("ruta no UTF-8: {}", p.display()))
}

impl Drop for Worker {
    fn drop(&mut self) {
        // El banco termina el worker al acabar; no hace falta cierre limpio por EOF.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
