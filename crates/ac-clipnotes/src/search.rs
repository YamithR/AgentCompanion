//! Búsqueda recursiva por nombre y contenido, con límites y cancelación.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{ClipError, Entry, EntryKind, Library, text};

/// Límites de una búsqueda. Al alcanzar cualquiera se devuelve lo encontrado con
/// `truncated = true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchLimits {
    /// Máximo de resultados (200).
    pub max_results: usize,
    /// Máximo de notas examinadas (20 000).
    pub max_files: usize,
    /// No se examina el contenido de archivos mayores (1 MiB); el nombre sí.
    pub max_file_bytes: u64,
    /// Presupuesto de tiempo (1500 ms).
    #[serde(with = "duration_ms")]
    pub time_budget: Duration,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            max_results: 200,
            max_files: 20_000,
            max_file_bytes: 1024 * 1024,
            time_budget: crate::DEFAULT_TIME_BUDGET,
        }
    }
}

mod duration_ms {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        Ok(Duration::from_millis(u64::deserialize(d)?))
    }
}

/// Un resultado de búsqueda.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub entry: Entry,
    /// Coincide el nombre (estos resultados van antes que los de solo contenido).
    pub matched_name: bool,
    /// Fragmento de una línea (~80 caracteres) alrededor de la primera coincidencia en el
    /// contenido; `None` si solo coincide el nombre.
    pub snippet: Option<String>,
}

/// Resultado de una búsqueda.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    /// Se alcanzó un límite (resultados, archivos, tiempo) o se canceló.
    pub truncated: bool,
    /// Notas examinadas.
    pub scanned_files: usize,
}

impl Library {
    /// Busca recursivamente bajo la raíz por nombre (sin distinguir mayúsculas ni
    /// diacríticos: "nominacion" encuentra "Nominación") y por contenido. Las coincidencias
    /// de nombre van primero. No sigue junctions ni enlaces simbólicos (evita ciclos).
    /// Si `cancel` pasa a `true`, devuelve lo encontrado hasta entonces con `truncated`.
    pub fn search(&self, query: &str, limits: &SearchLimits, cancel: &AtomicBool) -> Result<SearchResult, ClipError> {
        let started = Instant::now();
        let q = text::fold(query.trim());
        let mut result = SearchResult {
            hits: Vec::new(),
            truncated: false,
            scanned_files: 0,
        };
        if q.is_empty() {
            return Ok(result);
        }
        let mut name_hits: Vec<SearchHit> = Vec::new();
        let mut content_hits: Vec<SearchHit> = Vec::new();
        let mut stack: Vec<(PathBuf, String)> = vec![(self.root.clone(), String::new())];

        'walk: while let Some((dir, rel)) = stack.pop() {
            let entries = match self.read_entries(&dir, &rel) {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(dir = %dir.display(), error = %e, "ClipNotes: carpeta ilegible en búsqueda");
                    continue;
                }
            };
            let mut subdirs = Vec::new();
            for (entry, is_link) in entries {
                if cancel.load(Ordering::Relaxed) || started.elapsed() >= limits.time_budget {
                    result.truncated = true;
                    break 'walk;
                }
                let path = dir.join(&entry.name);
                let name_match = text::fold(&entry.name).contains(&q) || text::fold(&entry.display_name).contains(&q);
                let mut hit = None;
                match entry.kind {
                    EntryKind::Folder => {
                        if !is_link {
                            subdirs.push((path, entry.rel.clone()));
                        }
                        if name_match {
                            hit = Some(SearchHit {
                                entry,
                                matched_name: true,
                                snippet: None,
                            });
                        }
                    }
                    EntryKind::Note => {
                        if result.scanned_files >= limits.max_files {
                            result.truncated = true;
                            break 'walk;
                        }
                        result.scanned_files += 1;
                        if name_match {
                            hit = Some(SearchHit {
                                entry,
                                matched_name: true,
                                snippet: None,
                            });
                        } else if entry.size <= limits.max_file_bytes {
                            match crate::read_limited(&path, limits.max_file_bytes) {
                                Ok(bytes) => {
                                    let content = text::decode(&bytes).text;
                                    if let Some(pos) = text::find_folded(&content, &q) {
                                        let snippet = Some(text::snippet(&content, pos));
                                        hit = Some(SearchHit {
                                            entry,
                                            matched_name: false,
                                            snippet,
                                        });
                                    }
                                }
                                Err(e) => {
                                    tracing::debug!(file = %path.display(), error = %e, "ClipNotes: se omite en búsqueda");
                                }
                            }
                        }
                    }
                }
                if let Some(hit) = hit {
                    if name_hits.len() + content_hits.len() >= limits.max_results {
                        result.truncated = true;
                        break 'walk;
                    }
                    if hit.matched_name {
                        name_hits.push(hit)
                    } else {
                        content_hits.push(hit)
                    }
                }
            }
            // Orden de recorrido: subcarpetas en orden natural (la pila invierte).
            stack.extend(subdirs.into_iter().rev());
        }

        name_hits.extend(content_hits);
        result.hits = name_hits;
        Ok(result)
    }
}
