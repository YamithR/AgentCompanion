//! Acceso guardado a paquetes ZIP (DOCX, PPTX, XLSX, ODS): número de entradas, tamaño
//! descomprimido declarado y real, y detección de cifrado.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use zip::ZipArchive;
use zip::result::ZipError;

use crate::ConvertError;
use crate::ctx::Ctx;
use crate::error::{corrupt, limit};

pub(crate) type Package = ZipArchive<File>;

/// Cabecera de un contenedor OLE2 (CFB). Un OOXML válido es ZIP; si es OLE está cifrado.
const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Abre el paquete y valida límites antes de leer contenido.
pub(crate) fn open(path: &Path, ctx: &Ctx<'_>) -> Result<Package, ConvertError> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 8];
    let mut filled = 0;
    while filled < magic.len() {
        let n = file.read(&mut magic[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    if filled == magic.len() && magic == OLE_MAGIC {
        return Err(ConvertError::Encrypted);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut zip = ZipArchive::new(file).map_err(|e| corrupt(format_args!("zip: {e}")))?;
    if zip.len() > ctx.limits.max_zip_entries {
        return Err(limit("zipEntries"));
    }
    let mut declared: u64 = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|e| corrupt(format_args!("zip: {e}")))?;
        if entry.encrypted() {
            return Err(ConvertError::Encrypted);
        }
        declared = declared.saturating_add(entry.size());
        if declared > ctx.limits.max_uncompressed_bytes {
            return Err(limit("uncompressedBytes"));
        }
    }
    Ok(zip)
}

/// Nombres de todas las entradas, en el orden del archivo.
pub(crate) fn names(zip: &Package) -> Vec<String> {
    zip.file_names()
        .filter_map(Result::ok)
        .map(|name| name.into_owned())
        .collect()
}

/// Lee una entrada completa, con tope de `max_xml_bytes` y presupuesto total.
/// Devuelve `Ok(None)` si la entrada no existe.
pub(crate) fn read_entry(zip: &mut Package, name: &str, ctx: &mut Ctx<'_>) -> Result<Option<Vec<u8>>, ConvertError> {
    let entry = match zip.by_name(name) {
        Ok(entry) => entry,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(corrupt(format_args!("zip {name}: {e}"))),
    };
    let cap = ctx.limits.max_xml_bytes;
    let mut buf = Vec::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| corrupt(format_args!("{name}: {e}")))?;
    if buf.len() as u64 > cap {
        return Err(limit("xmlBytes"));
    }
    ctx.add_bytes(buf.len() as u64)?;
    Ok(Some(buf))
}
