//! Utilidades de sistema de archivos.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

/// Escribe `bytes` en `path` de forma atómica: archivo temporal en el mismo directorio,
/// `fsync` y renombrado. Un fallo a mitad de escritura nunca deja el archivo truncado.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("la ruta no tiene directorio padre")?;
    std::fs::create_dir_all(dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
    let file_name = path
        .file_name()
        .context("ruta sin nombre de archivo")?
        .to_string_lossy();
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp).with_context(|| format!("no se pudo crear {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    // En Windows `rename` reemplaza el destino si existe (MoveFileExW con REPLACE_EXISTING).
    std::fs::rename(&tmp, path).with_context(|| format!("no se pudo reemplazar {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_replaces() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub").join("a.json");
        write_atomic(&p, b"uno").unwrap();
        write_atomic(&p, b"dos").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"dos");
        let leftovers: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
