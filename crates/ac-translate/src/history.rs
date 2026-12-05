//! Historial de traducciones: JSONL de solo anexado en `history_dir()/translations.jsonl`, compactado
//! periódicamente (escritura atómica) a las últimas `history_size` entradas. Las líneas corruptas se
//! omiten, nunca son fatales.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::error::EngineId;
use crate::lang::Lang;

pub const FILE_NAME: &str = "translations.jsonl";
/// Máximo de caracteres guardados de entrada y de salida.
pub const MAX_CHARS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub ts_ms: u64,
    pub src: Lang,
    pub tgt: Lang,
    pub engine: EngineId,
    pub input: String,
    pub output: String,
    /// La entrada o la salida se recortó a [`MAX_CHARS`] (el texto guardado está incompleto). Las líneas
    /// antiguas sin este campo se leen como `false`.
    #[serde(default)]
    pub truncated: bool,
}

impl HistoryEntry {
    /// Entrada con la hora actual y textos truncados a [`MAX_CHARS`] (marcada con `truncated`).
    pub fn now(src: Lang, tgt: Lang, engine: EngineId, input: &str, output: &str) -> Self {
        let ts_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            ts_ms,
            src,
            tgt,
            engine,
            input: truncate(input),
            output: truncate(output),
            truncated: input.chars().nth(MAX_CHARS).is_some() || output.chars().nth(MAX_CHARS).is_some(),
        }
    }
}

fn truncate(s: &str) -> String {
    match s.char_indices().nth(MAX_CHARS) {
        Some((b, _)) => s[..b].to_string(),
        None => s.to_string(),
    }
}

struct Inner {
    cap: usize,
    /// Líneas en el archivo (estimación tras abrir/compactar + anexados).
    lines: usize,
}

/// Historial de traducciones. Seguro entre hilos.
pub struct History {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl std::fmt::Debug for History {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("History")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl History {
    /// Historial en `paths.history_dir()`.
    pub fn new(paths: &ac_core::paths::AppPaths, cap: u32) -> Self {
        Self::open(&paths.history_dir(), cap)
    }

    /// Historial en `dir/translations.jsonl` con capacidad `cap` (0 = desactivado).
    pub fn open(dir: &Path, cap: u32) -> Self {
        let path = dir.join(FILE_NAME);
        // Copias temporales de compactaciones interrumpidas (contienen texto del usuario en claro).
        remove_temp_files(dir);
        let lines = count_lines(&path);
        Self {
            path,
            inner: Mutex::new(Inner {
                cap: cap as usize,
                lines,
            }),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Cambia la capacidad (p. ej. al guardar la configuración) y compacta si hace falta.
    pub fn set_capacity(&self, cap: u32) -> Result<()> {
        let mut g = self.lock()?;
        g.cap = cap as usize;
        if g.cap == 0 {
            drop(g);
            return self.clear();
        }
        if g.lines > g.cap {
            self.compact_locked(&mut g)?;
        }
        Ok(())
    }

    /// Anexa una entrada. Con capacidad 0 no hace nada. Compacta cuando el archivo supera el doble de
    /// la capacidad (mínimo 20 líneas de margen), así la escritura normal es solo un `append`.
    pub fn append(&self, entry: &HistoryEntry) -> Result<()> {
        let mut g = self.lock()?;
        if g.cap == 0 {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
        }
        let mut line = serde_json::to_string(entry)?;
        line.push('\n');
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("no se pudo abrir {}", self.path.display()))?;
        f.write_all(line.as_bytes())?;
        g.lines += 1;
        if g.lines > (g.cap * 2).max(g.cap + 20) {
            self.compact_locked(&mut g)?;
        }
        Ok(())
    }

    /// Las `n` entradas más recientes, de la más nueva a la más antigua (respetando la capacidad).
    pub fn load_recent(&self, n: usize) -> Vec<HistoryEntry> {
        let cap = self.lock().map(|g| g.cap).unwrap_or(0);
        let mut all = read_entries(&self.path);
        let keep = n.min(cap).min(all.len());
        let mut recent = all.split_off(all.len() - keep);
        recent.reverse();
        recent
    }

    /// Borra todo el historial.
    pub fn clear(&self) -> Result<()> {
        let mut g = self.lock()?;
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("no se pudo borrar {}", self.path.display())),
        }
        g.lines = 0;
        if let Some(dir) = self.path.parent() {
            remove_temp_files(dir);
        }
        Ok(())
    }

