//! Pruebas de integración de `ac-clipnotes` (Windows).

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ac_clipnotes::{ClipError, EntryKind, Library, LibraryOptions, SearchLimits};

fn opts(strip: bool) -> LibraryOptions {
    LibraryOptions {
        extensions: ac_core::settings::default_note_extensions(),
        strip_extensions: strip,
    }
}

fn lib(dir: &Path) -> Library {
    Library::open(dir, opts(true)).unwrap()
}

fn names(lib: &Library, rel: &str) -> Vec<String> {
    lib.list(rel).unwrap().entries.into_iter().map(|e| e.name).collect()
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

// ---------------------------------------------------------------------------
// Listado (CN-1, CN-2)

#[test]
fn listing_is_metadata_only_and_survives_locked_file() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "uno").unwrap();
    fs::write(d.path().join("bloqueado.txt"), "secreto").unwrap();
    fs::write(d.path().join("z.md"), "dos").unwrap();
    // Bloqueo exclusivo: ningún otro handle puede leer, escribir ni borrar.
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(d.path().join("bloqueado.txt"))
        .unwrap();

    let l = lib(d.path());
    let listing = l.list("").unwrap();
    let got: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(got, ["a.txt", "bloqueado.txt", "z.md"]);
    let locked = listing.entries.iter().find(|e| e.name == "bloqueado.txt").unwrap();
    assert_eq!(locked.size, 7);
    assert_eq!(l.read("bloqueado.txt"), Err(ClipError::Locked));
    assert_eq!(l.read("a.txt").unwrap(), "uno");
    // La búsqueda tampoco se rompe por el archivo bloqueado.
    let r = l.search("dos", &SearchLimits::default(), &no_cancel()).unwrap();
    assert_eq!(r.hits.len(), 1);
}

#[test]
fn parent_is_none_at_root_and_breadcrumbs() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("uno").join("dos")).unwrap();
    let l = lib(d.path());

    let root = l.list("").unwrap();
    assert_eq!(root.rel, "");
    assert_eq!(root.parent, None);
    assert_eq!(root.breadcrumbs.len(), 1);
    assert_eq!(root.breadcrumbs[0].rel, "");
    assert_eq!(
        root.breadcrumbs[0].name,
        d.path().file_name().unwrap().to_string_lossy()
    );

    let deep = l.list("uno\\dos/").unwrap();
    assert_eq!(deep.rel, "uno/dos");
    assert_eq!(deep.parent.as_deref(), Some("uno"));
    let crumbs: Vec<_> = deep
        .breadcrumbs
        .iter()
        .map(|c| (c.name.as_str(), c.rel.as_str()))
        .collect();
    assert_eq!(crumbs[1..], [("uno", "uno"), ("dos", "uno/dos")]);
    assert_eq!(l.list("uno").unwrap().parent.as_deref(), Some(""));
}

#[test]
fn ordering_filter_hidden_and_strip() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for f in [
        "nota 10.txt",
        "Nota 2.md",
        "nota 1.txt",
        "árbol.txt",
        "Zeta.txt",
        "abeja.txt",
        "foto.png",
        "sin_ext",
    ] {
        fs::write(p.join(f), "x").unwrap();
    }
    for f in [".oculto.txt", "~$borrador.txt"] {
        fs::write(p.join(f), "x").unwrap();
    }
    fs::write(p.join("hidden.txt"), "x").unwrap();
    let st = std::process::Command::new("attrib")
        .arg("+h")
        .arg(p.join("hidden.txt"))
        .status()
        .unwrap();
    assert!(st.success());
    fs::write(p.join("system.txt"), "x").unwrap();
    let st = std::process::Command::new("attrib")
        .arg("+s")
        .arg(p.join("system.txt"))
        .status()
        .unwrap();
    assert!(st.success());
    fs::create_dir(p.join("Carpeta 10")).unwrap();
    fs::create_dir(p.join("carpeta 9")).unwrap();
    fs::create_dir(p.join(".git")).unwrap();

    let l = lib(p);
    let listing = l.list("").unwrap();
    let got: Vec<_> = listing
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.display_name.as_str(), e.kind))
        .collect();
    assert_eq!(
        got,
        [
            ("carpeta 9", "carpeta 9", EntryKind::Folder),
            ("Carpeta 10", "Carpeta 10", EntryKind::Folder),
            ("abeja.txt", "abeja", EntryKind::Note),
            ("árbol.txt", "árbol", EntryKind::Note),
            ("nota 1.txt", "nota 1", EntryKind::Note),
            ("Nota 2.md", "Nota 2", EntryKind::Note),
            ("nota 10.txt", "nota 10", EntryKind::Note),
            ("Zeta.txt", "Zeta", EntryKind::Note),
        ]
    );
    assert_eq!(listing.entries[2].rel, "abeja.txt");
    assert!(listing.entries[2].modified_ms.unwrap() > 0);

    // Sin strip: display_name = name.
    let l2 = Library::open(p, opts(false)).unwrap();
    assert!(l2.list("").unwrap().entries.iter().all(|e| e.display_name == e.name));

    // Lista vacía = todos los archivos.
    let all = Library::open(
        p,
        LibraryOptions {
            extensions: vec![],
            strip_extensions: true,
        },
    )
    .unwrap();
    let n = names(&all, "");
    assert!(n.contains(&"foto.png".to_owned()) && n.contains(&"sin_ext".to_owned()));
    assert!(!n.contains(&"hidden.txt".to_owned()) && !n.contains(&".oculto.txt".to_owned()));

    // Extensiones con punto/mayúsculas se normalizan.
    let png = Library::open(
        p,
        LibraryOptions {
            extensions: vec![".PNG".into()],
            strip_extensions: false,
        },
    )
    .unwrap();
    assert_eq!(names(&png, ""), ["carpeta 9", "Carpeta 10", "foto.png"]);
}

