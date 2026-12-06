//! Implementación WinRT de `Windows.Media.Ocr`.

use std::cell::Cell;
use std::time::{Duration, Instant};

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrResult};
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::HSTRING;
use windows_future::{AsyncStatus, IAsyncOperation};

use crate::pixels::rgba_to_bgra_on_white;
use crate::{OcrLine, WinOcrError, WinOcrPage};

/// Plazo máximo de espera al reconocimiento.
const RECOGNIZE_TIMEOUT: Duration = Duration::from_secs(10);
/// Intervalo del sondeo de `Status`.
const POLL_INTERVAL: Duration = Duration::from_millis(2);

thread_local! {
    static WINRT_READY: Cell<bool> = const { Cell::new(false) };
}

/// Inicializa WinRT en el hilo actual (una vez por hilo). Si el hilo ya tiene otro modelo de
/// apartamento, `RoInitialize` falla con `RPC_E_CHANGED_MODE`; WinRT funciona igual, así que se ignora.
fn ensure_winrt() {
    WINRT_READY.with(|ready| {
        if !ready.get() {
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            ready.set(true);
        }
    });
}

fn winrt(context: &'static str, err: windows::core::Error) -> WinOcrError {
    WinOcrError::WinRt {
        context,
        message: err.message().to_string(),
    }
}

/// Etiquetas de los idiomas con motor de OCR instalado.
pub fn installed_tags() -> Result<Vec<String>, WinOcrError> {
    ensure_winrt();
    let languages = OcrEngine::AvailableRecognizerLanguages().map_err(|e| winrt("AvailableRecognizerLanguages", e))?;
    let mut tags = Vec::new();
    for language in languages {
        let tag = language.LanguageTag().map_err(|e| winrt("Language.LanguageTag", e))?;
        tags.push(tag.to_string());
    }
    Ok(tags)
}

/// Lista las etiquetas BCP-47 de los idiomas de OCR instalados (p. ej. `en-US`, `es-ES`).
///
/// Devuelve una lista vacía si la consulta falla o no hay ningún paquete instalado; usa
/// [`installed_tags`] internamente cuando hace falta el error.
pub fn available_languages() -> Vec<String> {
    installed_tags().unwrap_or_default()
}

/// Motor de OCR para un idioma concreto.
pub struct WinOcr {
    engine: OcrEngine,
    language: String,
}

impl WinOcr {
    /// Etiqueta del idioma (tal como la reporta Windows).
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Reconoce una imagen RGBA sin premultiplicar de `width` x `height` píxeles.
    pub fn recognize_rgba(&self, width: u32, height: u32, rgba: &[u8]) -> Result<WinOcrPage, WinOcrError> {
        ensure_winrt();
        let bgra = rgba_to_bgra_on_white(width, height, rgba)?;
        recognize(&self.engine, width, height, &bgra)
    }
}

/// Crea el motor para `lang` (p. ej. `es-ES`). Si el paquete no está instalado devuelve
/// [`WinOcrError::LanguageNotInstalled`] con la lista de idiomas disponibles.
pub fn engine_for(lang: &str) -> Result<WinOcr, WinOcrError> {
    ensure_winrt();
    let requested = lang.trim();
    if requested.is_empty() {
        return Err(WinOcrError::InvalidLanguageTag(lang.to_string()));
    }
    let installed = installed_tags()?;
    let tag = installed
        .iter()
        .find(|t| t.eq_ignore_ascii_case(requested))
        .cloned()
        .ok_or_else(|| WinOcrError::LanguageNotInstalled {
            requested: requested.to_string(),
            installed: installed.clone(),
        })?;

    let language = Language::CreateLanguage(&HSTRING::from(tag.as_str()))
        .map_err(|_| WinOcrError::InvalidLanguageTag(tag.clone()))?;
    let engine = OcrEngine::TryCreateFromLanguage(&language)
        .map_err(|_| WinOcrError::EngineUnavailable { language: tag.clone() })?;
    Ok(WinOcr { engine, language: tag })
}

/// Reconoce una imagen RGBA con el motor de los idiomas del perfil de usuario.
pub fn recognize_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<WinOcrPage, WinOcrError> {
    ensure_winrt();
    // Primero la validación de píxeles: un búfer incorrecto falla sin tocar el motor.
    let bgra = rgba_to_bgra_on_white(width, height, rgba)?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| WinOcrError::NoUserProfileEngine)?;
    recognize(&engine, width, height, &bgra)
}

