//! Motor de respaldo: `Windows.Media.Ocr` (WinRT) leyendo imágenes desde disco.
//!
//! Usa el mismo camino que la app: la imagen se decodifica a RGBA sin premultiplicar y `ac_winocr` la compone
//! sobre blanco antes de reconocerla (ver `ac_winocr::pixels`). Así una PNG con transparencia se mide igual
//! que en la app y no como negro sobre negro.
//!
//! El idioma `und` (valor por defecto del manifiesto) usa los idiomas del perfil de usuario, igual que la app.
//! Un idioma sin paquete instalado produce error por ítem, no aborta el lote.

use std::collections::HashMap;
use std::path::Path;

use ac_winocr::WinOcr as Engine;
use anyhow::{Context, Result, anyhow};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat};
use windows::Storage::Streams::{Buffer, DataReader};
use windows::Storage::{FileAccessMode, StorageFile};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::HSTRING;

/// Etiqueta del manifiesto que significa "idiomas del perfil de usuario".
pub const PROFILE_LANGUAGE: &str = "und";

/// Caché de motores OCR por idioma (crear un motor cuesta).
#[derive(Default)]
pub struct WinOcr {
    engines: HashMap<String, Engine>,
}

impl WinOcr {
    pub fn new() -> Self {
        // S_FALSE (ya inicializado) o RPC_E_CHANGED_MODE no son errores para el banco.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        Self::default()
    }

    /// Reconoce el texto de una imagen en disco. Devuelve las líneas unidas por `\n`.
    pub fn recognize(&mut self, lang: &str, path: &Path) -> Result<String> {
        let (width, height, rgba) = decode_rgba(path)?;
        let page = if lang == PROFILE_LANGUAGE {
            ac_winocr::recognize_rgba(width, height, &rgba)?
        } else {
            if !self.engines.contains_key(lang) {
                let engine = ac_winocr::engine_for(lang)?;
                self.engines.insert(lang.to_string(), engine);
            }
            self.engines[lang].recognize_rgba(width, height, &rgba)?
        };
        Ok(page
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

/// Decodifica la imagen a RGBA sin premultiplicar. Devuelve (ancho, alto, píxeles).
fn decode_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let abs = std::path::absolute(path)?;
    let abs = abs
        .to_str()
        .ok_or_else(|| anyhow!("ruta no UTF-8: {}", abs.display()))?;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(abs))
        .context("GetFileFromPathAsync")?
        .join()
        .context("abrir el archivo para WinRT")?;
    let stream = file
        .OpenAsync(FileAccessMode::Read)
        .context("OpenAsync")?
        .join()
        .context("abrir el flujo")?;
    let decoder = BitmapDecoder::CreateAsync(&stream)
        .context("BitmapDecoder")?
        .join()
        .context("decodificar la imagen")?;
    let bitmap = decoder
        .GetSoftwareBitmapConvertedAsync(BitmapPixelFormat::Rgba8, BitmapAlphaMode::Straight)
        .context("GetSoftwareBitmapAsync")?
        .join()
        .context("bitmap de software")?;
    let w = bitmap.PixelWidth().context("PixelWidth")?;
    let h = bitmap.PixelHeight().context("PixelHeight")?;
    let (width, height) = (
        u32::try_from(w).context("ancho negativo")?,
        u32::try_from(h).context("alto negativo")?,
    );
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .context("imagen demasiado grande")?;
    let buffer = Buffer::Create(u32::try_from(len).context("búfer demasiado grande")?).context("Buffer::Create")?;
    bitmap.CopyToBuffer(&buffer).context("CopyToBuffer")?;
    let reader = DataReader::FromBuffer(&buffer).context("DataReader::FromBuffer")?;
    let mut rgba = vec![0u8; len];
    reader.ReadBytes(&mut rgba).context("ReadBytes")?;
    Ok((width, height, rgba))
}