// ---------------------------------------------------------------------------
// Confinamiento

#[test]
fn confinement_rejections() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub").join("n.txt"), "x").unwrap();
    let l = lib(d.path());
    let outside = [
        "..",
        "../",
        "sub/../..",
        "sub/../../x.txt",
        "..\\x.txt",
        "/Windows",
        "\\Windows",
        "C:\\Windows",
        "C:/Windows/win.ini",
        "c:win.ini",
        "\\\\server\\share\\x.txt",
        "//server/share",
        "\\\\?\\C:\\Windows",
    ];
    for r in outside {
        assert_eq!(l.list(r).err(), Some(ClipError::OutsideRoot), "list {r}");
        assert_eq!(l.read(r).err(), Some(ClipError::OutsideRoot), "read {r}");
    }
    for r in [
        "sub/n.txt:secreto",
        "sub/n.txt::$DATA",
        "sub\0n.txt",
        "sub/./n.txt",
        "sub//n.txt",
        "sub/CON",
    ] {
        assert!(matches!(l.read(r), Err(ClipError::InvalidName(_))), "read {r:?}");
    }
    // ".." en las operaciones de escritura.
    assert_eq!(l.create_note("..", "x", "").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.create_folder("../", "x").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.write("../x.txt", "").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.rename("../x.txt", "y").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.delete("..").err(), Some(ClipError::OutsideRoot));
    // La raíz no se puede renombrar ni borrar.
    assert!(matches!(l.rename("", "y"), Err(ClipError::InvalidName(_))));
    assert!(matches!(l.delete(""), Err(ClipError::InvalidName(_))));
    // Nombres con separadores no permiten escapar.
    assert!(matches!(
        l.create_note("", "..\\fuera", ""),
        Err(ClipError::InvalidName(_))
    ));
    assert!(matches!(
        l.rename("sub/n.txt", "../n.txt"),
        Err(ClipError::InvalidName(_))
    ));
    assert_eq!(l.read("no-existe.txt"), Err(ClipError::NotFound));
    assert_eq!(l.list("no-existe").err(), Some(ClipError::NotFound));
    assert_eq!(l.list("sub/n.txt").err(), Some(ClipError::NotFound));
}

#[test]
fn junction_pointing_outside_is_rejected() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("root");
    let outside = base.path().join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secreto.txt"), "no").unwrap();
    fs::create_dir(root.join("dentro")).unwrap();
    fs::write(root.join("dentro").join("ok.txt"), "si").unwrap();

    let link = root.join("enlace");
    let ok = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(&outside)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("mklink /J no disponible; se omite la prueba");
        return;
    }
    let inner = root.join("enlace-dentro");
    let inner_ok = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&inner)
        .arg(root.join("dentro"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let l = lib(&root);
    let n = names(&l, "");
    assert!(
        !n.contains(&"enlace".to_owned()),
        "la junction hacia fuera no se lista: {n:?}"
    );
    assert_eq!(l.list("enlace").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.read("enlace/secreto.txt").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.write("enlace/secreto.txt", "pwn").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.create_note("enlace", "x", "pwn").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.create_folder("enlace", "x").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.rename("enlace/secreto.txt", "y").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.delete("enlace/secreto.txt").err(), Some(ClipError::OutsideRoot));
    assert_eq!(l.delete("enlace").err(), Some(ClipError::OutsideRoot));
    assert_eq!(fs::read_to_string(outside.join("secreto.txt")).unwrap(), "no");
    let r = l.search("secreto", &SearchLimits::default(), &no_cancel()).unwrap();
    assert!(r.hits.is_empty());
    let r = l.search("no", &SearchLimits::default(), &no_cancel()).unwrap();
    assert!(r.hits.iter().all(|h| !h.entry.rel.starts_with("enlace/")));

    if inner_ok {
        // Una junction hacia dentro de la raíz sí se lista y se puede leer.
        assert!(names(&l, "").contains(&"enlace-dentro".to_owned()));
        assert_eq!(l.read("enlace-dentro/ok.txt").unwrap(), "si");
        // La búsqueda no la sigue (evita duplicados y ciclos): solo aparece una vez.
        let r = l.search("ok", &SearchLimits::default(), &no_cancel()).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].entry.rel, "dentro/ok.txt");
    }
}