/// `bgra` debe venir de `rgba_to_bgra_on_white` para `width` x `height`.
fn recognize(engine: &OcrEngine, width: u32, height: u32, bgra: &[u8]) -> Result<WinOcrPage, WinOcrError> {
    let max = OcrEngine::MaxImageDimension().map_err(|e| winrt("MaxImageDimension", e))?;
    if width > max || height > max {
        return Err(WinOcrError::ImageTooLarge { width, height, max });
    }
    let (w, h) = (
        i32::try_from(width).map_err(|_| WinOcrError::InvalidImage("width > i32::MAX".into()))?,
        i32::try_from(height).map_err(|_| WinOcrError::InvalidImage("height > i32::MAX".into()))?,
    );

    let writer = DataWriter::new().map_err(|e| winrt("DataWriter::new", e))?;
    writer
        .WriteBytes(bgra)
        .map_err(|e| winrt("DataWriter::WriteBytes", e))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|e| winrt("DataWriter::DetachBuffer", e))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w, h)
        .map_err(|e| winrt("SoftwareBitmap::CreateCopyFromBuffer", e))?;

    let operation = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| winrt("OcrEngine::RecognizeAsync", e))?;
    let result = await_with_timeout(operation)?;
    Ok(WinOcrPage {
        lines: collect_lines(&result)?,
        width,
        height,
    })
}

/// Sondeo acotado de `Status`. Si se agota el plazo, cancela la operación y devuelve `Timeout`.
fn await_with_timeout(operation: IAsyncOperation<OcrResult>) -> Result<OcrResult, WinOcrError> {
    let started = Instant::now();
    loop {
        let status = operation.Status().map_err(|e| winrt("IAsyncOperation::Status", e))?;
        match status {
            AsyncStatus::Completed => {
                return operation
                    .GetResults()
                    .map_err(|e| winrt("IAsyncOperation::GetResults", e));
            }
            AsyncStatus::Error | AsyncStatus::Canceled => {
                // GetResults devuelve el HRESULT que causó el fallo.
                return match operation.GetResults() {
                    Err(e) => Err(winrt("RecognizeAsync", e)),
                    Ok(_) => Err(WinOcrError::WinRt {
                        context: "RecognizeAsync",
                        message: format!("operation ended with status {status:?}"),
                    }),
                };
            }
            _ => {}
        }
        if started.elapsed() >= RECOGNIZE_TIMEOUT {
            let _ = operation.Cancel();
            return Err(WinOcrError::Timeout(RECOGNIZE_TIMEOUT));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Convierte las líneas de Windows en [`OcrLine`]. El cuadro de cada línea es la unión de sus palabras.
fn collect_lines(result: &OcrResult) -> Result<Vec<OcrLine>, WinOcrError> {
    let lines = result.Lines().map_err(|e| winrt("OcrResult::Lines", e))?;
    let mut out = Vec::new();
    for line in lines {
        let text = line.Text().map_err(|e| winrt("OcrLine::Text", e))?.to_string();
        if text.trim().is_empty() {
            continue;
        }
        let words = line.Words().map_err(|e| winrt("OcrLine::Words", e))?;
        let mut rects = Vec::new();
        for word in words {
            let r = word.BoundingRect().map_err(|e| winrt("OcrWord::BoundingRect", e))?;
            rects.push([r.X, r.Y, r.X + r.Width, r.Y + r.Height]);
        }
        // Sin palabras con geometría se usa [0,0,0,0]: es un centinela, no una caja real (ver OcrLine::bbox).
        let bbox = union_bbox(&rects).unwrap_or([0.0; 4]);
        out.push(OcrLine { text, bbox });
    }
    Ok(out)
}

/// Unión de cajas `[x_min, y_min, x_max, y_max]`. `None` si no hay ninguna caja.
fn union_bbox(rects: &[[f32; 4]]) -> Option<[f32; 4]> {
    let first = *rects.first()?;
    Some(rects[1..].iter().fold(first, |acc, r| {
        [acc[0].min(r[0]), acc[1].min(r[1]), acc[2].max(r[2]), acc[3].max(r[3])]
    }))
}

#[cfg(test)]
mod tests {
    use super::union_bbox;

    #[test]
    fn union_of_word_boxes_covers_all_of_them() {
        let words = [
            [10.0, 5.0, 30.0, 15.0],
            [35.0, 4.0, 60.0, 16.0],
            [12.0, 6.0, 20.0, 18.0],
        ];
        assert_eq!(union_bbox(&words), Some([10.0, 4.0, 60.0, 18.0]));
    }

    #[test]
    fn no_words_gives_no_box() {
        // collect_lines convierte este None en el centinela [0,0,0,0] documentado en OcrLine::bbox.
        assert_eq!(union_bbox(&[]), None);
    }
}
