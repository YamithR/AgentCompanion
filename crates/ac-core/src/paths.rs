//! Rutas de datos de la aplicación. Nunca se escribe en la carpeta de instalación.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Conjunto de rutas de datos de la aplicación.
#[derive(Debug, Clone)]
pub struct AppPaths {
    /// `%APPDATA%\AgentCompanion` (roaming): configuración.
    pub config_dir: PathBuf,
    /// `%LOCALAPPDATA%\AgentCompanion` (local): logs, historial, caché, temporales.
    pub local_dir: PathBuf,
}

impl AppPaths {
    /// Rutas estándar del usuario actual.
    pub fn resolve() -> Result<Self> {
        let dirs = directories::BaseDirs::new().context("no se pudo resolver el directorio del usuario")?;
        Ok(Self::with_roots(dirs.config_dir(), dirs.data_local_dir()))
    }

    /// Rutas bajo raíces arbitrarias (pruebas o modo portátil).
    pub fn with_roots(config_root: &Path, local_root: &Path) -> Self {
        Self {
            config_dir: config_root.join(crate::PRODUCT_NAME),
            local_dir: local_root.join(crate::PRODUCT_NAME),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.local_dir.join("logs")
    }
    pub fn history_dir(&self) -> PathBuf {
        self.local_dir.join("history")
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.local_dir.join("cache")
    }
    pub fn temp_dir(&self) -> PathBuf {
        self.local_dir.join("tmp")
    }

    /// Crea todos los directorios si no existen.
    pub fn ensure(&self) -> Result<()> {
        for d in [
            self.config_dir.clone(),
            self.logs_dir(),
            self.history_dir(),
            self.cache_dir(),
            self.temp_dir(),
        ] {
            std::fs::create_dir_all(&d).with_context(|| format!("no se pudo crear {}", d.display()))?;
        }
        Ok(())
    }
}
