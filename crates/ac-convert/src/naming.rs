//! Nombres de salida sin colisiones. Nunca sobrescribe: solo propone un nombre libre.

use ac_core::settings::OutputNaming;

/// Devuelve el nombre `.md` de salida para `input_name` (solo el nombre base, sin carpeta).
///
/// Orden de candidatos:
/// - [`OutputNaming::StemThenFullName`]: `informe.md`, `informe.pdf.md`, luego `informe.pdf-2.md`, `-3`...
/// - [`OutputNaming::FullName`]: `informe.pdf.md`, luego `informe.pdf-2.md`, `-3`...
///
/// `exists` debe decir si ya existe ese nombre en la carpeta de salida (y si ya fue reservado en
/// el mismo lote). La función no toca el disco: el llamante crea el archivo con `create_new`.
pub fn output_name(input_name: &str, naming: OutputNaming, exists: impl Fn(&str) -> bool) -> String {
    let base = input_name
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("documento")
        .to_owned();
    let stem = match base.rfind('.') {
        Some(i) if i > 0 => base[..i].to_owned(),
        _ => base.clone(),
    };
    let mut candidates = Vec::with_capacity(2);
    if naming == OutputNaming::StemThenFullName {
        candidates.push(format!("{stem}.md"));
    }
    candidates.push(format!("{base}.md"));
    let candidates: Vec<String> = candidates.iter().map(|c| avoid_device_name(c)).collect();
    if let Some(free) = candidates.iter().find(|c| !exists(c)) {
        return free.clone();
    }
    // Límite duro: evita un bucle infinito si `exists` siempre responde que sí.
    for n in 2..=100_000u32 {
        let candidate = avoid_device_name(&format!("{base}-{n}.md"));
        if !exists(&candidate) {
            return candidate;
        }
    }
    avoid_device_name(&format!("{base}-overflow.md"))
}

/// Nombres de dispositivo que Windows reserva en cualquier carpeta: `CON`, `PRN`, `AUX`, `NUL`,
/// `COM0`-`COM9` y `LPT0`-`LPT9`. Windows los compara con la parte anterior al primer punto y
/// sin distinguir mayúsculas, así que `nul.docx.md` no es un archivo (escribe en el dispositivo
/// NUL) y `aux.md` tampoco.
const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT0",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Antepone `_` si el nombre usa un dispositivo reservado. Los espacios finales de la parte
/// anterior al punto también cuentan (`nul .txt` sigue siendo NUL para Windows).
fn avoid_device_name(name: &str) -> String {
    let device = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    if RESERVED_DEVICE_NAMES.iter().any(|r| r.eq_ignore_ascii_case(device)) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn taken(names: &[&str]) -> impl Fn(&str) -> bool {
        let set: HashSet<String> = names.iter().map(|s| s.to_lowercase()).collect();
        move |c: &str| set.contains(&c.to_lowercase())
    }

    #[test]
    fn stem_first_then_full_name_then_numbers() {
        assert_eq!(
            output_name("informe.pdf", OutputNaming::StemThenFullName, taken(&[])),
            "informe.md"
        );
        assert_eq!(
            output_name("informe.pdf", OutputNaming::StemThenFullName, taken(&["informe.md"])),
            "informe.pdf.md"
        );
        assert_eq!(
            output_name(
                "informe.pdf",
                OutputNaming::StemThenFullName,
                taken(&["informe.md", "informe.pdf.md"])
            ),
            "informe.pdf-2.md"
        );
    }

    #[test]
    fn full_name_mode_never_uses_stem() {
        assert_eq!(output_name("a.docx", OutputNaming::FullName, taken(&[])), "a.docx.md");
        assert_eq!(
            output_name("a.docx", OutputNaming::FullName, taken(&["A.DOCX.md"])),
            "a.docx-2.md"
        );
    }

    #[test]
    fn same_stem_different_extensions_do_not_collide() {
        let mut reserved: Vec<String> = Vec::new();
        for input in ["informe.pdf", "informe.docx", "informe.xlsx"] {
            let name = output_name(input, OutputNaming::StemThenFullName, |c| {
                reserved.iter().any(|r| r == c)
            });
            reserved.push(name);
        }
        assert_eq!(reserved, ["informe.md", "informe.docx.md", "informe.xlsx.md"]);
    }

    #[test]
    fn windows_device_names_get_an_underscore_prefix() {
        assert_eq!(
            output_name("aux.pdf", OutputNaming::StemThenFullName, taken(&[])),
            "_aux.md"
        );
        assert_eq!(
            output_name("con.txt", OutputNaming::FullName, taken(&[])),
            "_con.txt.md"
        );
        assert_eq!(
            output_name("NUL.docx", OutputNaming::FullName, taken(&[])),
            "_NUL.docx.md"
        );
        assert_eq!(
            output_name("Lpt9.xlsx", OutputNaming::StemThenFullName, taken(&[])),
            "_Lpt9.md"
        );
        assert_eq!(
            output_name("com1.pdf", OutputNaming::StemThenFullName, taken(&["_com1.md"])),
            "_com1.pdf.md"
        );
    }

    #[test]
    fn names_that_only_contain_a_device_name_are_untouched() {
        assert_eq!(
            output_name("nulls.txt", OutputNaming::StemThenFullName, taken(&[])),
            "nulls.md"
        );
        assert_eq!(
            output_name("console.pdf", OutputNaming::StemThenFullName, taken(&[])),
            "console.md"
        );
    }

    #[test]
    fn strips_directories_and_handles_no_extension() {
        assert_eq!(
            output_name("C:\\dir\\nota", OutputNaming::StemThenFullName, taken(&[])),
            "nota.md"
        );
    }
}