#[test]
fn reserved_and_invalid_names_rejected_on_create_and_rename() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    fs::write(d.path().join("a.txt"), "x").unwrap();
    let long = "n".repeat(201);
    let bad = [
        "", " ", ".", "..", "CON", "con.txt", "NUL", "aux.md", "PRN", "COM1", "com9.txt", "LPT1", "lpt9.md", "a<b",
        "a>b", "a:b", "a\"b", "a/b", "a\\b", "a|b", "a?b", "a*b", "a\u{7}b", "fin.", ".oculto", "~$tmp", &long,
    ];
    for n in bad {
        assert!(
            matches!(l.create_note("", n, ""), Err(ClipError::InvalidName(_))),
            "note {n:?}"
        );
        assert!(
            matches!(l.create_folder("", n), Err(ClipError::InvalidName(_))),
            "folder {n:?}"
        );
        assert!(
            matches!(l.rename("a.txt", n), Err(ClipError::InvalidName(_))),
            "rename {n:?}"
        );
    }
    // 197 + ".txt" = 201 -> demasiado largo tras añadir la extensión.
    assert!(matches!(
        l.create_note("", &"n".repeat(197), ""),
        Err(ClipError::InvalidName(_))
    ));
    assert!(l.create_note("", &"n".repeat(196), "").is_ok());
}

// ---------------------------------------------------------------------------
// Crear / renombrar / borrar

#[test]
fn create_note_and_folder() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    let e = l.create_note("", "Nominación", "hola").unwrap();
    assert_eq!(e.name, "Nominación.txt");
    assert_eq!(e.display_name, "Nominación");
    assert_eq!(e.rel, "Nominación.txt");
    assert_eq!(e.kind, EntryKind::Note);
    assert_eq!(e.size, 4);
    assert_eq!(l.read("Nominación.txt").unwrap(), "hola");

    assert_eq!(l.create_note("", "readme.md", "").unwrap().name, "readme.md");
    assert_eq!(l.create_note("", "v1.2", "").unwrap().name, "v1.2.txt");
    assert!(matches!(
        l.create_note("", "Nominación", "otra").err(),
        Some(ClipError::AlreadyExists(_))
    ));
    assert!(matches!(
        l.create_note("", "nominación.txt", "otra").err(),
        Some(ClipError::AlreadyExists(_))
    ));

    let f = l.create_folder("", "Plantillas").unwrap();
    assert_eq!((f.rel.as_str(), f.kind), ("Plantillas", EntryKind::Folder));
    assert!(matches!(
        l.create_folder("", "plantillas").err(),
        Some(ClipError::AlreadyExists(_))
    ));
    let n = l.create_note("Plantillas", "correo", "x").unwrap();
    assert_eq!(n.rel, "Plantillas/correo.txt");
    assert_eq!(l.create_note("no-existe", "x", "").err(), Some(ClipError::NotFound));
}

#[test]
fn rename_keeps_extension_when_stripped() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub").join("vieja.md"), "x").unwrap();
    fs::write(d.path().join("sub").join("otra.md"), "y").unwrap();
    let l = lib(d.path());

    let e = l.rename("sub/vieja.md", "nueva").unwrap();
    assert_eq!(
        (e.name.as_str(), e.rel.as_str(), e.display_name.as_str()),
        ("nueva.md", "sub/nueva.md", "nueva")
    );
    assert!(d.path().join("sub").join("nueva.md").exists());
    assert!(!d.path().join("sub").join("vieja.md").exists());

    // Con extensión explícita se respeta.
    assert_eq!(l.rename("sub/nueva.md", "nueva.txt").unwrap().name, "nueva.txt");
    // Conflicto.
    assert!(matches!(
        l.rename("sub/nueva.txt", "otra.md").err(),
        Some(ClipError::AlreadyExists(_))
    ));
    assert!(matches!(
        l.rename("sub/nueva.txt", "Otra.MD").err(),
        Some(ClipError::AlreadyExists(_))
    ));
    assert_eq!(fs::read_to_string(d.path().join("sub").join("otra.md")).unwrap(), "y");
    // Solo mayúsculas: se permite.
    assert_eq!(l.rename("sub/otra.md", "OTRA").unwrap().name, "OTRA.md");
    assert!(names(&l, "sub").contains(&"OTRA.md".to_owned()));
    // Carpetas: sin extensión añadida.
    assert_eq!(l.rename("sub", "Sub Dos").unwrap().rel, "Sub Dos");
    // Sin strip: el nombre nuevo se usa tal cual.
    let l2 = Library::open(d.path(), opts(false)).unwrap();
    assert_eq!(l2.rename("Sub Dos/OTRA.md", "plano").unwrap().name, "plano");
    assert_eq!(l.rename("no-existe.txt", "x").err(), Some(ClipError::NotFound));
}

