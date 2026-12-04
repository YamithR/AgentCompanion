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
            for f in ["model.bin", "source.spm", "target.spm"] {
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
            let lines = split_lines(text);
            let todo: Vec<&str> = lines.iter().copied().filter(|l| !l.trim().is_empty()).collect();
            if todo.is_empty() {
                return Ok(text.to_string());
            }
            let opts = TranslationOptions::<String, String> {
                beam_size: 2,
                max_decoding_length: 512,
                ..Default::default()
            };
            let out = self.inner.translate_batch(&todo, &opts, None)?;
            let mut it = out.into_iter().map(|(s, _)| s);
            Ok(lines
                .iter()
                .map(|l| {
                    if l.trim().is_empty() {
                        (*l).to_string()
                    } else {
                        it.next().unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"))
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
}
