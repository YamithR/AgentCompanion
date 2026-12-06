//! Árbol XML mínimo para leer DOCX/PPTX. Sin DTD (se rechazan las entidades declaradas),
//! con tope de profundidad y de nodos. Los espacios de texto se conservan.

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::ConvertError;
use crate::error::{corrupt, limit};
use crate::limits::{MAX_XML_DEPTH, MAX_XML_NODES};

#[derive(Debug, Clone, Default)]
pub(crate) struct Element {
    /// Nombre local (sin prefijo de espacio de nombres).
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) children: Vec<Node>,
}

#[derive(Debug, Clone)]
pub(crate) enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Hijos elemento con el nombre indicado.
    pub(crate) fn elements<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a Element> + 'a {
        let name = name.to_owned();
        self.children.iter().filter_map(move |n| match n {
            Node::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    /// Todos los hijos elemento.
    pub(crate) fn child_elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    pub(crate) fn child(&self, name: &str) -> Option<&Element> {
        self.elements(name).next()
    }

    /// Texto directo de los nodos de texto hijos (sin descender).
    pub(crate) fn own_text(&self) -> String {
        self.children
            .iter()
            .filter_map(|n| match n {
                Node::Text(t) => Some(t.as_str()),
                Node::Element(_) => None,
            })
            .collect()
    }

    /// Primer descendiente con el nombre indicado, en orden de documento.
    pub(crate) fn find_descendant(&self, name: &str) -> Option<&Element> {
        for child in self.child_elements() {
            if child.name == name {
                return Some(child);
            }
            if let Some(found) = child.find_descendant(name) {
                return Some(found);
            }
        }
        None
    }
}

/// Parsea un XML y devuelve el elemento raíz del documento.
pub(crate) fn parse(bytes: &[u8]) -> Result<Element, ConvertError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<Element> = vec![Element::default()];
    let mut nodes = 0usize;
    loop {
        let event = reader.read_event().map_err(|e| corrupt(format_args!("xml: {e}")))?;
        match event {
            Event::Start(start) => {
                nodes += 1;
                if stack.len() > MAX_XML_DEPTH {
                    return Err(limit("xmlDepth"));
                }
                stack.push(element_from(&start)?);
            }
            Event::Empty(start) => {
                nodes += 1;
                let el = element_from(&start)?;
                attach(&mut stack, Node::Element(el))?;
            }
            Event::End(_) => {
                let el = stack.pop().ok_or_else(|| corrupt("xml: etiqueta sobrante"))?;
                if stack.is_empty() {
                    return Err(corrupt("xml: etiqueta sobrante"));
                }
                attach(&mut stack, Node::Element(el))?;
            }
            Event::Text(text) => {
                let raw = text.into_inner();
                let decoded = quick_xml::escape::unescape(&raw).map_err(|e| corrupt(format_args!("xml: {e}")))?;
                push_text(&mut stack, &decoded)?;
            }
            Event::CData(cdata) => {
                let s = cdata.into_inner();
                push_text(&mut stack, &s)?;
            }
            Event::GeneralRef(r) => {
                let text = resolve_ref(&r)?;
                push_text(&mut stack, &text)?;
            }
            Event::DocType(_) => return Err(limit("xmlEntities")),
            Event::Eof => break,
            _ => {}
        }
        if nodes > MAX_XML_NODES {
            return Err(limit("xmlNodes"));
        }
    }
    if stack.len() != 1 {
        return Err(corrupt("xml: etiqueta sin cerrar"));
    }
    let root = stack.pop().unwrap_or_default();
    root.child_elements()
        .next()
        .cloned()
        .ok_or_else(|| corrupt("xml: sin elemento raíz"))
}

fn attach(stack: &mut [Element], node: Node) -> Result<(), ConvertError> {
    match stack.last_mut() {
        Some(parent) => {
            parent.children.push(node);
            Ok(())
        }
        None => Err(corrupt("xml: estructura inválida")),
    }
}

fn push_text(stack: &mut [Element], text: &str) -> Result<(), ConvertError> {
    let parent = stack.last_mut().ok_or_else(|| corrupt("xml: estructura inválida"))?;
    match parent.children.last_mut() {
        Some(Node::Text(prev)) => prev.push_str(text),
        _ => parent.children.push(Node::Text(text.to_owned())),
    }
    Ok(())
}

/// Referencias de entidad: solo las predefinidas y numéricas. Nunca se expanden entidades
/// declaradas (no hay DTD permitido).
fn resolve_ref(r: &quick_xml::events::BytesRef<'_>) -> Result<String, ConvertError> {
    if let Some(c) = r.resolve_char_ref().map_err(|e| corrupt(format_args!("xml: {e}")))? {
        return Ok(c.to_string());
    }
    let name: &str = r.as_ref();
    Ok(match name {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        other => format!("&{other};"),
    })
}

fn element_from(start: &quick_xml::events::BytesStart<'_>) -> Result<Element, ConvertError> {
    let name = start.local_name().as_ref().to_owned();
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|e| corrupt(format_args!("xml: {e}")))?;
        let key = attr.key.local_name().as_ref().to_owned();
        let raw: &str = &attr.value;
        let value = quick_xml::escape::unescape(raw)
            .map_err(|e| corrupt(format_args!("xml: {e}")))?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(Element {
        name,
        attrs,
        children: Vec::new(),
    })
}