/// Mueve un archivo a la Papelera de reciclaje real del usuario. Se marca `#[ignore]`
/// porque necesita el shell de Windows (IFileOperation) y deja un elemento en la papelera.
/// Ejecutar con `cargo test -p ac-clipnotes -- --ignored`.
#[test]
#[ignore = "usa la Papelera de reciclaje del shell de Windows"]
fn delete_goes_to_recycle_bin() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("carpeta")).unwrap();
    fs::write(d.path().join("carpeta").join("dentro.txt"), "x").unwrap();
    fs::write(d.path().join("ac-clipnotes-test-borrar.txt"), "x").unwrap();
    let l = lib(d.path());
    l.delete("ac-clipnotes-test-borrar.txt").unwrap();
    assert!(!d.path().join("ac-clipnotes-test-borrar.txt").exists());
    l.delete("carpeta").unwrap();
    assert!(!d.path().join("carpeta").exists());
    assert_eq!(
        l.delete("ac-clipnotes-test-borrar.txt").err(),
        Some(ClipError::NotFound)
    );
}

#[test]
fn delete_missing_is_not_found() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    assert_eq!(l.delete("nada.txt").err(), Some(ClipError::NotFound));
}

// ---------------------------------------------------------------------------
// Codificaciones

#[test]
fn encodings_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let l = lib(p);

    // UTF-8 con BOM: se quita al leer y se conserva al escribir.
    fs::write(p.join("bom.txt"), b"\xEF\xBB\xBFcaf\xC3\xA9").unwrap();
    assert_eq!(l.read("bom.txt").unwrap(), "café");
    l.write("bom.txt", "té").unwrap();
    assert_eq!(fs::read(p.join("bom.txt")).unwrap(), b"\xEF\xBB\xBFt\xC3\xA9");

    // UTF-8 sin BOM.
    fs::write(p.join("plain.txt"), "hola").unwrap();
    l.write("plain.txt", "adiós").unwrap();
    assert_eq!(fs::read(p.join("plain.txt")).unwrap(), "adiós".as_bytes());

    // UTF-16 LE con BOM.
    let mut le = vec![0xFF, 0xFE];
    for u in "Ñandú\r\nlínea".encode_utf16() {
        le.extend_from_slice(&u.to_le_bytes());
    }
    fs::write(p.join("utf16le.txt"), &le).unwrap();
    assert_eq!(l.read("utf16le.txt").unwrap(), "Ñandú\r\nlínea");
    let e = l.write("utf16le.txt", "uno\ndos").unwrap();
    let mut expected = vec![0xFF, 0xFE];
    for u in "uno\r\ndos".encode_utf16() {
        expected.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(fs::read(p.join("utf16le.txt")).unwrap(), expected);
    assert_eq!(e.size, expected.len() as u64);
    assert_eq!(l.read("utf16le.txt").unwrap(), "uno\r\ndos");

    // UTF-16 BE con BOM.
    let mut be = vec![0xFE, 0xFF];
    for u in "año".encode_utf16() {
        be.extend_from_slice(&u.to_be_bytes());
    }
    fs::write(p.join("utf16be.txt"), &be).unwrap();
    assert_eq!(l.read("utf16be.txt").unwrap(), "año");
    l.write("utf16be.txt", "año 2").unwrap();
    assert_eq!(
        &fs::read(p.join("utf16be.txt")).unwrap()[..4],
        &[0xFE, 0xFF, 0x00, b'a']
    );
    assert_eq!(l.read("utf16be.txt").unwrap(), "año 2");

    // Windows-1252 (UTF-8 inválido).
    fs::write(p.join("cp1252.txt"), b"Se\xF1or \x80 caf\xE9").unwrap();
    assert_eq!(l.read("cp1252.txt").unwrap(), "Señor € café");
    l.write("cp1252.txt", "Señora").unwrap();
    assert_eq!(fs::read(p.join("cp1252.txt")).unwrap(), b"Se\xF1ora");
}

