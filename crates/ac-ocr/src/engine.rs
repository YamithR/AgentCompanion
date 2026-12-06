//! Trait de motor OCR y un motor de pruebas. El motor real (PaddleOCR) vive en el worker.

use crate::types::{ImageRgb, OcrError, OcrPage};

/// Motor de reconocimiento. Es compatible con objetos (`&dyn OcrEngine`, `Box<dyn OcrEngine>`).
///
/// Las implementaciones usan `&self`; si necesitan estado mutable (una sesión ONNX, por ejemplo),
/// lo guardan detrás de un `Mutex` o similar.
pub trait OcrEngine {
    fn recognize(&self, image: &ImageRgb) -> Result<OcrPage, OcrError>;
}

impl<T: OcrEngine + ?Sized> OcrEngine for &T {
    fn recognize(&self, image: &ImageRgb) -> Result<OcrPage, OcrError> {
        (**self).recognize(image)
    }
}

impl<T: OcrEngine + ?Sized> OcrEngine for Box<T> {
    fn recognize(&self, image: &ImageRgb) -> Result<OcrPage, OcrError> {
        (**self).recognize(image)
    }
}

/// Motor de pruebas: devuelve siempre la misma página o el mismo error.
#[derive(Debug, Clone)]
pub struct MockEngine {
    result: Result<OcrPage, OcrError>,
}

impl MockEngine {
    /// Devuelve `page` en cada llamada.
    pub fn with_page(page: OcrPage) -> Self {
        Self { result: Ok(page) }
    }

    /// Devuelve `err` en cada llamada.
    pub fn failing(err: OcrError) -> Self {
        Self { result: Err(err) }
    }
}

impl OcrEngine for MockEngine {
    fn recognize(&self, _image: &ImageRgb) -> Result<OcrPage, OcrError> {
        self.result.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OcrLine, Rect};

    fn page() -> OcrPage {
        OcrPage {
            lines: vec![OcrLine {
                text: "IMO 9321483".to_owned(),
                bbox: Rect {
                    x: 1.0,
                    y: 2.0,
                    w: 3.0,
                    h: 4.0,
                },
                confidence: 0.97,
            }],
            width: 100,
            height: 50,
            rotation_deg: 90,
        }
    }

    #[test]
    fn engine_works_as_trait_object() {
        let img = ImageRgb::new(1, 1, vec![0, 0, 0]).unwrap();
        let boxed: Box<dyn OcrEngine> = Box::new(MockEngine::with_page(page()));
        let dynref: &dyn OcrEngine = boxed.as_ref();
        assert_eq!(dynref.recognize(&img).unwrap(), page());
        assert_eq!(boxed.recognize(&img).unwrap().lines[0].text, "IMO 9321483");
    }

    #[test]
    fn failing_engine_returns_the_error() {
        let img = ImageRgb::new(1, 1, vec![0, 0, 0]).unwrap();
        let e = MockEngine::failing(OcrError::Engine("modelo ausente".to_owned()));
        assert_eq!(
            e.recognize(&img).unwrap_err(),
            OcrError::Engine("modelo ausente".to_owned())
        );
    }

    #[test]
    fn page_serializes_as_camel_case() {
        let json = serde_json::to_value(page()).unwrap();
        assert_eq!(json["rotationDeg"], 90);
        assert_eq!(json["width"], 100);
        assert_eq!(json["lines"][0]["bbox"]["h"], 4.0);
        assert!(json["lines"][0]["confidence"].is_number());
        let back: OcrPage = serde_json::from_value(json).unwrap();
        assert_eq!(back, page());
    }
}
