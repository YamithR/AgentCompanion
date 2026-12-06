//! Formatos binarios de Office (OLE/CFB) de Word 97 en adelante (`.doc`) y PowerPoint 97 en adelante
//! (`.ppt`). Solo texto. Sin fórmulas ni tablas complejas: cada celda sale como párrafo. No se leen
//! notas, encabezados ni pies de página.
//!
//! DOC: el flujo `WordDocument` tiene la FIB; su CLX (en `1Table` o `0Table`) guarda la tabla de
//! piezas (PlcPcd) que indica dónde está cada trozo de texto. Las piezas comprimidas son CP-1252 de
//! un byte y las demás UTF-16LE. Solo se lee el rango `ccpText` del cuerpo principal.
//!
//! PPT: el flujo `PowerPoint Document` es una secuencia de registros (cabecera de 8 bytes; los
//! contenedores tienen la versión 0xF). El texto sale de `TextCharsAtom` (UTF-16LE) y
//! `TextBytesAtom` (CP-1252) dentro de cada `SlideContainer`. Los registros `MainMaster` y
//! `Notes` se omiten. Un registro `CryptSession10Container` indica cifrado.
//!
//! Un archivo cifrado da `Encrypted`; uno que no es OLE da `Corrupt`.

use std::io::{Cursor, Read};
use std::path::Path;

use cfb::CompoundFile;

use super::{FormatReader, read_capped};
use crate::ConvertError;
use crate::ctx::Ctx;
use crate::encoding::utf16le_to_string;
use crate::error::{corrupt, limit};
use crate::limits::MAX_XML_DEPTH;
use crate::model::{Block, Doc};

pub(crate) struct Word;
pub(crate) struct PowerPoint;

type Cfb = CompoundFile<Cursor<Vec<u8>>>;

/// Identificador de la FIB (`wIdent`) de Word 97 en adelante.
const FIB_IDENT: u16 = 0xA5EC;
/// Versión mínima de la FIB (`nFib`) con el layout de Word 97 que usa este lector.
const FIB_MIN_NFIB: u16 = 0x00C1;
const FIB_NFIB: usize = 0x02;
const FIB_FLAGS: usize = 0x0A;
const FIB_CCP_TEXT: usize = 0x4C;
const FIB_FC_CLX: usize = 0x1A2;
const FIB_LCB_CLX: usize = 0x1A6;
const FLAG_ENCRYPTED: u16 = 0x0100;
const FLAG_WHICH_TABLE: u16 = 0x0200;
/// Bit 30 del campo `fc` de una pieza: texto CP-1252 (la posición real es `fc / 2`).
const PIECE_COMPRESSED: u32 = 0x4000_0000;
const PIECE_FC_MASK: u32 = 0x3FFF_FFFF;

const REC_HEADER: usize = 8;
const REC_SLIDE: u16 = 0x03EE;
const REC_NOTES: u16 = 0x03F0;
const REC_MAIN_MASTER: u16 = 0x03F8;
const REC_TEXT_CHARS: u16 = 0x0FA0;
const REC_TEXT_BYTES: u16 = 0x0FA8;
const REC_CRYPT_SESSION: u16 = 0x2F14;
const CONTAINER_VERSION: u16 = 0x0F;

impl FormatReader for Word {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let mut file = open_cfb(path, ctx)?;
        let word = stream(&mut file, "WordDocument", ctx)?;
        let blocks = word_blocks(&mut file, &word, ctx)?;
        Ok(Doc { blocks })
    }
}

impl FormatReader for PowerPoint {
    fn read(&self, path: &Path, ctx: &mut Ctx<'_>) -> Result<Doc, ConvertError> {
        let mut file = open_cfb(path, ctx)?;
        let body = stream(&mut file, "PowerPoint Document", ctx)?;
        let mut slides: Vec<Vec<String>> = Vec::new();
        collect_slides(&body, None, 0, &mut slides, ctx)?;

        let mut out = Doc::default();
        for (index, texts) in slides.iter().enumerate() {
            if index > 0 {
                out.push(Block::PageBreak);
            }
            out.push(Block::Heading {
                level: 2,
                text: format!("Diapositiva {}", index + 1),
            });
            let chars: Vec<char> = texts.concat().chars().collect();
            for block in text_blocks(chars) {
                out.push(block);
            }
        }
        Ok(out)
    }
}