#[test]
fn write_preserves_line_endings() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let l = lib(p);
    fs::write(p.join("crlf.txt"), "a\r\nb\r\n").unwrap();
    l.write("crlf.txt", "uno\ndos\r\ntres\n").unwrap();
    assert_eq!(
        fs::read_to_string(p.join("crlf.txt")).unwrap(),
        "uno\r\ndos\r\ntres\r\n"
    );

    fs::write(p.join("lf.txt"), "a\nb\n").unwrap();
    l.write("lf.txt", "uno\r\ndos\r\n").unwrap();
    assert_eq!(fs::read_to_string(p.join("lf.txt")).unwrap(), "uno\ndos\n");

    // Sin saltos en el original: se respeta lo recibido.
    fs::write(p.join("one.txt"), "a").unwrap();
    l.write("one.txt", "x\r\ny").unwrap();
    assert_eq!(fs::read_to_string(p.join("one.txt")).unwrap(), "x\r\ny");

    // Sin restos temporales (el .tmp empieza por "." y no se lista de todos modos).
    let leftovers = fs::read_dir(p)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp"));
    assert_eq!(leftovers.count(), 0);
    assert_eq!(l.write("nada.txt", "x").err(), Some(ClipError::NotFound));
}

#[test]
fn write_to_locked_file_fails_cleanly() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("b.txt"), "orig").unwrap();
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(d.path().join("b.txt"))
        .unwrap();
    let l = lib(d.path());
    let err = l.write("b.txt", "nuevo").unwrap_err();
    assert_eq!(err, ClipError::Locked);
}

#[test]
fn read_too_large() {
    let d = tempfile::tempdir().unwrap();
    let f = fs::File::create(d.path().join("grande.txt")).unwrap();
    f.set_len(ac_clipnotes::MAX_READ_BYTES + 1).unwrap();
    drop(f);
    fs::write(
        d.path().join("justo.txt"),
        vec![b'a'; ac_clipnotes::MAX_READ_BYTES as usize],
    )
    .unwrap();
    let l = lib(d.path());
    assert_eq!(l.read("grande.txt"), Err(ClipError::TooLarge));
    assert_eq!(
        l.read("justo.txt").unwrap().len(),
        ac_clipnotes::MAX_READ_BYTES as usize
    );
    // El listado no se ve afectado por el tamaño.
    assert_eq!(names(&l, "").len(), 2);
}

// ---------------------------------------------------------------------------
// Búsqueda

fn search_fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir_all(p.join("Correos").join("RRHH")).unwrap();
    fs::write(p.join("Correos").join("RRHH").join("Nominación.txt"), "Estimado equipo").unwrap();
    fs::write(
        p.join("Correos").join("respuesta.md"),
        format!("{}\nla NOMINACIÓN del mes\n{}", "a".repeat(200), "b"),
    )
    .unwrap();
    fs::write(p.join("otra.txt"), "nada que ver").unwrap();
    fs::write(p.join("imagen.png"), "nominacion").unwrap(); // extensión no permitida
    fs::write(p.join(".oculta.txt"), "nominacion").unwrap(); // excluida
    d
}

#[test]
fn search_name_content_and_diacritics() {
    let d = search_fixture();
    let l = lib(d.path());
    let r = l
        .search("  nominacion ", &SearchLimits::default(), &no_cancel())
        .unwrap();
    assert!(!r.truncated);
    assert_eq!(r.scanned_files, 3);
    let got: Vec<_> = r.hits.iter().map(|h| (h.entry.rel.as_str(), h.matched_name)).collect();
    assert_eq!(
        got,
        [("Correos/RRHH/Nominación.txt", true), ("Correos/respuesta.md", false)]
    );
    assert_eq!(r.hits[0].snippet, None);
    let snip = r.hits[1].snippet.as_deref().unwrap();
    assert!(snip.contains("NOMINACIÓN del mes"), "{snip}");
    assert!(!snip.contains('\n'));
    assert!(snip.chars().count() <= 82, "{snip}");

    // Consulta con diacríticos encuentra texto sin ellos y viceversa; carpetas por nombre.
    let r = l.search("ESTIMADO", &SearchLimits::default(), &no_cancel()).unwrap();
    assert_eq!(r.hits.len(), 1);
    let r = l.search("rrhh", &SearchLimits::default(), &no_cancel()).unwrap();
    assert_eq!(r.hits[0].entry.kind, EntryKind::Folder);
    assert_eq!(r.hits[0].entry.rel, "Correos/RRHH");
    let r = l.search("Ótra", &SearchLimits::default(), &no_cancel()).unwrap();
    assert_eq!(r.hits.len(), 1);
    assert!(
        l.search("", &SearchLimits::default(), &no_cancel())
            .unwrap()
            .hits
            .is_empty()
    );
}

