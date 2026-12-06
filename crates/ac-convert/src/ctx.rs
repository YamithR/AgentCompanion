//! Estado de una conversión: límites, cancelación, presupuesto ZIP y el informe.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::limit;
use crate::{ConvertError, FileReport, Limits, PdfTextSource};

pub(crate) struct Ctx<'a> {
    pub(crate) limits: Limits,
    pub(crate) pdf: Option<&'a dyn PdfTextSource>,
    pub(crate) report: FileReport,
    cancel: &'a AtomicBool,
    budget_used: u64,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(limits: Limits, pdf: Option<&'a dyn PdfTextSource>, cancel: &'a AtomicBool) -> Self {
        Self {
            limits,
            pdf,
            report: FileReport::default(),
            cancel,
            budget_used: 0,
        }
    }

    /// Devuelve `Cancelled` si el llamante pidió cancelar. Llamar entre unidades de trabajo.
    pub(crate) fn check(&self) -> Result<(), ConvertError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(ConvertError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn warn(&mut self, code: impl Into<String>) {
        self.report.warnings.push(code.into());
    }

    /// Suma bytes descomprimidos reales (no solo los declarados) al presupuesto del documento.
    pub(crate) fn add_bytes(&mut self, n: u64) -> Result<(), ConvertError> {
        self.budget_used = self.budget_used.saturating_add(n);
        if self.budget_used > self.limits.max_uncompressed_bytes {
            Err(limit("uncompressedBytes"))
        } else {
            Ok(())
        }
    }
}
