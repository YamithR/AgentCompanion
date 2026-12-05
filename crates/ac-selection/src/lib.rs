//! Captura del texto seleccionado en la aplicación en primer plano (Windows).
//!
//! Flujo de [`capture_selection`] (plan aprobado, sección «Captura del texto seleccionado»):
//! 1. Si la ventana objetivo tiene un nivel de integridad mayor que el nuestro (p. ej. corre como
//!    administrador y nosotros no), UIPI bloquea tanto UI Automation como `SendInput`: se devuelve
//!    [`SelectionError::ElevatedTarget`] en vez de fallar en silencio.
//! 2. Se espera a que se suelten físicamente Ctrl, Alt, Shift y Win (`GetAsyncKeyState`), porque el
//!    atajo (Ctrl+Alt+T) sigue pulsado cuando llega el evento.
//! 3. UI Automation (`TextPattern.GetSelection`) en un hilo MTA **dedicado** con timeout: si el hilo
//!    no contesta a tiempo se abandona; nunca bloquea al llamador más de `uia_timeout`.
//! 4. Caída al portapapeles: se guarda (todos los formatos HGLOBAL: texto, HTML, RTF, imagen, archivos,
//!    formatos propios de Excel/Explorador…; con plazo, por el *delayed rendering*), se envía Ctrl+C con
//!    `SendInput` **sin vaciar antes**, se consulta `GetClipboardSequenceNumber` hasta que cambie, se lee
//!    `CF_UNICODETEXT` y se **restaura** el contenido original marcándolo para que no entre en el
//!    historial de Win+V. Si la app no copia nada, el portapapeles no se toca. Un hilo guardián (que no
//!    bloquea) reintenta la restauración si otro programa tenía el portapapeles abierto, deshace una copia
//!    tardía de la app objetivo y quita del historial de Win+V la copia que hizo la app (mejor esfuerzo:
//!    un monitor de terceros o la nube pueden verla durante ese instante).
//!
//! Todas las funciones son bloqueantes: la app de escritorio debe llamarlas desde un hilo de
//! bloqueo (p. ej. `tauri::async_runtime::spawn_blocking`). El código nativo solo existe con
//! `cfg(windows)`; en otras plataformas las funciones devuelven un error/`None`.

mod logic;
#[cfg(windows)]
mod win;

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Opciones de [`capture_selection`]. `Default` da los valores del plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOptions {
    /// Máximo que se espera a que se suelten las teclas modificadoras (300 ms).
    pub modifier_release_timeout: Duration,
    /// Máximo que se espera al hilo de UI Automation (250 ms).
    pub uia_timeout: Duration,
    /// Máximo que se espera a que la app objetivo copie tras Ctrl+C (400 ms).
    pub clipboard_timeout: Duration,
    /// Si UI Automation no da texto, intentar Ctrl+C con guardado/restauración del portapapeles.
    pub allow_clipboard_fallback: bool,
    /// Saltar UI Automation e ir directo al portapapeles (diagnóstico y pruebas). Por defecto `false`.
    pub skip_uia: bool,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            modifier_release_timeout: Duration::from_millis(300),
            uia_timeout: Duration::from_millis(250),
            clipboard_timeout: Duration::from_millis(400),
            allow_clipboard_fallback: true,
            skip_uia: false,
        }
    }
}

/// Método con el que se obtuvo el texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    /// UI Automation `TextPattern.GetSelection`.
    Uia,
    /// Ctrl+C simulado con guardado y restauración del portapapeles.
    Clipboard,
}

/// Texto capturado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Captured {
    pub text: String,
    pub method: Method,
    /// Nombre del ejecutable de la ventana en primer plano (p. ej. `notepad.exe`), si se pudo leer.
    pub source_process: Option<String>,
    /// La ventana objetivo corre elevada (solo puede ser `true` si nosotros también lo estamos).
    pub elevated_target: bool,
}