#[test]
fn search_limits_and_cancel() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..30 {
        fs::write(d.path().join(format!("nota {i}.txt")), "contenido común").unwrap();
    }
    fs::write(d.path().join("grande.txt"), format!("{}común", "x".repeat(2000))).unwrap();
    let l = lib(d.path());

    let lim = SearchLimits {
        max_results: 5,
        ..Default::default()
    };
    let r = l.search("común", &lim, &no_cancel()).unwrap();
    assert_eq!(r.hits.len(), 5);
    assert!(r.truncated);

    let lim = SearchLimits {
        max_files: 10,
        ..Default::default()
    };
    let r = l.search("común", &lim, &no_cancel()).unwrap();
    assert_eq!(r.scanned_files, 10);
    assert!(r.truncated);

    // Archivos mayores que max_file_bytes: no se examina el contenido.
    let lim = SearchLimits {
        max_file_bytes: 100,
        ..Default::default()
    };
    let r = l.search("común", &lim, &no_cancel()).unwrap();
    assert_eq!(r.hits.len(), 30);
    assert!(!r.truncated);
    assert!(r.hits.iter().all(|h| h.entry.name != "grande.txt"));
    // ... pero el nombre sí.
    assert_eq!(l.search("grande", &lim, &no_cancel()).unwrap().hits.len(), 1);

    let lim = SearchLimits {
        time_budget: Duration::ZERO,
        ..Default::default()
    };
    let r = l.search("común", &lim, &no_cancel()).unwrap();
    assert!(r.truncated);
    assert!(r.hits.is_empty());

    let cancelled = AtomicBool::new(true);
    let r = l.search("común", &SearchLimits::default(), &cancelled).unwrap();
    assert!(r.truncated);
    assert!(r.hits.is_empty());

    let r = l.search("común", &SearchLimits::default(), &no_cancel()).unwrap();
    assert_eq!(r.hits.len(), 31);
    assert!(!r.truncated);
}

// ---------------------------------------------------------------------------
// Serialización

#[test]
fn serde_shapes() {
    assert_eq!(
        serde_json::to_value(ClipError::NotFound).unwrap(),
        serde_json::json!({"kind": "notFound"})
    );
    assert_eq!(
        serde_json::to_value(ClipError::InvalidName("reserved".into())).unwrap(),
        serde_json::json!({"kind": "invalidName", "detail": "reserved"})
    );
    assert_eq!(
        serde_json::to_value(ClipError::OutsideRoot).unwrap()["kind"],
        "outsideRoot"
    );
    let back: ClipError = serde_json::from_value(serde_json::json!({"kind": "locked"})).unwrap();
    assert_eq!(back, ClipError::Locked);

    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "x").unwrap();
    let v = serde_json::to_value(lib(d.path()).list("").unwrap()).unwrap();
    assert_eq!(v["parent"], serde_json::Value::Null);
    let e = &v["entries"][0];
    assert_eq!(e["displayName"], "a");
    assert_eq!(e["kind"], "note");
    assert!(e["modifiedMs"].is_i64());
    let lim = serde_json::to_value(SearchLimits::default()).unwrap();
    assert_eq!(
        lim,
        serde_json::json!({"maxResults": 200, "maxFiles": 20000, "maxFileBytes": 1048576, "timeBudget": 1500})
    );
}

