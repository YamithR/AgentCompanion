//! Cliente HTTP del servicio MarkItDown para el convertidor de AgentCompanion.
//!
//! MarkItDown (Microsoft, MIT) corre como servicio propio del usuario (ver `tools/markitdown-service/`).
//! Este crate solo habla HTTP: no ejecuta código de conversión dentro de la aplicación. Protocolo:
//!
//! - `GET {base}/health`: cualquier respuesta 2xx significa «disponible».
//! - `POST {base}/convert`: cuerpo = bytes crudos del archivo; cabecera `X-Extension` con la extensión
//!   sin punto (`pdf`, `docx`…); respuesta JSON `{"markdown": "..."}`.
//!
//! Cualquier fallo (sin conexión, HTTP de error, respuesta no válida) se devuelve como error para que
//! el llamador caiga al convertidor offline.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Tiempo máximo para conectar con el servicio.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Tiempo máximo de la comprobación de disponibilidad.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Tiempo máximo de una conversión (archivos grandes incluidos).
pub const CONVERT_TIMEOUT: Duration = Duration::from_secs(180);
/// Tamaño máximo de un archivo enviado al servicio.
pub const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
/// Tamaño máximo de la respuesta aceptada.
pub const MAX_RESPONSE_BYTES: u64 = 32 * 1024 * 1024;

/// Motivo por el que el servicio MarkItDown no produjo un resultado.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum MarkItDownError {
    /// La dirección no es `http://` o `https://` con un host.
    #[error("endpoint no válido")]
    InvalidEndpoint,
    /// No hay conexión con el servicio (cerrado, sin red, tiempo agotado).
    #[error("servicio no disponible")]
    Unreachable,
    /// El servicio respondió con un código de error HTTP.
    #[error("el servicio respondió con HTTP {status}")]
    Rejected { status: u16 },
    /// La respuesta no es el JSON esperado.
    #[error("respuesta no válida del servicio")]
    BadResponse,
    /// La respuesta supera el límite.
    #[error("respuesta demasiado grande")]
    TooLarge,
    /// El archivo supera el límite de envío.
    #[error("archivo demasiado grande para enviar")]
    UploadTooLarge,
    /// No se pudo leer el archivo local.
    #[error("no se pudo leer el archivo")]
    ReadFile,
    /// No se pudo crear el cliente HTTP.
    #[error("no se pudo crear el cliente HTTP")]
    ClientSetup,
}

/// Normaliza el endpoint escrito por el usuario.
///
/// Vacío significa «no configurado» y devuelve `Ok("")`. Si no, debe ser `http://` o `https://` seguido de
/// un host, sin espacios. Se quita la barra final.
pub fn normalize_endpoint(raw: &str) -> Result<String, MarkItDownError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or(MarkItDownError::InvalidEndpoint)?;
    if trimmed.chars().any(char::is_whitespace) {
        return Err(MarkItDownError::InvalidEndpoint);
    }
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.starts_with(':') {
        return Err(MarkItDownError::InvalidEndpoint);
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

/// `true` si el endpoint apunta a este equipo (no se usa proxy).
fn is_loopback(base: &str) -> bool {
    let rest = base.split_once("://").map_or(base, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1") || host.ends_with(".localhost")
}

#[derive(Deserialize)]
struct Reply {
    markdown: String,
}

/// Cliente bloqueante (el convertidor corre en hilos de bloqueo).
#[derive(Clone, Debug)]
pub struct Client {
    base: String,
    http: reqwest::blocking::Client,
}

impl Client {
    /// Crea el cliente para un endpoint ya configurado.
    pub fn new(endpoint: &str) -> Result<Self, MarkItDownError> {
        let base = normalize_endpoint(endpoint)?;
        if base.is_empty() {
            return Err(MarkItDownError::InvalidEndpoint);
        }
        let http = build_http(&base)?;
        Ok(Self { base, http })
    }

    /// Comprueba que el servicio responde. Es la prueba de «hay conexión» antes de convertir.
    pub fn probe(&self) -> Result<(), MarkItDownError> {
        let resp = self
            .http
            .get(format!("{}/health", self.base))
            .timeout(PROBE_TIMEOUT)
            .send()
            .map_err(|_| MarkItDownError::Unreachable)?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(MarkItDownError::Rejected {
                status: resp.status().as_u16(),
            })
        }
    }

    /// Envía el archivo y devuelve el Markdown que produjo MarkItDown.
    pub fn convert(&self, bytes: &[u8], extension: &str) -> Result<String, MarkItDownError> {
        if bytes.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(MarkItDownError::UploadTooLarge);
        }
        let ext: String = extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase();
        let ext = if ext.is_empty() { "bin".to_string() } else { ext };
        let resp = self
            .http
            .post(format!("{}/convert", self.base))
            .timeout(CONVERT_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .header("X-Extension", ext)
            .body(bytes.to_vec())
            .send()
            .map_err(|_| MarkItDownError::Unreachable)?;
        if !resp.status().is_success() {
            return Err(MarkItDownError::Rejected {
                status: resp.status().as_u16(),
            });
        }
        let mut buf = Vec::new();
        resp.take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|_| MarkItDownError::BadResponse)?;
        if buf.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(MarkItDownError::TooLarge);
        }
        let reply: Reply = serde_json::from_slice(&buf).map_err(|_| MarkItDownError::BadResponse)?;
        Ok(reply.markdown)
    }
}

