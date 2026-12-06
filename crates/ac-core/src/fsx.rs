//! Utilidades de sistema de archivos.

use std::hash::{BuildHasher, Hasher};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};

/// Intentos máximos para encontrar un nombre temporal libre (en la práctica basta con uno).
const TEMP_ATTEMPTS: usize = 16;

/// Contador de proceso: dos escrituras del mismo proceso nunca generan el mismo nombre temporal.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Nombre temporal único: `.<nombre>.<pid>.<contador>.<aleatorio>.tmp` en el mismo directorio.
/// El sufijo aleatorio sale de `RandomState` (semilla distinta por proceso y por llamada) mezclada con
/// la hora, sin depender de un crate. La unicidad real la garantiza `create_new` al crear el archivo.
fn temp_path(dir: &Path, file_name: &str, attempt: usize) -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(counter);
    h.write_u32(attempt as u32);
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    dir.join(format!(
        ".{file_name}.{}.{counter}.{:016x}.tmp",
        std::process::id(),
        h.finish()
    ))
}

/// Crea un archivo temporal nuevo (`create_new`): nunca comparte archivo con otro escritor.
fn create_temp(dir: &Path, file_name: &str) -> Result<(PathBuf, std::fs::File)> {
    for attempt in 0..TEMP_ATTEMPTS {
        let tmp = temp_path(dir, file_name, attempt);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("no se pudo crear {}", tmp.display())),
        }
    }
    anyhow::bail!("no se encontró un nombre temporal libre en {}", dir.display())
}

/// Escribe `bytes` en `path` de forma atómica: archivo temporal único en el mismo directorio,
/// `fsync` y renombrado. Un fallo a mitad de escritura nunca deja el archivo truncado, y el
/// temporal se borra si algo falla.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("la ruta no tiene directorio padre")?;
    std::fs::create_dir_all(dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
    let file_name = path
        .file_name()
        .context("ruta sin nombre de archivo")?
        .to_string_lossy()
        .into_owned();
    let (tmp, mut f) = create_temp(dir, &file_name)?;
    let written = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).context("no se pudo escribir el temporal");
    }
    // En Windows `rename` reemplaza el destino si existe (MoveFileExW con REPLACE_EXISTING).
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("no se pudo reemplazar {}", path.display()));
    }
    Ok(())
}

/// Como [`write_atomic`], pero **nunca reemplaza**: si `path` ya existe (también si aparece durante la
/// escritura, lo cree quien lo cree) devuelve un error cuyo origen es `io::ErrorKind::AlreadyExists` y
/// deja el archivo ajeno intacto. La comprobación y la publicación son un único paso: `hard_link` falla
/// si el destino existe. Sin enlaces duros (FAT, algunos recursos de red) se usa creación exclusiva
/// (`create_new`): sigue sin reemplazar, pero sin el paso atómico de renombrado.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("la ruta no tiene directorio padre")?;
    std::fs::create_dir_all(dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
    let file_name = path
        .file_name()
        .context("ruta sin nombre de archivo")?
        .to_string_lossy()
        .into_owned();
    let (tmp, mut f) = create_temp(dir, &file_name)?;
    let written = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).context("no se pudo escribir el temporal");
    }
    let published = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match published {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            Err(anyhow::Error::new(e)).with_context(|| format!("ya existe {}", path.display()))
        }
        Err(_) => create_exclusive(path, bytes),
    }
}

/// Creación exclusiva con escritura y `fsync`; si algo falla tras crear el archivo, se borra.
fn create_exclusive(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("ya existe o no se pudo crear {}", path.display()))?;
    let written = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(path);
        return Err(e).with_context(|| format!("no se pudo escribir {}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn writes_and_replaces() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub").join("a.json");
        write_atomic(&p, b"uno").unwrap();
        write_atomic(&p, b"dos").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"dos");
        assert!(leftovers(p.parent().unwrap()).is_empty());
    }

    #[test]
    fn temp_names_are_unique_per_call() {
        let d = tempfile::tempdir().unwrap();
        let names: std::collections::HashSet<_> = (0..500)
            .map(|i| temp_path(d.path(), "a.json", i % 3).display().to_string())
            .collect();
        assert_eq!(names.len(), 500);
        let pid = std::process::id().to_string();
        assert!(names.iter().all(|n| n.contains(&pid)));
    }

    #[test]
    fn existing_temp_name_is_never_reused() {
        // Un temporal ajeno ya existente no se toma: `create_new` obliga a elegir otro nombre.
        let d = tempfile::tempdir().unwrap();
        let (first, _f) = create_temp(d.path(), "x.md").unwrap();
        let (second, _g) = create_temp(d.path(), "x.md").unwrap();
        assert_ne!(first, second);
        assert!(first.exists() && second.exists());
    }

    #[test]
    fn write_new_creates_and_never_replaces() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("nota.md");
        write_new(&p, b"uno").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"uno");
        // Un archivo ajeno que aparece después (otro programa) no se pisa.
        let err = write_new(&p, b"dos").unwrap_err();
        let io = err.downcast_ref::<std::io::Error>().expect("io::Error en la cadena");
        assert_eq!(io.kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&p).unwrap(), b"uno");
        assert!(leftovers(d.path()).is_empty());
    }

    #[test]
    fn write_new_fallback_refuses_existing_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("ajeno.md");
        std::fs::write(&p, b"mio").unwrap();
        assert!(create_exclusive(&p, b"otro").is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"mio");
        let q = d.path().join("nuevo.md");
        create_exclusive(&q, b"ok").unwrap();
        assert_eq!(std::fs::read(&q).unwrap(), b"ok");
    }

    #[test]
    fn concurrent_writers_never_leave_partial_or_temp_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("shared.md");
        std::thread::scope(|s| {
            for t in 0..8 {
                let p = p.clone();
                s.spawn(move || {
                    for i in 0..25 {
                        let body = format!("hilo-{t}-{i}").repeat(64);
                        write_atomic(&p, body.as_bytes()).unwrap();
                    }
                });
            }
        });
        // El contenido final es exactamente uno de los cuerpos escritos (nunca una mezcla).
        let content = std::fs::read_to_string(&p).unwrap();
        let valid = (0..8).any(|t| (0..25).any(|i| format!("hilo-{t}-{i}").repeat(64) == content));
        assert!(valid, "contenido mezclado o truncado");
        assert!(leftovers(d.path()).is_empty());
    }
}
