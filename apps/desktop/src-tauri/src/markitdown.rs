//! Comando de Ajustes para comprobar el servicio MarkItDown («Probar conexión»).
//!
//! La conversión real la hace `converter.rs` al arrancar cada trabajo; aquí solo se comprueba que el
//! endpoint responde, en un hilo de bloqueo para no ocupar la interfaz.

use ac_markitdown::{Client, MarkItDownError};
use serde::Serialize;

/// Resultado de la prueba de conexión.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkItDownProbe {
    /// `true` si el servicio respondió a `/health`.
    pub reachable: bool,
    /// Motivo cuando no responde (`MarkItDownError` serializado), para mostrar un aviso concreto.
    pub error: Option<MarkItDownError>,
}

/// Prueba el endpoint dado (sin guardarlo). Un endpoint vacío o inválido es un error de entrada, no una
/// prueba fallida.
#[tauri::command]
pub async fn markitdown_probe(endpoint: String) -> Result<MarkItDownProbe, MarkItDownError> {
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        // Vacío = servicio local del instalador (se arranca para probarlo).
        let endpoint = if endpoint.trim().is_empty() {
            crate::markitdown_service::ensure_local(crate::markitdown_service::START_TIMEOUT)
                .ok_or(MarkItDownError::InvalidEndpoint)?
        } else {
            endpoint
        };
        Client::new(&endpoint).and_then(|c| c.probe())
    })
    .await
    .map_err(|_| MarkItDownError::ClientSetup)?;
    match outcome {
        Ok(()) => Ok(MarkItDownProbe {
            reachable: true,
            error: None,
        }),
        Err(MarkItDownError::InvalidEndpoint) => Err(MarkItDownError::InvalidEndpoint),
        Err(e) => Ok(MarkItDownProbe {
            reachable: false,
            error: Some(e),
        }),
    }
}
