//! Traducción de AgentCompanion (fase 3).
//!
//! - [`lang`]: [`Lang`] (es/en), [`detect`] y [`resolve`] (con inversión automática en modo `auto`).
//! - [`segment`]: segmentación que conserva exactamente líneas, sangrías y viñetas; [`reassemble`].
//! - [`protect`]: [`TermProtector`] (términos del usuario + lista marítima) con marcadores `<n>`.
//! - [`engine`]: trait [`TranslateEngine`], [`SegmentBatch`], [`Translation`] y [`MockEngine`].
//! - [`chain`]: [`EngineChain`] online → offline con timeout total y *generation id* (NT-2, NT-3).
//! - [`online`]: [`online::GtxEngine`] (Google, sin clave; motor por defecto) y, fuera del flujo principal,
//!   [`online::DeepLEngine`] y [`online::AzureEngine`] (reqwest + rustls).
//! - [`secrets`]: claves en el Administrador de credenciales.
//! - [`history`]: historial JSONL con compactación.
//! - [`warnings`]: códigos de aviso y textos es/en.
//!
//! El motor **offline** se implementa fuera (app de escritorio, sobre el worker `mt`).

pub mod chain;
pub mod engine;
pub mod error;
pub mod history;
pub mod lang;
pub mod online;
pub mod protect;
pub mod secrets;
pub mod segment;
pub mod warnings;

pub use chain::{EngineChain, TranslateOutcome, TranslateRequest};
pub use engine::{MockEngine, SegmentBatch, TranslateEngine, Translation};
pub use error::{EngineId, TranslateError};
pub use history::{History, HistoryEntry};
pub use lang::{Lang, Resolution, detect, resolve};
pub use protect::{MaskMap, TermProtector};
pub use segment::{Segment, reassemble, segment};
