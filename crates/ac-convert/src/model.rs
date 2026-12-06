//! Modelo intermedio: cada formato produce un [`Doc`] que el normalizador convierte a Markdown.

/// Bloque de contenido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Encabezado de nivel 1..=6.
    Heading { level: u8, text: String },
    /// Párrafo de texto literal (se escapa al escribir Markdown). Puede contener saltos de línea.
    Para { text: String },
    /// Markdown ya escrito (salida de htmd). Se emite tal cual, sin escapar.
    Markdown { text: String },
    /// Lista plana (los niveles anidados se aplanan).
    List { ordered: bool, items: Vec<String> },
    /// Tabla. La primera fila es la cabecera.
    Table { rows: Vec<Vec<String>> },
    /// Bloque de código con lenguaje (json, xml).
    Code { lang: &'static str, text: String },
    /// Imagen embebida: solo se registra su texto alternativo (sin OCR o sin texto reconocido).
    Image { alt: String },
    /// Imagen embebida con texto reconocido por OCR. `alt` puede estar vacío.
    ImageText { alt: String, text: String },
    /// Salto de página.
    PageBreak,
}

/// Documento intermedio.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

impl Doc {
    /// Añade un bloque directamente.
    pub fn push(&mut self, block: Block) {
        self.blocks.push(block);
    }
}

/// Constructor que agrupa elementos de lista consecutivos en un único [`Block::List`].
#[derive(Debug, Default)]
pub(crate) struct Builder {
    doc: Doc,
    list: Option<(bool, Vec<String>)>,
}

impl Builder {
    pub(crate) fn block(&mut self, block: Block) {
        self.flush_list();
        self.doc.push(block);
    }

    pub(crate) fn list_item(&mut self, ordered: bool, text: String) {
        if let Some((kind, items)) = &mut self.list
            && *kind == ordered
        {
            items.push(text);
            return;
        }
        self.flush_list();
        self.list = Some((ordered, vec![text]));
    }

    fn flush_list(&mut self) {
        if let Some((ordered, items)) = self.list.take() {
            self.doc.push(Block::List { ordered, items });
        }
    }

    pub(crate) fn finish(mut self) -> Doc {
        self.flush_list();
        self.doc
    }
}
