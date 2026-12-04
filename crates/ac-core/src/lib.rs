//! Núcleo compartido de AgentCompanion.
//!
//! - [`paths`]: ubicaciones de datos (`%APPDATA%` para configuración, `%LOCALAPPDATA%` para logs/caché/historial).
//! - [`settings`]: configuración tipada y versionada con migraciones y escritura atómica.
//! - [`fsx`]: utilidades de sistema de archivos (escritura atómica).
//! - [`logging`]: tracing a archivo con rotación diaria y retención, más panic hook.
//! - [`i18n`]: textos nativos (bandeja, diálogos) en español e inglés.
//! - [`legacy`]: importación de la configuración de ClipNotes (Electron).

pub mod fsx;
pub mod i18n;
pub mod legacy;
pub mod logging;
pub mod paths;
pub mod settings;

pub use settings::{Settings, SettingsStore};

/// Nombre visible del producto.
pub const PRODUCT_NAME: &str = "AgentCompanion";
/// Versión del producto (la del workspace).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