#[test]
fn open_requires_existing_dir() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(
        Library::open(&d.path().join("no"), opts(true)).err(),
        Some(ClipError::NotFound)
    );
    fs::write(d.path().join("f.txt"), "x").unwrap();
    assert_eq!(
        Library::open(&d.path().join("f.txt"), opts(true)).err(),
        Some(ClipError::NotFound)
    );
    let l = lib(d.path());
    assert!(l.root().is_absolute());
    assert!(!l.root_display().to_string_lossy().starts_with(r"\\?\"));
}

#[test]
fn library_is_send_sync_clone() {
    fn assert_traits<T: Send + Sync + Clone>() {}
    assert_traits::<Library>();
}

// ---------------------------------------------------------------------------
// Regresiones de revisión

/// `rename` nunca reemplaza otro archivo: NTFS distingue `k` de `K` (KELVIN SIGN, U+212A) aunque
/// `to_lowercase` los iguale, y antes el renombrado «solo mayúsculas» destruía el destino.
#[test]
fn rename_never_overwrites_a_distinct_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let l = lib(p);
    for (a, b) in [("k.txt", "\u{212A}.txt"), ("ω.txt", "\u{2126}.txt")] {
        fs::write(p.join(a), "SOURCE").unwrap();
        fs::write(p.join(b), "VICTIM").unwrap();
        let distinct = fs::read_dir(p).unwrap().count() == 2;
        if distinct {
            assert!(
                matches!(l.rename(a, b).err(), Some(ClipError::AlreadyExists(_))),
                "{a} -> {b}"
            );
            assert_eq!(fs::read_to_string(p.join(a)).unwrap(), "SOURCE");
            assert_eq!(fs::read_to_string(p.join(b)).unwrap(), "VICTIM");
        } else {
            eprintln!("el volumen no distingue {a} de {b}; se omite");
        }
        for e in fs::read_dir(p).unwrap() {
            fs::remove_file(e.unwrap().path()).unwrap();
        }
    }
    // Un cambio solo de mayúsculas del mismo archivo sigue funcionando.
    fs::write(p.join("nota.txt"), "x").unwrap();
    assert_eq!(l.rename("nota.txt", "NOTA").unwrap().name, "NOTA.txt");
    assert_eq!(names(&l, ""), vec!["NOTA.txt"]);
    // Y un destino existente distinto sigue siendo un conflicto (también para carpetas).
    fs::create_dir(p.join("A")).unwrap();
    fs::create_dir(p.join("B")).unwrap();
    assert!(matches!(l.rename("A", "b").err(), Some(ClipError::CannotReplace(_))));
    assert!(p.join("A").is_dir() && p.join("B").is_dir());
    // Cambio solo de mayúsculas de una carpeta: es la misma entrada, no un destino ocupado.
    assert_eq!(l.rename("A", "a").unwrap().name, "a");
    assert!(p.join("a").is_dir());
}

/// Con «ocultar extensiones» el diálogo muestra el nombre sin extensión: si contiene un punto
/// («v1.2») la extensión real no debe perderse.
#[test]
fn rename_with_dotted_display_name_keeps_extension() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(p.join("Reunión v1.2.txt"), "x").unwrap();
    fs::write(p.join("cliente S.A.md"), "y").unwrap();
    let l = lib(p);
    let shown: Vec<String> = l
        .list("")
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.display_name)
        .collect();
    assert!(shown.contains(&"Reunión v1.2".to_owned()));

    // Aceptar el nombre mostrado sin cambios: no cambia nada.
    let e = l.rename("Reunión v1.2.txt", "Reunión v1.2").unwrap();
    assert_eq!(e.name, "Reunión v1.2.txt");
    let e = l.rename("Reunión v1.2.txt", "Notas 2024.01").unwrap();
    assert_eq!(
        (e.name.as_str(), e.display_name.as_str()),
        ("Notas 2024.01.txt", "Notas 2024.01")
    );
    let e = l.rename("cliente S.A.md", "cliente S.L.").unwrap_err();
    assert_eq!(e, ClipError::InvalidName("trailingDotOrSpace".into()));
    let e = l.rename("cliente S.A.md", "cliente S.L").unwrap();
    assert_eq!(e.name, "cliente S.L.md");
    // Una extensión de nota explícita se respeta.
    assert_eq!(l.rename("cliente S.L.md", "cliente.txt").unwrap().name, "cliente.txt");
    assert_eq!(names(&l, "").len(), 2, "ninguna nota desaparece del listado");

    // Lista de extensiones vacía (todos los archivos): se conserva salvo que se escriba la misma.
    let all = Library::open(
        p,
        LibraryOptions {
            extensions: Vec::new(),
            strip_extensions: true,
        },
    )
    .unwrap();
    assert_eq!(
        all.rename("cliente.txt", "cliente v2.0").unwrap().name,
        "cliente v2.0.txt"
    );
    assert_eq!(all.rename("cliente v2.0.txt", "final.TXT").unwrap().name, "final.TXT");
}

#[test]
fn save_detects_external_changes() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(p.join("n.txt"), "uno\n").unwrap();
    let l = lib(p);
    let doc = l.open_note("n.txt").unwrap();
    assert_eq!((doc.text.as_str(), doc.lossy), ("uno\n", false));

    // Otro programa añade una línea mientras el editor está abierto.
    fs::write(p.join("n.txt"), "uno\nexterna\n").unwrap();
    assert_eq!(
        l.write_checked("n.txt", "UNO\n", Some(&doc.version)).err(),
        Some(ClipError::Conflict)
    );
    assert_eq!(
        fs::read_to_string(p.join("n.txt")).unwrap(),
        "uno\nexterna\n",
        "intacto"
    );

    // Recargar y guardar.
    let doc = l.open_note("n.txt").unwrap();
    l.write_checked("n.txt", "uno\nexterna\nmía\n", Some(&doc.version))
        .unwrap();
    assert_eq!(fs::read_to_string(p.join("n.txt")).unwrap(), "uno\nexterna\nmía\n");
    // Sin versión (sobrescribir a propósito) se guarda.
    l.write_checked("n.txt", "x", None).unwrap();
    assert_eq!(fs::read_to_string(p.join("n.txt")).unwrap(), "x");
}