    /// Reescribe el archivo con las últimas `cap` entradas válidas.
    pub fn compact(&self) -> Result<()> {
        let mut g = self.lock()?;
        self.compact_locked(&mut g)
    }

    fn compact_locked(&self, g: &mut Inner) -> Result<()> {
        let mut all = read_entries(&self.path);
        if all.len() > g.cap {
            all.drain(..all.len() - g.cap);
        }
        let mut buf = String::new();
        for e in &all {
            buf.push_str(&serde_json::to_string(e)?);
            buf.push('\n');
        }
        if let Err(e) = ac_core::fsx::write_atomic(&self.path, buf.as_bytes()) {
            // Si falló el `rename`, la copia temporal (con todo el historial) no debe quedarse en disco.
            if let Some(dir) = self.path.parent() {
                remove_temp_files(dir);
            }
            return Err(e);
        }
        g.lines = all.len();
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>> {
        self.inner
            .lock()
            .map_err(|_| anyhow::anyhow!("historial: mutex envenenado"))
    }
}

/// `true` para `.translations.jsonl.<pid>.tmp` (nombre que usa `ac_core::fsx::write_atomic`).
fn is_temp_name(name: &str) -> bool {
    name.strip_prefix(&format!(".{FILE_NAME}."))
        .is_some_and(|rest| rest.ends_with(".tmp"))
}

/// Borra las copias temporales de compactación (de cualquier PID) en `dir`. Mejor esfuerzo.
fn remove_temp_files(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(is_temp_name)
            && let Err(e) = std::fs::remove_file(entry.path())
        {
            tracing::warn!(error = %e, "historial: no se pudo borrar una copia temporal");
        }
    }
}

fn count_lines(path: &Path) -> usize {
    std::fs::File::open(path)
        .map(|f| BufReader::new(f).lines().count())
        .unwrap_or(0)
}

/// Lee las entradas válidas; omite líneas corruptas o no UTF-8.
fn read_entries(path: &Path) -> Vec<HistoryEntry> {
    let Ok(f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for line in BufReader::new(f).split(b'\n') {
        let Ok(line) = line else { break };
        let Ok(s) = std::str::from_utf8(&line) else {
            skipped += 1;
            continue;
        };
        let s = s.trim();
        if s.is_empty() {
            continue;
        }
        match serde_json::from_str::<HistoryEntry>(s) {
            Ok(e) => out.push(e),
            Err(_) => skipped += 1,
        }
    }
    if skipped > 0 {
        tracing::warn!(skipped, "historial: líneas corruptas omitidas");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(i: usize) -> HistoryEntry {
        HistoryEntry {
            ts_ms: i as u64,
            src: Lang::Es,
            tgt: Lang::En,
            engine: EngineId::Offline,
            input: format!("entrada {i}"),
            output: format!("output {i}"),
            truncated: false,
        }
    }

    #[test]
    fn append_load_and_cap() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(d.path(), 5);
        for i in 0..100 {
            h.append(&e(i)).unwrap();
        }
        let recent = h.load_recent(10);
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0].ts_ms, 99);
        assert_eq!(recent[4].ts_ms, 95);
        // El archivo nunca supera cap + margen.
        assert!(count_lines(h.path()) <= 25, "{}", count_lines(h.path()));
        h.compact().unwrap();
        assert_eq!(count_lines(h.path()), 5);
        // Reabrir conserva.
        let h2 = History::open(d.path(), 5);
        assert_eq!(
            h2.load_recent(2).iter().map(|x| x.ts_ms).collect::<Vec<_>>(),
            vec![99, 98]
        );
    }

