//! Resolución de recursos nativos (DLL y modelos).
//!
//! Layouts admitidos:
//! - **Instalado** (MSI): `<dir>\{ac-worker.exe, pdfium.dll, onnxruntime.dll}` y `<dir>\models\...`.
//! - **vendor/** (desarrollo, `cargo xtask fetch`): `<dir>\bin\{pdfium.dll, onnxruntime.dll}` y `<dir>\models\...`.
//!
//! `--resources <dir>` elige la raíz (por defecto, la carpeta del exe). Las DLL se buscan en `<dir>` y,
//! si no están, en `<dir>\bin`. `--bin-dir` / `--models-dir` fuerzan cada ruta por separado.
//! Todas las rutas se devuelven absolutas: nunca se depende del orden de búsqueda de DLL de Windows
//! (hay un `onnxruntime.dll` v1.0 en System32 en algunas máquinas).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub const ORT_DLL: &str = "onnxruntime.dll";
pub const PDFIUM_DLL: &str = "pdfium.dll";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resources {
    pub bin_dir: PathBuf,
    pub models_dir: PathBuf,
}

impl Resources {
    pub fn resolve(
        resources: Option<&Path>,
        bin_dir: Option<&Path>,
        models_dir: Option<&Path>,
        exe_dir: &Path,
    ) -> Result<Self> {
        let base = absolute(resources.unwrap_or(exe_dir))?;
        let bin_dir = match bin_dir {
            Some(b) => absolute(b)?,
            None if base.join(ORT_DLL).is_file() || base.join(PDFIUM_DLL).is_file() => base.clone(),
            None if base.join("bin").is_dir() => base.join("bin"),
            None => base.clone(),
        };
        let models_dir = match models_dir {
            Some(m) => absolute(m)?,
            None => base.join("models"),
        };
        Ok(Self { bin_dir, models_dir })
    }

    pub fn from_exe(resources: Option<&Path>, bin_dir: Option<&Path>, models_dir: Option<&Path>) -> Result<Self> {
        let exe = std::env::current_exe().context("current_exe")?;
        let exe_dir = exe.parent().context("exe sin carpeta")?.to_path_buf();
        Self::resolve(resources, bin_dir, models_dir, &exe_dir)
    }

    pub fn ort_dll(&self) -> PathBuf {
        self.bin_dir.join(ORT_DLL)
    }
    pub fn pdfium_dll(&self) -> PathBuf {
        self.bin_dir.join(PDFIUM_DLL)
    }
    pub fn ocr_dir(&self) -> PathBuf {
        self.models_dir.join("ocr")
    }
    /// Carpeta del modelo CTranslate2 para un par (`es-en`, `en-es`).
    pub fn mt_dir(&self, src: &str, tgt: &str) -> PathBuf {
        self.models_dir.join("mt").join(format!("{src}-{tgt}"))
    }
}

fn absolute(p: &Path) -> Result<PathBuf> {
    std::path::absolute(p).with_context(|| format!("ruta inválida: {}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_layout_uses_exe_dir() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(ORT_DLL), b"x").unwrap();
        let r = Resources::resolve(None, None, None, d.path()).unwrap();
        assert_eq!(r.bin_dir, d.path());
        assert_eq!(r.models_dir, d.path().join("models"));
        assert_eq!(r.mt_dir("es", "en"), d.path().join("models").join("mt").join("es-en"));
    }

    #[test]
    fn vendor_layout_detects_bin_subdir() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        let r = Resources::resolve(Some(d.path()), None, None, Path::new("C:\\nope")).unwrap();
        assert_eq!(r.bin_dir, d.path().join("bin"));
        assert_eq!(r.ort_dll(), d.path().join("bin").join(ORT_DLL));
        assert_eq!(r.ocr_dir(), d.path().join("models").join("ocr"));
    }

    #[test]
    fn explicit_overrides_win() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("b");
        let m = d.path().join("m");
        let r = Resources::resolve(Some(d.path()), Some(&b), Some(&m), d.path()).unwrap();
        assert_eq!(
            r,
            Resources {
                bin_dir: b,
                models_dir: m
            }
        );
    }

    #[test]
    fn relative_paths_become_absolute() {
        let r = Resources::resolve(Some(Path::new("vendor")), None, None, Path::new("C:\\x")).unwrap();
        assert!(r.bin_dir.is_absolute() && r.models_dir.is_absolute());
    }
}
