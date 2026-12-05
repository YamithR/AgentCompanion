//! Traducción offline es<->en con CTranslate2 (ct2rs) y modelos OPUS-MT int8.
//!
//! Requiere la feature `mt-ct2` (la activa `cargo xtask build-worker`). Sin ella, [`Translator::new`]
//! devuelve un error claro y el rol `mt` responde `mt_unavailable`.

use std::path::Path;

use anyhow::Result;

/// Hilos fijos por réplica de CTranslate2.
pub const THREADS: usize = 4;

/// Pares soportados en la fase 1.
pub const PAIRS: &[(&str, &str)] = &[("es", "en"), ("en", "es")];

pub fn is_supported(src: &str, tgt: &str) -> bool {
    PAIRS.iter().any(|(s, t)| *s == src && *t == tgt)
}

/// Divide en segmentos traducibles conservando los saltos de línea (cada línea no vacía se traduce
/// por separado; las vacías se mantienen). La segmentación por oraciones llega en la fase 3.
#[cfg_attr(not(feature = "mt-ct2"), allow(dead_code))]
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').map(|l| l.trim_end_matches('\r')).collect()
}

/// Archivos que debe tener la carpeta de un modelo CTranslate2 OPUS-MT.
pub const MODEL_FILES: &[&str] = &["model.bin", "source.spm", "target.spm"];

/// `true` si `model_dir` contiene los archivos del modelo (no lo carga).
pub fn model_installed(model_dir: &Path) -> bool {
    MODEL_FILES.iter().all(|f| model_dir.join(f).is_file())
}

/// Máximo de líneas por llamada a CTranslate2 (acota la memoria con lotes grandes).
#[cfg_attr(not(feature = "mt-ct2"), allow(dead_code))]
pub const MAX_LINES_PER_CALL: usize = 32;

/// Aplana los segmentos en líneas no vacías (las que hay que traducir), llama a `translate_lines`
/// por bloques de [`MAX_LINES_PER_CALL`] y vuelve a montar cada segmento conservando las líneas vacías.
#[cfg_attr(not(feature = "mt-ct2"), allow(dead_code))]
pub fn translate_segments<S: AsRef<str>>(
    segments: &[S],
    mut translate_lines: impl FnMut(&[&str]) -> Result<Vec<String>>,
) -> Result<Vec<String>> {
    let split: Vec<Vec<&str>> = segments.iter().map(|s| split_lines(s.as_ref())).collect();
    let todo: Vec<&str> = split
        .iter()
        .flatten()
        .copied()
        .filter(|l| !l.trim().is_empty())
        .collect();
    let mut done = Vec::with_capacity(todo.len());
    for chunk in todo.chunks(MAX_LINES_PER_CALL) {
        let out = translate_lines(chunk)?;
        anyhow::ensure!(
            out.len() == chunk.len(),
            "el motor devolvió {} líneas para {}",
            out.len(),
            chunk.len()
        );
        done.extend(out);
    }
    let mut it = done.into_iter();
    Ok(split
        .iter()
        .map(|lines| {
            lines
                .iter()
                .map(|l| {
                    if l.trim().is_empty() {
                        (*l).to_string()
                    } else {
                        it.next().unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect())
}

#[cfg(feature = "mt-ct2")]
mod imp {
    use super::*;
    use anyhow::{Context, bail};
    use ct2rs::tokenizers::sentencepiece::Tokenizer;
    use ct2rs::{ComputeType, Config, Device, TranslationOptions};

    pub struct Translator {
        inner: ct2rs::Translator<Tokenizer>,
    }

    impl Translator {
        pub fn new(model_dir: &Path) -> Result<Self> {
            for f in MODEL_FILES {
                if !model_dir.join(f).is_file() {
                    bail!("falta {} en {}", f, model_dir.display());
                }
            }
            let tok = Tokenizer::from_file(model_dir.join("source.spm"), model_dir.join("target.spm"))
                .context("sentencepiece")?;
            let cfg = Config {
                device: Device::CPU,
                compute_type: ComputeType::INT8,
                num_threads_per_replica: THREADS,
                ..Config::default()
            };
            let inner = ct2rs::Translator::with_tokenizer(model_dir, tok, &cfg)
                .with_context(|| format!("CTranslate2 no pudo cargar {}", model_dir.display()))?;
            Ok(Self { inner })
        }

        pub fn translate(&self, text: &str) -> Result<String> {
            Ok(self.translate_batch(&[text])?.pop().unwrap_or_default())
        }

        /// Traduce varios segmentos en una sola pasada (las líneas de todos van juntas a CTranslate2).
        pub fn translate_batch<S: AsRef<str>>(&self, segments: &[S]) -> Result<Vec<String>> {
            let opts = TranslationOptions::<String, String> {
                beam_size: 2,
                max_decoding_length: 512,
                ..Default::default()
            };
            translate_segments(segments, |lines| {
                Ok(self
                    .inner
                    .translate_batch(lines, &opts, None)?
                    .into_iter()
                    .map(|(s, _)| s)
                    .collect())
            })
        }
    }
}

#[cfg(not(feature = "mt-ct2"))]
mod imp {
    use super::*;
    use anyhow::bail;

    pub struct Translator;

    impl Translator {
        pub fn new(_model_dir: &Path) -> Result<Self> {
            bail!("ac-worker compilado sin la feature `mt-ct2` (usar `cargo xtask build-worker`)")
        }
        pub fn translate(&self, _text: &str) -> Result<String> {
            bail!("mt no disponible")
        }
        pub fn translate_batch<S: AsRef<str>>(&self, _segments: &[S]) -> Result<Vec<String>> {
            bail!("mt no disponible")
        }
    }
}

pub use imp::Translator;

/// `true` si este binario incluye CTranslate2.
pub const AVAILABLE: bool = cfg!(feature = "mt-ct2");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs() {
        assert!(is_supported("es", "en"));
        assert!(is_supported("en", "es"));
        assert!(!is_supported("es", "fr"));
    }

    #[test]
    fn split_keeps_empty_lines_and_strips_cr() {
        assert_eq!(split_lines("a\r\n\nb"), vec!["a", "", "b"]);
    }

    #[test]
    fn segments_are_flattened_chunked_and_reassembled() {
        let mut calls = Vec::new();
        let many: String = (0..40).map(|i| format!("l{i}\n")).collect();
        let segs = vec!["hola\n\nmundo".to_string(), String::new(), "  ".to_string(), many];
        let out = translate_segments(&segs, |lines| {
            calls.push(lines.len());
            Ok(lines.iter().map(|l| l.to_uppercase()).collect())
        })
        .unwrap();
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], "HOLA\n\nMUNDO");
        assert_eq!(out[1], "");
        assert_eq!(out[2], "  ");
        assert!(out[3].starts_with("L0\nL1\n") && out[3].ends_with("L39\n"));
        assert_eq!(calls, vec![32, 10]); // 2 + 40 líneas no vacías
    }

    #[test]
    fn segments_detect_engine_length_mismatch() {
        assert!(translate_segments(&["a\nb"], |_| Ok(vec!["x".into()])).is_err());
    }

    #[test]
    fn model_installed_checks_files() {
        let d = tempfile::tempdir().unwrap();
        assert!(!model_installed(d.path()));
        for f in MODEL_FILES {
            std::fs::write(d.path().join(f), b"x").unwrap();
        }
        assert!(model_installed(d.path()));
    }
}