    #[test]
    fn corrupt_lines_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(d.path(), 50);
        h.append(&e(1)).unwrap();
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(h.path()).unwrap();
            f.write_all(b"{no es json\n\xff\xfe\n\n{\"tsMs\":1}\n").unwrap();
        }
        h.append(&e(2)).unwrap();
        let r = h.load_recent(10);
        assert_eq!(r.iter().map(|x| x.ts_ms).collect::<Vec<_>>(), vec![2, 1]);
        h.compact().unwrap();
        assert_eq!(count_lines(h.path()), 2);
    }

    #[test]
    fn truncates_and_clears() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(d.path(), 10);
        let long = "ñ".repeat(5000);
        let entry = HistoryEntry::now(Lang::Es, Lang::En, EngineId::Deepl, &long, "x");
        assert_eq!(entry.input.chars().count(), MAX_CHARS);
        assert!(entry.truncated);
        h.append(&entry).unwrap();
        let loaded = &h.load_recent(1)[0];
        assert_eq!(loaded.input.chars().count(), MAX_CHARS);
        assert!(loaded.truncated, "la marca de recorte se conserva en disco");
        // Exactamente MAX_CHARS no se recorta; la salida larga también marca la entrada.
        let exact = "a".repeat(MAX_CHARS);
        assert!(!HistoryEntry::now(Lang::Es, Lang::En, EngineId::Offline, &exact, &exact).truncated);
        assert!(HistoryEntry::now(Lang::Es, Lang::En, EngineId::Offline, "x", &long).truncated);
        // Líneas antiguas sin el campo: no recortadas.
        let old: HistoryEntry = serde_json::from_str(
            r#"{"tsMs":1,"src":"es","tgt":"en","engine":"offline","input":"a","output":"b"}"#,
        )
        .unwrap();
        assert!(!old.truncated);
        h.clear().unwrap();
        assert!(h.load_recent(10).is_empty());
        h.clear().unwrap(); // idempotente
    }

    #[test]
    fn clear_and_open_remove_leftover_compaction_temps() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(d.path(), 10);
        h.append(&e(1)).unwrap();
        // Restos de compactaciones interrumpidas (otro PID y el actual) + un archivo ajeno.
        let t1 = d.path().join(format!(".{FILE_NAME}.4242.tmp"));
        let t2 = d.path().join(format!(".{FILE_NAME}.{}.tmp", std::process::id()));
        let other = d.path().join("otro.tmp");
        for p in [&t1, &t2, &other] {
            std::fs::write(p, "{\"input\":\"secreto\"}\n").unwrap();
        }
        h.clear().unwrap();
        assert!(!t1.exists() && !t2.exists(), "quedaron copias temporales tras borrar");
        assert!(other.exists(), "no debe borrar archivos ajenos");
        std::fs::write(&t1, "x").unwrap();
        let _h2 = History::open(d.path(), 10);
        assert!(!t1.exists(), "abrir debe limpiar copias temporales");
        assert!(is_temp_name(".translations.jsonl.1.tmp"));
        assert!(!is_temp_name("translations.jsonl"));
        assert!(!is_temp_name(".translations.jsonl.1.bak"));
    }

    #[test]
    fn zero_capacity_disables() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(d.path(), 3);
        h.append(&e(1)).unwrap();
        h.set_capacity(0).unwrap();
        h.append(&e(2)).unwrap();
        assert!(h.load_recent(10).is_empty());
        assert!(!h.path().exists());
        h.set_capacity(2).unwrap();
        for i in 0..4 {
            h.append(&e(i)).unwrap();
        }
        assert_eq!(h.load_recent(10).len(), 2);
    }

    #[test]
    fn missing_file_is_empty() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("no-existe"), 10);
        assert!(h.load_recent(5).is_empty());
    }
}