/// Abre el contenedor OLE del archivo (con tope de tamaño). Si no es OLE, `Corrupt`.
fn open_cfb(path: &Path, ctx: &mut Ctx<'_>) -> Result<Cfb, ConvertError> {
    let bytes = read_capped(path, ctx.limits.max_input_bytes)?;
    ctx.check()?;
    CompoundFile::open(Cursor::new(bytes)).map_err(|_| corrupt("ole: no es un contenedor OLE"))
}

/// Lee un flujo completo. Ausente → `Corrupt`; mayor que `max_xml_bytes` → `Limit`.
fn stream(file: &mut Cfb, name: &str, ctx: &mut Ctx<'_>) -> Result<Vec<u8>, ConvertError> {
    let cap = ctx.limits.max_xml_bytes;
    let mut reader = file
        .open_stream(name)
        .map_err(|_| corrupt(format_args!("ole: falta el flujo {name}")))?;
    let mut buf = Vec::new();
    reader
        .by_ref()
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| corrupt(format_args!("ole {name}: {e}")))?;
    if buf.len() as u64 > cap {
        return Err(limit("xmlBytes"));
    }
    ctx.add_bytes(buf.len() as u64)?;
    Ok(buf)
}

fn le_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

// ---------------------------------------------------------------------------------------------
// DOC
// ---------------------------------------------------------------------------------------------

/// Una pieza de la tabla: rango de caracteres `[cp_start, cp_end)` y posición en `WordDocument`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    cp_start: u32,
    cp_end: u32,
    fc: usize,
    compressed: bool,
}