#[test]
fn lossy_note_is_never_rewritten() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let original = b"\xEF\xBB\xBFabc\xFFdef".to_vec();
    fs::write(p.join("bad.txt"), &original).unwrap();
    let l = lib(p);
    let doc = l.open_note("bad.txt").unwrap();
    assert!(doc.lossy);
    assert_eq!(
        l.write_checked("bad.txt", &format!("{}!", doc.text), Some(&doc.version))
            .err(),
        Some(ClipError::Lossy)
    );
    assert_eq!(l.write("bad.txt", "x").err(), Some(ClipError::Lossy));
    assert_eq!(fs::read(p.join("bad.txt")).unwrap(), original, "bytes intactos");

    // UTF-16 con un byte final suelto.
    fs::write(p.join("odd.txt"), [0xFF, 0xFE, b'a', 0, b'b']).unwrap();
    assert!(l.open_note("odd.txt").unwrap().lossy);
    assert_eq!(l.write("odd.txt", "a").err(), Some(ClipError::Lossy));
}

// ---------------------------------------------------------------------------
// Renombrado con sobrescritura explícita (tras confirmación de la UI)

#[test]
fn rename_without_flag_reports_the_existing_target() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub").join("destino.txt"), "viejo").unwrap();
    fs::write(d.path().join("sub").join("origen.txt"), "nuevo").unwrap();
    match l.rename("sub/origen.txt", "destino") {
        Err(ClipError::AlreadyExists(target)) => assert_eq!(target, "sub/destino.txt"),
        other => panic!("esperaba AlreadyExists, llegó {other:?}"),
    }
    // Sin el flag nada cambia.
    assert_eq!(
        fs::read_to_string(d.path().join("sub").join("destino.txt")).unwrap(),
        "viejo"
    );
    assert_eq!(
        fs::read_to_string(d.path().join("sub").join("origen.txt")).unwrap(),
        "nuevo"
    );
}

#[test]
fn rename_overwrite_replaces_the_file_atomically() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    fs::write(d.path().join("destino.txt"), "viejo").unwrap();
    fs::write(d.path().join("origen.txt"), "nuevo").unwrap();
    let e = l.rename_overwrite("origen.txt", "destino").unwrap();
    assert_eq!(e.rel, "destino.txt");
    assert_eq!(fs::read_to_string(d.path().join("destino.txt")).unwrap(), "nuevo");
    assert!(!d.path().join("origen.txt").exists());
    assert_eq!(names(&l, ""), vec!["destino.txt"]);
}

#[test]
fn rename_overwrite_never_replaces_a_folder() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    // Con «ocultar extensiones» el nombre final es «carpeta.txt»: esa carpeta es el destino.
    fs::create_dir(d.path().join("carpeta.txt")).unwrap();
    fs::write(d.path().join("nota.txt"), "x").unwrap();
    assert!(matches!(
        l.rename_overwrite("nota.txt", "carpeta"),
        Err(ClipError::CannotReplace(_))
    ));
    assert!(d.path().join("carpeta.txt").is_dir());
    assert_eq!(fs::read_to_string(d.path().join("nota.txt")).unwrap(), "x");
    // Sin confirmación tampoco: un destino carpeta nunca se ofrece para reemplazo.
    assert!(matches!(
        l.rename("nota.txt", "carpeta"),
        Err(ClipError::CannotReplace(_))
    ));
}

#[test]
fn folder_cannot_replace_an_existing_file() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    fs::create_dir(d.path().join("origen")).unwrap();
    fs::write(d.path().join("destino.txt"), "viejo").unwrap();
    assert!(matches!(
        l.rename("origen", "destino.txt"),
        Err(ClipError::CannotReplace(_))
    ));
    assert!(matches!(
        l.rename_overwrite("origen", "destino.txt"),
        Err(ClipError::CannotReplace(_))
    ));
    assert!(d.path().join("origen").is_dir());
    assert_eq!(fs::read_to_string(d.path().join("destino.txt")).unwrap(), "viejo");
}

#[test]
fn rename_overwrite_without_conflict_behaves_like_rename() {
    let d = tempfile::tempdir().unwrap();
    let l = lib(d.path());
    fs::write(d.path().join("a.txt"), "x").unwrap();
    assert_eq!(l.rename_overwrite("a.txt", "b").unwrap().name, "b.txt");
    assert_eq!(l.rename_overwrite("b.txt", "B").unwrap().name, "B.txt");
    assert_eq!(names(&l, ""), vec!["B.txt"]);
}
