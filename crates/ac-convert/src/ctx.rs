//! Estado de una conversión: límites, cancelación, presupuesto ZIP y el informe.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::limit;
use crate::{ConvertError, FileReport, Limits, OcrSource, PdfTextSource};

pub(crate) struct Ctx<'a> {
    pub(crate) limits: Limits,
    pub(crate) pdf: Option<&'a dyn PdfTextSource>,
    pub(crate) ocr: Option<&'a dyn OcrSource>,
    pub(crate) ocr_embedded: bool,
    pub(crate) report: FileReport,
    /// Llamadas `image_text` hechas para imágenes embebidas (tope por documento).
    pub(crate) ocr_calls: u32,
    /// `true` tras un `OcrUnavailable` del motor: no se vuelve a pedir OCR en el documento.
    pub(crate) ocr_disabled: bool,
    /// `true` una vez emitido `imagesSkipped:<n>` (el resumen se emite una sola vez por documento).
    skipped_reported: bool,
    cancel: &'a AtomicBool,
    budget_used: u64,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(
        limits: Limits,
        pdf: Option<&'a dyn PdfTextSource>,
        ocr: Option<&'a dyn OcrSource>,
        ocr_embedded: bool,
        cancel: &'a AtomicBool,
    ) -> Self {
        Self {
            limits,
            pdf,
            ocr,
            ocr_embedded,
            report: FileReport::default(),
            ocr_calls: 0,
            ocr_disabled: false,
            skipped_reported: false,
            cancel,
            budget_used: 0,
        }
    }

    /// `true` si hay motor OCR, se pidió OCR de imágenes embebidas (DOCX, PPTX, hojas) y el motor
    /// no ha respondido `OcrUnavailable` en este documento.
    pub(crate) fn embedded_ocr(&self) -> bool {
        self.ocr.is_some() && self.ocr_embedded && !self.ocr_disabled
    }

    /// Cierre del documento: emite `imagesSkipped:<n>` si hubo imágenes omitidas. Es idempotente.
    pub(crate) fn close_images(&mut self) {
        if self.skipped_reported || self.report.images_skipped == 0 {
            return;
        }
        self.skipped_reported = true;
        let n = self.report.images_skipped;
        self.warn(format!("imagesSkipped:{n}"));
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
