//! Validación de nombres y rutas relativas (confinamiento a la raíz).

use std::path::{Path, PathBuf};

use crate::ClipError;

/// Longitud máxima (en caracteres) de un nombre nuevo.
pub const MAX_NAME_LEN: usize = 200;
/// Longitud máxima de un componente existente (límite de NTFS).
const MAX_COMPONENT_LEN: usize = 255;

const FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

fn is_reserved(name: &str) -> bool {
    // CON, PRN, AUX, NUL, COM1-9, LPT1-9, también con extensión ("nul.txt") o espacios previos.
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        // Variantes con superíndices que Windows también reserva.
        || matches!(stem.as_str(), "COM¹" | "COM²" | "COM³" | "LPT¹" | "LPT²" | "LPT³")
}

fn check_name(name: &str, max_len: usize) -> Result<(), ClipError> {
    let invalid = |why: &str| Err(ClipError::InvalidName(why.to_owned()));
    if name.is_empty() {
        return invalid("empty");
    }
    if name == "." || name == ".." {
        return invalid("dotName");
    }
    if name.chars().count() > max_len {
        return invalid("tooLong");
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return invalid("trailingDotOrSpace");
    }
    if name.chars().any(|c| c.is_control() || FORBIDDEN_CHARS.contains(&c)) {
        return invalid("forbiddenChar");
    }
    if is_reserved(name) {
        return invalid("reserved");
    }
    Ok(())
}

/// Valida un nombre de archivo o carpeta **nuevo** (crear / renombrar).
pub fn validate_name(name: &str) -> Result<(), ClipError> {
    check_name(name, MAX_NAME_LEN)
}

/// Divide y valida una ruta relativa a la raíz. `""` (o `"/"` final) es la raíz.
/// Rechaza rutas absolutas, letras de unidad, UNC, `..`, `:` (ADS) y NUL.
pub fn parse_rel(rel: &str) -> Result<Vec<&str>, ClipError> {
    if rel.contains('\0') {
        return Err(ClipError::InvalidName("nul".to_owned()));
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        // Absoluta ("\\x"), raíz de unidad actual o UNC ("\\\\server\\share").
        return Err(ClipError::OutsideRoot);
    }
    let bytes = rel.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        // "C:" / "C:\\..." / "C:rel".
        return Err(ClipError::OutsideRoot);
    }
    if rel.contains(':') {
        return Err(ClipError::InvalidName("alternateDataStream".to_owned()));
    }
    let trimmed = rel.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for comp in trimmed.split(['/', '\\']) {
        if comp == ".." {
            return Err(ClipError::OutsideRoot);
        }
        check_name(comp, MAX_COMPONENT_LEN)?;
        parts.push(comp);
    }
    Ok(parts)
}

/// Forma normalizada (barras `/`) de una ruta relativa ya validada.
pub fn join_rel(parts: &[&str]) -> String {
    parts.join("/")
}

/// `rel` + `/` + `name`, o `name` si `rel` es la raíz.
pub fn child_rel(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// Quita el prefijo verbatim (`\\?\`) para mostrar o pasar la ruta a APIs del shell.
pub fn display_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names() {
        for n in [
            "CON",
            "con",
            "Prn",
            "aux.txt",
            "NUL.tar.gz",
            "COM1",
            "com9.md",
            "LPT5",
            "lpt1 .txt",
        ] {
            assert!(matches!(validate_name(n), Err(ClipError::InvalidName(_))), "{n}");
        }
        for n in ["CONSOLE", "COM10", "COM0", "LPT", "nota.txt", "auxiliar"] {
            assert!(validate_name(n).is_ok(), "{n}");
        }
    }

    #[test]
    fn invalid_names() {
        let long = "a".repeat(201);
        for n in [
            "", ".", "..", "a.", "a ", "a<b", "a>b", "a:b", "a\"b", "a/b", "a\\b", "a|b", "a?b", "a*b", "a\tb",
        ] {
            assert!(validate_name(n).is_err(), "{n:?}");
        }
        assert!(validate_name(&long).is_err());
        assert!(validate_name(&"a".repeat(200)).is_ok());
    }

    #[test]
    fn rel_parsing() {
        assert_eq!(parse_rel("").unwrap(), Vec::<&str>::new());
        assert_eq!(parse_rel("a/b\\c/").unwrap(), ["a", "b", "c"]);
        for r in [
            "/a",
            "\\a",
            "\\\\server\\share",
            "C:\\x",
            "c:x",
            "a/../b",
            "..",
            "a\\..",
        ] {
            assert!(matches!(parse_rel(r), Err(ClipError::OutsideRoot)), "{r}");
        }
        for r in ["ab:stream", "dir/n.txt:s", "a\0b", "a//b", "./a", "a/CON", "a/b."] {
            assert!(matches!(parse_rel(r), Err(ClipError::InvalidName(_))), "{r:?}");
        }
    }
}
