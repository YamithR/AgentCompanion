//! Límites de seguridad. Todo documento es entrada no confiable.

use serde::{Deserialize, Serialize};

const MIB: u64 = 1024 * 1024;

/// Límites configurables. Los valores por defecto están pensados para documentos de oficina.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// Tamaño máximo del archivo de entrada (200 MiB).
    pub max_input_bytes: u64,
    /// Número máximo de entradas en un ZIP (DOCX, PPTX, XLSX, ODS).
    pub max_zip_entries: usize,
    /// Suma máxima de bytes descomprimidos declarados y leídos (512 MiB). Protege contra zip bombs.
    pub max_uncompressed_bytes: u64,
    /// Tamaño máximo de un XML descomprimido o de un XML de entrada (64 MiB).
    pub max_xml_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 200 * MIB,
            max_zip_entries: 10_000,
            max_uncompressed_bytes: 512 * MIB,
            max_xml_bytes: 64 * MIB,
        }
    }
}

/// Profundidad máxima de elementos XML (evita pilas enormes).
pub(crate) const MAX_XML_DEPTH: usize = 256;
/// Profundidad máxima de elementos HTML. htmd recurre una vez por nivel, así que sin este tope
/// un HTML anidado agota la pila del proceso (no es un error recuperable).
pub(crate) const MAX_HTML_DEPTH: usize = 256;
/// Pila reservada para la conversión HTML (hilo dedicado; la reserva es virtual en Windows).
pub(crate) const HTML_STACK_BYTES: usize = 64 * MIB as usize;
/// Número máximo de nodos XML por documento.
pub(crate) const MAX_XML_NODES: usize = 4_000_000;
/// Tamaño máximo del texto generado para JSON y XML (se trunca con aviso).
pub(crate) const MAX_STRUCTURED_OUTPUT: usize = 4 * MIB as usize;
/// Páginas máximas de un PDF.
pub(crate) const MAX_PDF_PAGES: u32 = 5_000;