/// Error de captura. Se serializa como `{"kind": "nothingSelected"}` o
/// `{"kind": "internal", "detail": "..."}` para que la UI lo traduzca con i18n.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum SelectionError {
    /// No hay texto seleccionado (o la app no expone la selección ni responde a Ctrl+C).
    #[error("no hay texto seleccionado")]
    NothingSelected,
    /// La ventana objetivo tiene más privilegios que nosotros (UIPI): no se puede leer.
    #[error("la ventana objetivo se ejecuta como administrador")]
    ElevatedTarget,
    /// UI Automation no contestó a tiempo y la caída al portapapeles está desactivada.
    #[error("tiempo de espera agotado")]
    Timeout,
    /// Otro proceso mantiene abierto el portapapeles.
    #[error("el portapapeles está ocupado por otro programa")]
    ClipboardBusy,
    #[error("error interno: {0}")]
    Internal(String),
}

/// Rectángulo en coordenadas de pantalla (píxeles físicos si el proceso es *per-monitor DPI aware*,
/// como la app Tauri).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// `true` si es el rectángulo del cursor de texto (caret); `false` si es la ventana entera.
    pub is_caret: bool,
}

/// Captura el texto seleccionado en la aplicación en primer plano. Bloqueante: en el peor caso
/// tarda aproximadamente `modifier_release_timeout + uia_timeout` + 0,8 s (plazo para guardar el
/// portapapeles) + `clipboard_timeout` + los reintentos de apertura del portapapeles (≈ 0,3 s de lectura y
/// 1 s de restauración): ≈ 3 s con los valores por defecto. Lo habitual es mucho menos (UIA contesta en
/// milisegundos). La restauración diferida y la limpieza del historial siguen en un hilo aparte.
pub fn capture_selection(opts: &CaptureOptions) -> Result<Captured, SelectionError> {
    #[cfg(windows)]
    {
        win::capture(opts)
    }
    #[cfg(not(windows))]
    {
        let _ = opts;
        Err(SelectionError::Internal("plataforma no soportada".into()))
    }
}

/// Rectángulo para colocar el popup: el caret de la ventana en primer plano si la app usa el caret
/// del sistema (`GetGUIThreadInfo`), si no la ventana entera. `None` si no hay ventana en primer plano.
pub fn foreground_window_rect() -> Option<Rect> {
    #[cfg(windows)]
    {
        win::foreground_window_rect()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Nombre del ejecutable de la ventana en primer plano (p. ej. `notepad.exe`), para diagnóstico o
/// reglas por aplicación. `None` si no hay ventana o no se puede leer el proceso.
pub fn foreground_process_name() -> Option<String> {
    #[cfg(windows)]
    {
        win::foreground_process_name()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_match_plan() {
        let o = CaptureOptions::default();
        assert_eq!(o.modifier_release_timeout, Duration::from_millis(300));
        assert_eq!(o.uia_timeout, Duration::from_millis(250));
        assert_eq!(o.clipboard_timeout, Duration::from_millis(400));
        assert!(o.allow_clipboard_fallback);
        assert!(!o.skip_uia);
    }

    #[test]
    fn error_serializes_with_kind_tag() {
        let j = serde_json::to_value(SelectionError::ElevatedTarget).unwrap();
        assert_eq!(j, serde_json::json!({"kind": "elevatedTarget"}));
        let j = serde_json::to_value(SelectionError::NothingSelected).unwrap();
        assert_eq!(j, serde_json::json!({"kind": "nothingSelected"}));
        let j = serde_json::to_value(SelectionError::Internal("x".into())).unwrap();
        assert_eq!(j, serde_json::json!({"kind": "internal", "detail": "x"}));
        let back: SelectionError = serde_json::from_value(j).unwrap();
        assert_eq!(back, SelectionError::Internal("x".into()));
    }

    #[test]
    fn captured_serializes_camel_case() {
        let c = Captured {
            text: "hola".into(),
            method: Method::Clipboard,
            source_process: Some("notepad.exe".into()),
            elevated_target: false,
        };
        let j = serde_json::to_value(&c).unwrap();
        assert_eq!(
            j,
            serde_json::json!({"text": "hola", "method": "clipboard", "sourceProcess": "notepad.exe", "elevatedTarget": false})
        );
    }
}
