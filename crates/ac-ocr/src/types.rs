//! Tipos de datos del OCR: imágenes RGB/gris, rectángulos, líneas y páginas reconocidas.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Error del OCR o de la imagen de entrada.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OcrError {
    /// La imagen no es válida (dimensiones que no cuadran con los bytes, desbordamiento).
    #[error("imagen no válida: {0}")]
    InvalidImage(String),
    /// Fallo del motor concreto (modelo no cargado, sesión caída, etc.).
    #[error("error del motor OCR: {0}")]
    Engine(String),
}

/// Rectángulo en píxeles de la imagen de entrada: esquina superior izquierda (`x`, `y`) y tamaño (`w`, `h`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Borde derecho (`x + w`).
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// Borde inferior (`y + h`).
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Coordenada vertical del centro.
    pub fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// Una línea reconocida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrLine {
    pub text: String,
    pub bbox: Rect,
    /// Confianza en el rango 0..=1 (el motor la normaliza).
    pub confidence: f32,
}

/// Resultado del OCR de una página o imagen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrPage {
    pub lines: Vec<OcrLine>,
    /// Ancho de la imagen reconocida, en píxeles.
    pub width: u32,
    /// Alto de la imagen reconocida, en píxeles.
    pub height: u32,
    /// Rotación detectada de la página (0, 90, 180 o 270) que el motor ya corrigió o tuvo en cuenta.
    pub rotation_deg: u16,
}

fn rgb_len(width: u32, height: u32) -> Result<usize, OcrError> {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| OcrError::InvalidImage(format!("dimensiones demasiado grandes: {width}x{height}")))
}

/// Imagen RGB de 8 bits por canal, sin relleno, en orden fila a fila (R, G, B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRgb {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl ImageRgb {
    /// Crea la imagen. Error si `data.len()` no es `width * height * 3`.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, OcrError> {
        let expected = rgb_len(width, height)?;
        if data.len() != expected {
            return Err(OcrError::InvalidImage(format!(
                "{} bytes para {width}x{height} (se esperaban {expected})",
                data.len()
            )));
        }
        Ok(Self { width, height, data })
    }

    /// Crea la imagen evaluando `f(x, y)` en cada píxel.
    pub fn from_fn(width: u32, height: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Result<Self, OcrError> {
        let len = rgb_len(width, height)?;
        let mut data = Vec::with_capacity(len);
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(&f(x, y));
            }
        }
        Self::new(width, height, data)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Bytes RGB completos.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Color del píxel (`x`, `y`), o `None` si está fuera de la imagen.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 3;
        Some([self.data[i], self.data[i + 1], self.data[i + 2]])
    }
}

/// Imagen de un solo canal (escala de grises, 8 bits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrayImage {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl GrayImage {
    /// Crea la imagen. Error si `data.len()` no es `width * height`.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, OcrError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| OcrError::InvalidImage(format!("dimensiones demasiado grandes: {width}x{height}")))?;
        if data.len() != expected {
            return Err(OcrError::InvalidImage(format!(
                "{} bytes para {width}x{height} (se esperaban {expected})",
                data.len()
            )));
        }
        Ok(Self { width, height, data })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Valor de gris del píxel (`x`, `y`), o `None` si está fuera de la imagen.
    pub fn pixel(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(self.data[y as usize * self.width as usize + x as usize])
    }
}
