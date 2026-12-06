//! Selección de motor: PP-OCRv6 (vía `ac-worker --role ocr`) o Windows.Media.Ocr.

use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::manifest::{Item, Source};
#[cfg(windows)]
use crate::winocr::WinOcr;
use crate::worker::Worker;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Paddle,
    WinOcr,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "paddle" => Ok(Self::Paddle),
            "winocr" => Ok(Self::WinOcr),
            other => bail!("motor desconocido '{other}' (usa paddle o winocr)"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paddle => "paddle",
            Self::WinOcr => "winocr",
        }
    }
}

pub struct Runner {
    kind: Kind,
    worker: Option<Worker>,
    dpi: f32,
    #[cfg(windows)]
    winocr: WinOcr,
    scratch: PathBuf,
}

impl Runner {
    /// Paddle exige `worker` y `resources`. WinOCR solo necesita `worker` si hay PDF (para renderizar).
    pub fn new(kind: Kind, worker: Option<&Path>, resources: Option<&Path>, dpi: f32, out: &Path) -> Result<Self> {
        let scratch = out.join("scratch");
        std::fs::create_dir_all(&scratch)?;
        let worker = match (worker, resources) {
            (Some(exe), Some(res)) => {
                let log = File::create(out.join("worker.log")).context("worker.log")?;
                Some(Worker::spawn(exe, res, log)?)
            }
            _ if kind == Kind::Paddle => {
                bail!("--engine paddle requiere --worker <ac-worker.exe> y --resources <dir>")
            }
            _ => None,
        };
        #[cfg(not(windows))]
        if kind == Kind::WinOcr {
            bail!("Windows.Media.Ocr solo existe en Windows");
        }
        Ok(Self {
            kind,
            worker,
            dpi,
            #[cfg(windows)]
            winocr: WinOcr::new(),
            scratch,
        })
    }

    /// Ejecuta el motor sobre un ítem y devuelve el texto reconocido.
    /// `index` es la posición del ítem en el manifiesto (0-based); da nombres de fichero temporales únicos.
    pub fn recognize(&mut self, index: usize, item: &Item) -> Result<String> {
        match self.kind {
            Kind::Paddle => {
                let w = self.worker.as_mut().context("worker no iniciado")?;
                match &item.source {
                    Source::Image(p) => w.ocr_image(p),
                    Source::Pdf { path, page0 } => w.ocr_pdf_page(path, *page0, self.dpi),
                }
            }
            Kind::WinOcr => {
                let image = match &item.source {
                    Source::Image(p) => p.clone(),
                    Source::Pdf { path, page0 } => {
                        let w = self
                            .worker
                            .as_mut()
                            .context("PDF con winocr requiere --worker y --resources")?;
                        // Nombre por índice: sin colisiones y sin nombres reservados de Windows.
                        let png = self.scratch.join(format!("{:04}.png", index + 1));
                        w.pdf_render(path, *page0, self.dpi, &png)?
                    }
                };
                self.winocr_image(&item.language, &image)
            }
        }
    }

    #[cfg(windows)]
    fn winocr_image(&mut self, lang: &str, image: &Path) -> Result<String> {
        self.winocr.recognize(lang, image)
    }

    #[cfg(not(windows))]
    fn winocr_image(&mut self, _lang: &str, _image: &Path) -> Result<String> {
        bail!("Windows.Media.Ocr solo existe en Windows")
    }
}

/// Nombre de fichero seguro a partir del id del ítem.
pub fn sanitize(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_names() {
        assert_eq!(Kind::parse("paddle").unwrap(), Kind::Paddle);
        assert_eq!(Kind::parse("winocr").unwrap(), Kind::WinOcr);
        assert!(Kind::parse("tesseract").is_err());
    }

    #[test]
    fn sanitize_keeps_ids_filename_safe() {
        assert_eq!(sanitize("es/01 BL:2026"), "es_01_BL_2026");
        assert_eq!(sanitize("ñ-ok_1"), "ñ-ok_1");
    }
}
