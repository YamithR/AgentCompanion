//! Servicio MarkItDown local que instala el MSI (característica «Servicio MarkItDown»).
//!
//! El instalador deja un entorno Python en `%ProgramData%\AgentCompanion\markitdown` (`.venv`, `ready.json`) y
//! `server.py` junto al ejecutable (`markitdown\server.py`). Si en Ajustes no hay una dirección propia, el
//! convertidor usa este servicio: se arranca en el primer trabajo, oculto, en `127.0.0.1` y un puerto libre, y se
//! detiene al salir de la app (y, si la app muere, por `--parent-pid`).

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

struct Running {
    child: Child,
    endpoint: String,
}

static SERVICE: Mutex<Option<Running>> = Mutex::new(None);
/// Registro de errores del servicio (stderr de Python), en la carpeta de logs de la app.
static LOG: OnceLock<PathBuf> = OnceLock::new();

/// Arranque de la app: dónde escribir el stderr del servicio.
pub fn init(log: PathBuf) {
    let _ = LOG.set(log);
}

/// Espera máxima a que el servicio responda al arrancarlo (importar MarkItDown tarda unos segundos).
pub const START_TIMEOUT: Duration = Duration::from_secs(25);

/// Carpeta del entorno que crea el instalador.
pub fn install_dir() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|p| PathBuf::from(p).join("AgentCompanion").join("markitdown"))
}

/// Archivos del servicio local, si está instalado y la instalación terminó bien (`ready.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInstall {
    pub python: PathBuf,
    pub server: PathBuf,
    /// Versión de markitdown que registró el instalador.
    pub version: Option<String>,
}

/// Busca la instalación en `data_dir` (entorno) y `exe_dir` (server.py actualizado con la app).
pub fn find_install(data_dir: &Path, exe_dir: Option<&Path>) -> Option<LocalInstall> {
    let ready = std::fs::read_to_string(data_dir.join("ready.json")).ok()?;
    let python = data_dir.join(".venv").join("Scripts").join("python.exe");
    if !python.is_file() {
        return None;
    }
    let server = exe_dir
        .map(|d| d.join("markitdown").join("server.py"))
        .filter(|p| p.is_file())
        .or_else(|| Some(data_dir.join("server.py")).filter(|p| p.is_file()))?;
    let version = serde_json::from_str::<serde_json::Value>(ready.trim_start_matches('\u{feff}'))
        .ok()
        .and_then(|v| v.get("markitdown").and_then(|m| m.as_str()).map(str::to_string));
    Some(LocalInstall {
        python,
        server,
        version,
    })
}

/// Instalación del servicio local en este equipo.
pub fn local_install() -> Option<LocalInstall> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    find_install(&install_dir()?, exe_dir.as_deref())
}

fn free_port() -> Option<u16> {
    TcpListener::bind(("127.0.0.1", 0))
        .ok()?
        .local_addr()
        .ok()
        .map(|a| a.port())
}

/// Endpoint del servicio local: lo arranca si no está en marcha y espera (hasta `wait`) a que responda.
/// `None` si no está instalado o no se pudo lanzar. Llamar fuera del hilo principal (bloquea).
pub fn ensure_local(wait: Duration) -> Option<String> {
    let endpoint = {
        let mut guard = SERVICE.lock().ok()?;
        if let Some(r) = guard.as_mut() {
            match r.child.try_wait() {
                Ok(None) => return Some(r.endpoint.clone()),
                _ => {
                    tracing::warn!("el servicio MarkItDown local había terminado; se relanza");
                    *guard = None;
                }
            }
        }
        let install = local_install()?;
        let port = free_port()?;
        let mut cmd = Command::new(&install.python);
        cmd.arg(&install.server)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--parent-pid", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        match LOG
            .get()
            .and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok())
        {
            Some(f) => cmd.stderr(f),
            None => cmd.stderr(Stdio::null()),
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, python = %install.python.display(), "no se pudo lanzar el servicio MarkItDown local");
                return None;
            }
        };
        let endpoint = format!("http://127.0.0.1:{port}");
        tracing::info!(%endpoint, pid = child.id(), "servicio MarkItDown local lanzado");
        *guard = Some(Running {
            child,
            endpoint: endpoint.clone(),
        });
        endpoint
    };
    // Espera a /health sin retener el candado (otro trabajo puede pedir el mismo endpoint).
    let client = ac_markitdown::Client::new(&endpoint).ok()?;
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if client.probe().is_ok() {
            return Some(endpoint);
        }
        if !is_running() {
            tracing::warn!("el servicio MarkItDown local terminó al arrancar (ver markitdown-service.log)");
            return None;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    // El llamante prueba la conexión y, si sigue sin responder, convierte offline.
    Some(endpoint)
}