/// Cliente HTTP con TLS de rustls (ring) y el verificador de certificados del sistema, igual que el resto
/// del proyecto. Sin redirecciones: el texto del usuario no debe ir a otro servidor.
fn build_http(base: &str) -> Result<reqwest::blocking::Client, MarkItDownError> {
    // `ring` evita la cadena de compilación C de aws-lc-rs (mismo criterio que ac-translate).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier =
        rustls_platform_verifier::Verifier::new(provider.clone()).map_err(|_| MarkItDownError::ClientSetup)?;
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| MarkItDownError::ClientSetup)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let mut builder = reqwest::blocking::Client::builder()
        .tls_backend_preconfigured(tls)
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("AgentCompanion/", env!("CARGO_PKG_VERSION")));
    if is_loopback(base) {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| MarkItDownError::ClientSetup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Servidor de prueba de un solo hilo: atiende una conexión por respuesta y devuelve las cabeceras
    /// (en minúsculas) de cada petición recibida.
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut head = String::new();
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("line");
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().expect("len");
                    }
                    head.push_str(&lower);
                }
                let mut payload = vec![0u8; len];
                reader.read_exact(&mut payload).expect("body");
                seen.push(head);
                let reply = format!(
                    "HTTP/1.1 {status} TEST\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).expect("write");
            }
            seen
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn endpoint_rules() {
        assert_eq!(normalize_endpoint("  ").unwrap(), "");
        assert_eq!(
            normalize_endpoint("http://127.0.0.1:8765/").unwrap(),
            "http://127.0.0.1:8765"
        );
        assert_eq!(
            normalize_endpoint("https://md.example.org").unwrap(),
            "https://md.example.org"
        );
        assert_eq!(normalize_endpoint("ftp://x"), Err(MarkItDownError::InvalidEndpoint));
        assert_eq!(normalize_endpoint("http://"), Err(MarkItDownError::InvalidEndpoint));
        assert_eq!(normalize_endpoint("http://a b"), Err(MarkItDownError::InvalidEndpoint));
        assert_eq!(
            normalize_endpoint("http://:8765"),
            Err(MarkItDownError::InvalidEndpoint)
        );
        assert!(Client::new("").is_err());
    }

    #[test]
    fn loopback_detection() {
        assert!(is_loopback("http://localhost:8765"));
        assert!(is_loopback("http://127.0.0.1:8765/x"));
        assert!(is_loopback("http://[::1]:8765"));
        assert!(!is_loopback("https://md.example.org"));
    }

    #[test]
    fn probe_and_convert_roundtrip() {
        let (base, server) = serve(vec![(200, "{}"), (200, r##"{"markdown":"# Hola"}"##)]);
        let client = Client::new(&base).expect("client");
        client.probe().expect("probe ok");
        let md = client.convert(b"%PDF-1.4", ".PDF").expect("convert ok");
        assert_eq!(md, "# Hola");
        let seen = server.join().expect("server");
        assert!(seen[1].contains("x-extension: pdf"), "cabeceras: {}", seen[1]);
        assert!(seen[1].contains("content-type: application/octet-stream"));
    }

    #[test]
    fn unreachable_service_is_reported() {
        // Puerto libre: se reserva y se libera; nadie escucha en él.
        let port = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        let client = Client::new(&format!("http://127.0.0.1:{port}")).expect("client");
        assert_eq!(client.probe(), Err(MarkItDownError::Unreachable));
    }

    #[test]
    fn http_error_and_bad_json_are_reported() {
        let (base, server) = serve(vec![(500, "oops")]);
        let client = Client::new(&base).expect("client");
        assert_eq!(
            client.convert(b"x", "docx"),
            Err(MarkItDownError::Rejected { status: 500 })
        );
        server.join().expect("server");

        let (base, server) = serve(vec![(200, "no es json")]);
        let client = Client::new(&base).expect("client");
        assert_eq!(client.convert(b"x", "docx"), Err(MarkItDownError::BadResponse));
        server.join().expect("server");
    }

    #[test]
    fn extension_is_sanitized() {
        let (base, server) = serve(vec![(200, r#"{"markdown":""}"#)]);
        let client = Client::new(&base).expect("client");
        client.convert(b"x", "../../Pdf!").expect("convert ok");
        let seen = server.join().expect("server");
        assert!(seen[0].contains("x-extension: pdf"), "cabeceras: {}", seen[0]);
    }
}