/// `fib` es el flujo `WordDocument` completo (la FIB está al principio y el texto en sus offsets).
fn word_blocks(file: &mut Cfb, fib: &[u8], ctx: &mut Ctx<'_>) -> Result<Vec<Block>, ConvertError> {
    if le_u16(fib, 0) != Some(FIB_IDENT) {
        return Err(corrupt("doc: FIB inválida"));
    }
    let nfib = le_u16(fib, FIB_NFIB).ok_or_else(|| corrupt("doc: FIB truncada"))?;
    if nfib < FIB_MIN_NFIB {
        return Err(corrupt("doc: versión anterior a Word 97 no soportada"));
    }
    let flags = le_u16(fib, FIB_FLAGS).ok_or_else(|| corrupt("doc: FIB truncada"))?;
    if flags & FLAG_ENCRYPTED != 0 {
        return Err(ConvertError::Encrypted);
    }
    let table_name = if flags & FLAG_WHICH_TABLE != 0 {
        "1Table"
    } else {
        "0Table"
    };
    let ccp = le_u32(fib, FIB_CCP_TEXT).ok_or_else(|| corrupt("doc: FIB truncada"))?;
    if ccp == 0 {
        return Ok(Vec::new());
    }
    let fc_clx = le_u32(fib, FIB_FC_CLX).ok_or_else(|| corrupt("doc: FIB truncada"))? as usize;
    let lcb_clx = le_u32(fib, FIB_LCB_CLX).ok_or_else(|| corrupt("doc: FIB truncada"))? as usize;

    let table = stream(file, table_name, ctx)?;
    let clx = fc_clx
        .checked_add(lcb_clx)
        .and_then(|end| table.get(fc_clx..end))
        .ok_or_else(|| corrupt("doc: CLX fuera de la tabla"))?;
    let pieces = pieces(clx)?;

    let mut chars: Vec<char> = Vec::new();
    for piece in pieces {
        if piece.cp_start >= ccp {
            break;
        }
        let count = (piece.cp_end.min(ccp) - piece.cp_start) as usize;
        if piece.compressed {
            let bytes = fib_slice(fib, piece.fc, count)?;
            let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
            chars.extend(text.chars());
        } else {
            let bytes = fib_slice(fib, piece.fc, count * 2)?;
            let (pairs, _) = bytes.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
            chars.extend(char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')));
        }
    }
    Ok(text_blocks(chars))
}

/// Rango `[at, at + len)` del flujo `WordDocument`, o `Corrupt` si queda fuera.
fn fib_slice(word: &[u8], at: usize, len: usize) -> Result<&[u8], ConvertError> {
    let end = at
        .checked_add(len)
        .ok_or_else(|| corrupt("doc: pieza fuera de rango"))?;
    word.get(at..end).ok_or_else(|| corrupt("doc: pieza fuera de rango"))
}

/// Piezas de la tabla (`PlcPcd`) dentro del CLX. Salta los `Prc` (tipo 0x01) hasta el `Pcdt` (0x02).
fn pieces(clx: &[u8]) -> Result<Vec<Piece>, ConvertError> {
    let mut at = 0;
    loop {
        match clx.get(at) {
            Some(0x01) => {
                let cb = le_u16(clx, at + 1).ok_or_else(|| corrupt("doc: CLX truncado"))? as usize;
                at = at.checked_add(3 + cb).ok_or_else(|| corrupt("doc: CLX truncado"))?;
            }
            Some(0x02) => break,
            _ => return Err(corrupt("doc: CLX inválido")),
        }
    }
    let lcb = le_u32(clx, at + 1).ok_or_else(|| corrupt("doc: CLX truncado"))? as usize;
    let plc = at
        .checked_add(5)
        .and_then(|from| clx.get(from..from.checked_add(lcb)?))
        .ok_or_else(|| corrupt("doc: PlcPcd truncado"))?;
    if lcb < 4 || !(lcb - 4).is_multiple_of(12) {
        return Err(corrupt("doc: PlcPcd inválido"));
    }
    let n = (lcb - 4) / 12;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let cp_start = le_u32(plc, 4 * i).ok_or_else(|| corrupt("doc: PlcPcd truncado"))?;
        let cp_end = le_u32(plc, 4 * (i + 1)).ok_or_else(|| corrupt("doc: PlcPcd truncado"))?;
        let pcd = 4 * (n + 1) + 8 * i;
        let raw = le_u32(plc, pcd + 2).ok_or_else(|| corrupt("doc: PlcPcd truncado"))?;
        if cp_end < cp_start {
            return Err(corrupt("doc: piezas desordenadas"));
        }
        let compressed = raw & PIECE_COMPRESSED != 0;
        let value = (raw & PIECE_FC_MASK) as usize;
        out.push(Piece {
            cp_start,
            cp_end,
            fc: if compressed { value / 2 } else { value },
            compressed,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Texto con caracteres de control (Word y PowerPoint)
// ---------------------------------------------------------------------------------------------

/// Convierte caracteres de texto de Office en bloques. `\r` y `\x07` (fin de párrafo o de celda)
/// separan párrafos; `\x0B` es salto de línea dentro del párrafo; `\x0C` es salto de página.
/// Los campos de Word muestran el resultado y ocultan el código (`\x13` … `\x14` … `\x15`).
fn text_blocks(chars: impl IntoIterator<Item = char>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para = String::new();
    // Pila de campos: `true` mientras se está dentro del código del campo.
    let mut fields: Vec<bool> = Vec::new();
    for c in chars {
        match c {
            '\u{13}' => fields.push(true),
            '\u{14}' => {
                if let Some(in_code) = fields.last_mut() {
                    *in_code = false;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.iter().any(|&in_code| in_code) => {}
            '\r' | '\u{07}' => flush_para(&mut para, &mut blocks),
            '\u{0C}' => {
                flush_para(&mut para, &mut blocks);
                blocks.push(Block::PageBreak);
            }
            '\u{0B}' => para.push('\n'),
            '\t' => para.push('\t'),
            '\u{1E}' => para.push('-'),
            '\u{A0}' => para.push(' '),
            // Imagen, anotación, objeto dibujado, guion opcional y resto de controles.
            c if c < ' ' => {}
            c => para.push(c),
        }
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

fn flush_para(para: &mut String, blocks: &mut Vec<Block>) {
    let text = para.trim();
    if !text.is_empty() {
        blocks.push(Block::Para { text: text.to_owned() });
    }
    para.clear();
}

// ---------------------------------------------------------------------------------------------
// PPT
// ---------------------------------------------------------------------------------------------

/// Recorre los registros de `data` y añade a `slides` el texto de cada diapositiva. `slide` es el
/// índice de la diapositiva en curso (`None` fuera de diapositivas). Los contenedores anidados se
/// recorren recursivamente con el tope `MAX_XML_DEPTH`.
fn collect_slides(
    data: &[u8],
    slide: Option<usize>,
    depth: usize,
    slides: &mut Vec<Vec<String>>,
    ctx: &mut Ctx<'_>,
) -> Result<(), ConvertError> {
    if depth > MAX_XML_DEPTH {
        return Err(limit("pptDepth"));
    }
    let mut pos = 0;
    while pos + REC_HEADER <= data.len() {
        ctx.check()?;
        let ver_inst = le_u16(data, pos).ok_or_else(|| corrupt("ppt: registro truncado"))?;
        let rec_type = le_u16(data, pos + 2).ok_or_else(|| corrupt("ppt: registro truncado"))?;
        let len = le_u32(data, pos + 4).ok_or_else(|| corrupt("ppt: registro truncado"))? as usize;
        let body_start = pos + REC_HEADER;
        let Some(body_end) = body_start.checked_add(len).filter(|&end| end <= data.len()) else {
            ctx.warn("pptTruncated");
            break;
        };
        let body = &data[body_start..body_end];
        let version = ver_inst & 0x000F;

        match rec_type {
            REC_CRYPT_SESSION => return Err(ConvertError::Encrypted),
            REC_SLIDE if version == CONTAINER_VERSION => {
                slides.push(Vec::new());
                let index = slides.len() - 1;
                collect_slides(body, Some(index), depth + 1, slides, ctx)?;
            }
            REC_NOTES | REC_MAIN_MASTER => {}
            REC_TEXT_CHARS => {
                if let Some(index) = slide {
                    slides[index].push(utf16le_to_string(body));
                }
            }
            REC_TEXT_BYTES => {
                if let Some(index) = slide {
                    let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(body);
                    slides[index].push(text.into_owned());
                }
            }
            _ if version == CONTAINER_VERSION => collect_slides(body, slide, depth + 1, slides, ctx)?,
            _ => {}
        }
        pos = body_end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::{ConvertOptions, convert_file};

    fn ole_with(streams: &[(&str, &[u8])]) -> Vec<u8> {
        let mut comp = CompoundFile::create(Cursor::new(Vec::new())).expect("cfb create");
        for (name, data) in streams {
            let mut s = comp.create_new_stream(format!("/{name}")).expect("stream");
            s.write_all(data).expect("write");
        }
        comp.flush().expect("flush");
        comp.into_inner().into_inner()
    }

    fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).expect("write");
        path
    }

    fn convert(path: &Path) -> Result<crate::ConvertedFile, ConvertError> {
        convert_file(path, &ConvertOptions::default(), &AtomicBool::new(false))
    }

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// FIB mínima de Word 97 con `ccp` caracteres y el CLX dado en `1Table` (o `0Table`).
    fn word_stream(flags: u16, ccp: u32, fc_clx: u32, clx_len: u32, body: &[u8]) -> Vec<u8> {
        let mut word = vec![0u8; 0x200];
        word[0..2].copy_from_slice(&FIB_IDENT.to_le_bytes());
        word[FIB_NFIB..FIB_NFIB + 2].copy_from_slice(&0x00C1u16.to_le_bytes());
        word[FIB_FLAGS..FIB_FLAGS + 2].copy_from_slice(&flags.to_le_bytes());
        word[FIB_CCP_TEXT..FIB_CCP_TEXT + 4].copy_from_slice(&ccp.to_le_bytes());
        word[FIB_FC_CLX..FIB_FC_CLX + 4].copy_from_slice(&fc_clx.to_le_bytes());
        word[FIB_LCB_CLX..FIB_LCB_CLX + 4].copy_from_slice(&clx_len.to_le_bytes());
        word.extend_from_slice(body);
        word
    }

    /// CLX con un único `Pcdt` cuyas piezas son `(cp_start, cp_end, raw_fc)`; el último CP es el final.
    fn clx(pieces: &[(u32, u32, u32)]) -> Vec<u8> {
        let n = pieces.len();
        let lcb = (4 + 12 * n) as u32;
        let mut out = vec![0x02];
        out.extend_from_slice(&lcb.to_le_bytes());
        for (start, _, _) in pieces {
            out.extend_from_slice(&start.to_le_bytes());
        }
        out.extend_from_slice(&pieces.last().expect("una pieza").1.to_le_bytes());
        for (_, _, raw) in pieces {
            // PCD de 8 bytes: flags (2), fc (4) y prm (2).
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&raw.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out
    }

    #[test]
    fn doc_piece_table_mixes_compressed_and_utf16_pieces() {
        let d = tempfile::tempdir().expect("tempdir");
        // Pieza 1: "Hola\r" en CP-1252 en el byte 0x200. Como es comprimida, su fc vale 2 * 0x200.
        // Pieza 2: "Mundo ñ\r" en UTF-16LE en el byte 0x300.
        let mut body = b"Hola\r".to_vec();
        body.resize(0x300 - 0x200, 0);
        body.extend_from_slice(&utf16("Mundo ñ\r"));
        let clx_bytes = clx(&[(0, 5, 0x400 | PIECE_COMPRESSED), (5, 13, 0x300)]);
        let word = word_stream(FLAG_WHICH_TABLE, 13, 0, clx_bytes.len() as u32, &body);
        let file = ole_with(&[("WordDocument", &word), ("1Table", &clx_bytes)]);
        let out = convert(&write(&d, "carta.doc", &file)).expect("doc");
        assert!(out.markdown.contains("Hola"), "{}", out.markdown);
        assert!(out.markdown.contains("Mundo ñ"), "{}", out.markdown);
        assert!(out.markdown.find("Hola") < out.markdown.find("Mundo"));
    }

    #[test]
    fn doc_field_codes_are_hidden_and_results_kept() {
        let d = tempfile::tempdir().expect("tempdir");
        // Campo: \x13 código \x14 resultado \x15, luego texto normal. Texto comprimido en 0x200.
        let text: Vec<u8> = b"\x13HYPERLINK x\x14visible\x15 fin\r".to_vec();
        let len = text.len() as u32;
        let clx_bytes = clx(&[(0, len, 0x400 | PIECE_COMPRESSED)]);
        let word = word_stream(0, len, 0, clx_bytes.len() as u32, &text);
        let file = ole_with(&[("WordDocument", &word), ("0Table", &clx_bytes)]);
        let out = convert(&write(&d, "campo.doc", &file)).expect("doc");
        assert!(out.markdown.contains("visible fin"), "{}", out.markdown);
        assert!(!out.markdown.contains("HYPERLINK"), "{}", out.markdown);
    }

    #[test]
    fn encrypted_doc_is_reported_as_encrypted() {
        let d = tempfile::tempdir().expect("tempdir");
        let clx_bytes = clx(&[(0, 1, 0x100 | PIECE_COMPRESSED)]);
        let word = word_stream(FLAG_ENCRYPTED, 1, 0, clx_bytes.len() as u32, &[b'a'; 0x40]);
        let file = ole_with(&[("WordDocument", &word), ("1Table", &clx_bytes)]);
        assert_eq!(
            convert(&write(&d, "secreto.doc", &file)).unwrap_err(),
            ConvertError::Encrypted
        );
    }

    #[test]
    fn non_ole_doc_is_corrupt() {
        let d = tempfile::tempdir().expect("tempdir");
        let path = write(&d, "falso.doc", b"{\\rtf1 no es word}");
        assert!(matches!(convert(&path), Err(ConvertError::Corrupt(_))));
    }

    #[test]
    fn pieces_outside_the_stream_are_corrupt_not_panics() {
        let d = tempfile::tempdir().expect("tempdir");
        // Desplazamiento 0x3000_0000 bytes: muy fuera del flujo de 0x200 + 2 bytes.
        let clx_bytes = clx(&[(0, 4, 0x3000_0000)]);
        let word = word_stream(0, 4, 0, clx_bytes.len() as u32, b"xx");
        let file = ole_with(&[("WordDocument", &word), ("1Table", &clx_bytes)]);
        assert!(matches!(
            convert(&write(&d, "roto.doc", &file)),
            Err(ConvertError::Corrupt(_))
        ));
    }

    /// Registro: cabecera de 8 bytes (versión/instancia, tipo, longitud) seguida del cuerpo.
    fn rec(version: u16, rec_type: u16, body: &[u8]) -> Vec<u8> {
        let mut out = version.to_le_bytes().to_vec();
        out.extend_from_slice(&rec_type.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn chars_atom(text: &str) -> Vec<u8> {
        rec(0, REC_TEXT_CHARS, &utf16(text))
    }

    fn bytes_atom(text: &[u8]) -> Vec<u8> {
        rec(0, REC_TEXT_BYTES, text)
    }

    fn slide(children: &[u8]) -> Vec<u8> {
        rec(CONTAINER_VERSION, REC_SLIDE, children)
    }

    #[test]
    fn ppt_text_per_slide_in_order_and_masters_skipped() {
        let d = tempfile::tempdir().expect("tempdir");
        let master = rec(CONTAINER_VERSION, REC_MAIN_MASTER, &chars_atom("Plantilla\r"));
        let first = slide(&rec(
            CONTAINER_VERSION,
            0x040C,
            &rec(CONTAINER_VERSION, 0x0F9F, &chars_atom("Titulo\r")),
        ));
        let second = slide(&rec(CONTAINER_VERSION, 0x0F9F, &bytes_atom(b"A\xF1o nuevo\r")));
        let mut stream = rec(CONTAINER_VERSION, 0x03E8, &[]);
        stream.extend_from_slice(&master);
        stream.extend_from_slice(&first);
        stream.extend_from_slice(&second);
        let file = ole_with(&[("PowerPoint Document", &stream)]);
        let out = convert(&write(&d, "deck.ppt", &file)).expect("ppt");
        assert!(out.markdown.contains("## Diapositiva 1\n"), "{}", out.markdown);
        assert!(out.markdown.contains("## Diapositiva 2\n"), "{}", out.markdown);
        assert!(out.markdown.contains("Titulo"));
        assert!(out.markdown.contains("Año nuevo"), "{}", out.markdown);
        assert!(!out.markdown.contains("Plantilla"), "{}", out.markdown);
        assert!(out.markdown.find("Titulo") < out.markdown.find("Año"));
    }

    #[test]
    fn ppt_with_crypt_session_is_encrypted() {
        let d = tempfile::tempdir().expect("tempdir");
        let stream = rec(0x0F, REC_CRYPT_SESSION, &[0u8; 8]);
        let file = ole_with(&[("PowerPoint Document", &stream)]);
        assert_eq!(
            convert(&write(&d, "cifrado.ppt", &file)).unwrap_err(),
            ConvertError::Encrypted
        );
    }

    #[test]
    fn ppt_truncated_record_warns_and_keeps_previous_text() {
        let d = tempfile::tempdir().expect("tempdir");
        let mut stream = slide(&chars_atom("Completa\r"));
        // Registro cuya longitud declarada supera el flujo.
        stream.extend_from_slice(&[0x00, 0x00, 0xA0, 0x0F, 0xFF, 0xFF, 0x00, 0x00, 0x01]);
        let file = ole_with(&[("PowerPoint Document", &stream)]);
        let out = convert(&write(&d, "corte.ppt", &file)).expect("ppt");
        assert!(out.report.warnings.iter().any(|w| w == "pptTruncated"));
        assert!(out.markdown.contains("Completa"));
    }
}