fn is_running() -> bool {
    SERVICE
        .lock()
        .ok()
        .and_then(|mut g| g.as_mut().map(|r| matches!(r.child.try_wait(), Ok(None))))
        .unwrap_or(false)
}

/// Detiene el servicio local (al salir de la app).
pub fn stop() {
    if let Ok(mut guard) = SERVICE.lock()
        && let Some(mut r) = guard.take()
    {
        let _ = r.child.kill();
        let _ = r.child.wait();
        tracing::info!("servicio MarkItDown local detenido");
    }
}

/// Estado del servicio local para Ajustes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalStatus {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
}

#[tauri::command]
pub fn markitdown_local_status() -> LocalStatus {
    let install = local_install();
    LocalStatus {
        installed: install.is_some(),
        running: is_running(),
        version: install.and_then(|i| i.version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Extremo a extremo con un entorno real preparado por `wix/markitdown-setup.ps1`:
    /// `ProgramData=<carpeta> cargo test -p agentcompanion launches_local_service -- --ignored`
    #[test]
    #[ignore = "necesita un entorno instalado en %ProgramData%\\AgentCompanion\\markitdown"]
    fn launches_local_service() {
        assert!(local_install().is_some(), "no hay instalación en {:?}", install_dir());
        let endpoint = ensure_local(START_TIMEOUT).expect("el servicio arranca");
        let client = ac_markitdown::Client::new(&endpoint).unwrap();
        client.probe().expect("responde a /health");
        // Con MarkItDown real sale «# Hola»; con el módulo falso de las pruebas, «# ext=.html…».
        let md = client
            .convert(b"<html><body><h1>Hola</h1></body></html>", "html")
            .expect("convierte");
        assert!(md.contains("# "), "{md}");
        // Segunda llamada: reutiliza el mismo proceso.
        assert_eq!(ensure_local(START_TIMEOUT).as_deref(), Some(endpoint.as_str()));
        assert!(markitdown_local_status().running);
        stop();
        assert!(!markitdown_local_status().running);
        assert!(client.probe().is_err(), "detenido");
    }

    #[test]
    fn install_needs_ready_marker_python_and_server() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let exe = d.path().join("app");
        std::fs::create_dir_all(data.join(".venv/Scripts")).unwrap();
        std::fs::create_dir_all(exe.join("markitdown")).unwrap();
        assert_eq!(find_install(&data, Some(&exe)), None, "sin ready.json no cuenta");

        std::fs::write(
            data.join("ready.json"),
            "\u{feff}{\"markitdown\":\"0.1.7\",\"python\":\"3.12\"}",
        )
        .unwrap();
        assert_eq!(find_install(&data, Some(&exe)), None, "sin python.exe no cuenta");

        std::fs::write(data.join(".venv/Scripts/python.exe"), b"").unwrap();
        assert_eq!(find_install(&data, Some(&exe)), None, "sin server.py no cuenta");

        std::fs::write(data.join("server.py"), b"").unwrap();
        let i = find_install(&data, Some(&exe)).unwrap();
        assert_eq!(i.server, data.join("server.py"));
        assert_eq!(i.version.as_deref(), Some("0.1.7"));

        // El server.py junto al ejecutable (actualizado con la app) tiene prioridad.
        std::fs::write(exe.join("markitdown/server.py"), b"").unwrap();
        assert_eq!(
            find_install(&data, Some(&exe)).unwrap().server,
            exe.join("markitdown/server.py")
        );
    }
}
