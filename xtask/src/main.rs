//! Tareas de desarrollo de AgentCompanion.
//!
//! ```text
//! cargo xtask fetch                 descarga runtimes nativos y modelos a vendor/ (SHA-256 fijados)
//! cargo xtask build-worker [--release]
//!                                   compila ac-worker (con CTranslate2) y lo copia a
//!                                   apps/desktop/src-tauri/binaries/ac-worker-x86_64-pc-windows-msvc.exe
//! cargo xtask selftest [--release]  build-worker + `ac-worker selftest --resources vendor`
//! cargo xtask notices               cargo-about -> vendor/licenses/THIRD-PARTY-NOTICES.txt + MODELS-NOTICE.txt
//! ```
//!
//! Layout de `vendor/` (fuera de git):
//! ```text
//! vendor/bin/{pdfium.dll, onnxruntime.dll, msvcp140*.dll, vcruntime140*.dll}   (VC++ copiadas de VS/VC/Redist)
//! vendor/models/ocr/{pp-ocrv6_small_det.onnx, pp-ocrv6_small_rec.onnx, ppocrv6_dict.txt,
//!                    pp-lcnet_x1_0_doc_ori.onnx, pp-lcnet_x0_25_textline_ori.onnx}
//! vendor/models/mt/{es-en,en-es}/{model.bin, config.json, shared_vocabulary.json, source.spm, target.spm}
//! vendor/licenses/...
//! vendor/.cache/   archivos descargados (zip/tgz/nupkg) para re-extraer sin red
//! ```
//!
//! El worker acepta `--resources vendor` (detecta `bin/`) igual que el layout instalado
//! (`<exe_dir>` con las DLL y `<exe_dir>\models`).

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

mod artifacts;

use artifacts::{ARTIFACTS, Artifact, Kind, NOTICES};

/// Nombre del sidecar que espera Tauri (`externalBin: "binaries/ac-worker"`).
const SIDECAR_NAME: &str = "ac-worker-x86_64-pc-windows-msvc.exe";

/// Ediciones/versiones de Visual Studio donde buscar CMake y VC\Redist si `vswhere` no responde.
/// Incluye Enterprise (runners `windows-latest` de GitHub) además de BuildTools/Community.
const VS_VERSIONS: &[&str] = &["18", "2022"];
const VS_EDITIONS: &[&str] = &["BuildTools", "Community", "Professional", "Enterprise"];

/// Raíces de instalación de Visual Studio: primero las que informa `vswhere` (todas, incluidas
/// BuildTools), luego las rutas conocidas. Sin duplicados y solo las que existen.
fn vs_install_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let vswhere = Path::new(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    if vswhere.is_file()
        && let Ok(out) = Command::new(vswhere)
            .args(["-all", "-products", "*", "-property", "installationPath", "-utf8"])
            .output()
        && out.status.success()
    {
        roots.extend(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(PathBuf::from),
        );
    }
    for pf in [r"C:\Program Files (x86)", r"C:\Program Files"] {
        for v in VS_VERSIONS {
            for e in VS_EDITIONS {
                roots.push(Path::new(pf).join("Microsoft Visual Studio").join(v).join(e));
            }
        }
    }
    let mut seen = Vec::new();
    roots.retain(|r| {
        let key = r.to_string_lossy().to_lowercase();
        r.is_dir() && !seen.contains(&key) && {
            seen.push(key);
            true
        }
    });
    roots
}

fn main() {
    if let Err(e) = run() {
        eprintln!("xtask: error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let release = args.iter().any(|a| a == "--release");
    let root = workspace_root();
    match cmd {
        "fetch" => fetch(&root),
        "build-worker" => build_worker(&root, release).map(|_| ()),
        "selftest" => selftest(&root, release),
        "notices" => notices(&root),
        _ => {
            eprintln!(
                "uso: cargo xtask <fetch | build-worker [--release] | selftest [--release] | notices>\n\
                 \n  fetch         descarga pdfium, onnxruntime, modelos OCR y MT a vendor/ (verifica SHA-256)\
                 \n  build-worker  compila ac-worker (features mt-ct2) y lo copia a apps/desktop/src-tauri/binaries/\
                 \n  selftest      build-worker + ac-worker selftest --resources vendor\
                 \n  notices       cargo about -> vendor/licenses/THIRD-PARTY-NOTICES.txt (+ MODELS-NOTICE.txt)"
            );
            if cmd == "help" || cmd == "--help" {
                Ok(())
            } else {
                bail!("comando desconocido: {cmd}")
            }
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask vive dentro del workspace")
        .to_path_buf()
}

// ---------------------------------------------------------------------------------------------
// fetch
// ---------------------------------------------------------------------------------------------

fn fetch(root: &Path) -> Result<()> {
    let vendor = root.join("vendor");
    let cache = vendor.join(".cache");
    fs::create_dir_all(&cache)?;
    let started = Instant::now();
    let mut unpinned = Vec::new();
    for a in ARTIFACTS {
        if let Some(hash) = fetch_one(a, &vendor, &cache)? {
            unpinned.push((a.name, hash));
        }
    }
    for (rel, text) in NOTICES {
        let p = vendor.join("licenses").join(rel);
        fs::create_dir_all(p.parent().unwrap())?;
        fs::write(&p, text)?;
    }
    copy_vc_runtime(&vendor.join("bin"))?;
    // Aviso estático de modelos/binarios nativos (repo) -> vendor/licenses/ -> MSI licenses\.
    copy_to(
        &root.join("licenses").join("MODELS-NOTICE.txt"),
        &vendor.join("licenses").join("MODELS-NOTICE.txt"),
    )?;
    println!(
        "fetch: listo en {:.1}s -> {}",
        started.elapsed().as_secs_f64(),
        vendor.display()
    );
    if !unpinned.is_empty() {
        println!("\nATENCIÓN: artefactos sin SHA-256 fijado (copiar a xtask/src/artifacts.rs):");
        for (n, h) in &unpinned {
            println!("  {n}: \"{h}\"");
        }
    }
    Ok(())
}

/// Devuelve `Some(hash)` si el artefacto no tiene hash fijado (para imprimirlo).
fn fetch_one(a: &Artifact, vendor: &Path, cache: &Path) -> Result<Option<String>> {
    let cached = cache.join(a.cache_name);
    // ¿Ya están todas las salidas y el archivo en caché es válido? -> nada que hacer.
    let outputs_present = a.outputs.iter().all(|(src, dst)| {
        if src.ends_with('/') {
            vendor.join(dst).is_dir()
        } else {
            vendor.join(dst).is_file()
        }
    });
    let mut unpinned = None;
    let valid_cache = cached.is_file() && (a.sha256.is_empty() || sha256_file(&cached)? == a.sha256);
    if outputs_present && valid_cache {
        println!("fetch: {:<28} ok (en caché)", a.name);
        if a.sha256.is_empty() {
            unpinned = Some(sha256_file(&cached)?);
        }
        return Ok(unpinned);
    }
    if !valid_cache {
        println!("fetch: {:<28} descargando {}", a.name, a.url);
        download(a.url, &cached)?;
        let got = sha256_file(&cached)?;
        if a.sha256.is_empty() {
            unpinned = Some(got);
        } else if got != a.sha256 {
            let _ = fs::remove_file(&cached);
            bail!(
                "{}: SHA-256 no coincide\n  esperado {}\n  obtenido {}",
                a.name,
                a.sha256,
                got
            );
        }
    }
    extract(a, &cached, vendor).with_context(|| format!("extrayendo {}", a.name))?;
    println!("fetch: {:<28} ok", a.name);
    Ok(unpinned)
}

fn download(url: &str, dst: &Path) -> Result<()> {
    let tmp = dst.with_extension("part");
    let mut resp = ureq::get(url).call().with_context(|| format!("GET {url}"))?;
    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok());
    let mut reader = resp.body_mut().with_config().limit(2 * 1024 * 1024 * 1024).reader();
    let mut out = fs::File::create(&tmp)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut done: u64 = 0;
    let mut last_report = Instant::now();
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        done += n as u64;
        if last_report.elapsed().as_secs() >= 5 {
            last_report = Instant::now();
            match total {
                Some(t) => eprintln!("    {:.1}/{:.1} MiB", mib(done), mib(t)),
                None => eprintln!("    {:.1} MiB", mib(done)),
            }
        }
    }
    out.flush()?;
    drop(out);
    if let Some(t) = total
        && t != done
    {
        bail!("descarga incompleta: {done} de {t} bytes");
    }
    fs::rename(&tmp, dst)?;
    Ok(())
}

fn mib(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut f = fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn extract(a: &Artifact, archive: &Path, vendor: &Path) -> Result<()> {
    match a.kind {
        Kind::File => {
            let (_, dst) = a.outputs[0];
            copy_to(archive, &vendor.join(dst))
        }
        Kind::Zip => {
            let mut zip = zip::ZipArchive::new(fs::File::open(archive)?)?;
            for (src, dst) in a.outputs {
                let mut entry = zip.by_name(src).with_context(|| format!("{src} no está en el zip"))?;
                write_from(&mut entry, &vendor.join(dst))?;
            }
            Ok(())
        }
        Kind::Tgz => {
            let gz = flate2::read::GzDecoder::new(fs::File::open(archive)?);
            let mut tar = tar::Archive::new(gz);
            let mut pending: Vec<_> = a.outputs.to_vec();
            for entry in tar.entries()? {
                let mut entry = entry?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let path = entry.path()?.to_string_lossy().replace('\\', "/");
                let path = path.trim_start_matches("./").to_string();
                if let Some(i) = pending.iter().position(|(src, _)| *src == path) {
                    let (_, dst) = pending.remove(i);
                    write_from(&mut entry, &vendor.join(dst))?;
                } else if let Some((src, dst)) = a
                    .outputs
                    .iter()
                    .find(|(src, _)| src.ends_with('/') && path.starts_with(*src))
                {
                    let rest = &path[src.len()..];
                    write_from(&mut entry, &vendor.join(dst).join(rest))?;
                    pending.retain(|(s, _)| s != src);
                }
            }
            if !pending.is_empty() {
                bail!(
                    "faltan en el tgz: {:?}",
                    pending.iter().map(|p| p.0).collect::<Vec<_>>()
                );
            }
            Ok(())
        }
    }
}

fn write_from(r: &mut impl Read, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst.parent().unwrap())?;
    let tmp = dst.with_extension("part");
    let mut out = fs::File::create(&tmp)?;
    std::io::copy(r, &mut out)?;
    out.flush()?;
    drop(out);
    fs::rename(&tmp, dst)?;
    Ok(())
}

fn copy_to(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst.parent().unwrap())?;
    fs::copy(src, dst)?;
    Ok(())
}

/// DLL del runtime de VC++ que necesita `onnxruntime.dll` (MSVCP140, MSVCP140_1, VCRUNTIME140, VCRUNTIME140_1).
/// No se descargan: se copian de la carpeta Redist de Visual Studio (código redistribuible de Microsoft) para
/// que el MSI las instale junto al exe (layout app-local, sin depender del VC++ Redistributable del sistema).
const VC_RUNTIME_DLLS: &[&str] = &[
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];

fn copy_vc_runtime(bin: &Path) -> Result<()> {
    if VC_RUNTIME_DLLS.iter().all(|d| bin.join(d).is_file()) {
        println!("fetch: {:<28} ok (ya copiado)", "vc++ runtime");
        return Ok(());
    }
    let roots: Vec<PathBuf> = vs_install_roots()
        .into_iter()
        .map(|r| r.join(r"VC\Redist\MSVC"))
        .collect();
    // Versión más alta disponible: <root>\<ver>\x64\Microsoft.VC*.CRT
    let mut crt_dirs: Vec<PathBuf> = Vec::new();
    for root in &roots {
        for ver in fs::read_dir(root).into_iter().flatten().flatten() {
            for crt in fs::read_dir(ver.path().join("x64")).into_iter().flatten().flatten() {
                let name = crt.file_name().to_string_lossy().to_string();
                if name.starts_with("Microsoft.VC") && name.ends_with(".CRT") {
                    crt_dirs.push(crt.path());
                }
            }
        }
    }
    crt_dirs.sort();
    let Some(crt) = crt_dirs
        .into_iter()
        .rev()
        .find(|d| VC_RUNTIME_DLLS.iter().all(|f| d.join(f).is_file()))
    else {
        println!(
            "fetch: AVISO: no se encontró VC\\Redist de Visual Studio; el MSI deberá incluir el VC++ Redistributable"
        );
        return Ok(());
    };
    for d in VC_RUNTIME_DLLS {
        copy_to(&crt.join(d), &bin.join(d))?;
    }
    println!("fetch: {:<28} ok ({})", "vc++ runtime", crt.display());
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// build-worker / selftest
// ---------------------------------------------------------------------------------------------

/// Directorio de compilación aislado del worker: usa `+crt-static` (CTranslate2 se compila con /MT
/// por `ct2rs-sys`), así que no comparte caché con el resto del workspace.
fn worker_target_dir(root: &Path) -> PathBuf {
    root.join("target").join("worker")
}

fn build_worker(root: &Path, release: bool) -> Result<PathBuf> {
    let started = Instant::now();
    let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.current_dir(root)
        .args(["build", "-p", "ac-worker", "--features", "mt-ct2"])
        .env("CARGO_TARGET_DIR", worker_target_dir(root))
        .env("RUSTFLAGS", "-C target-feature=+crt-static");
    if release {
        cmd.arg("--release");
    }
    configure_cmake(&mut cmd);
    println!("build-worker: {:?}", cmd);
    let status = cmd.status().context("no se pudo lanzar cargo")?;
    if !status.success() {
        bail!("cargo build -p ac-worker falló ({status})");
    }
    let profile = if release { "release" } else { "debug" };
    let exe = worker_target_dir(root).join(profile).join("ac-worker.exe");
    let dst = root.join("apps/desktop/src-tauri/binaries").join(SIDECAR_NAME);
    copy_to(&exe, &dst)?;
    let size = fs::metadata(&dst)?.len();
    println!(
        "build-worker: {} ({:.1} MiB) en {:.0}s",
        dst.display(),
        mib(size),
        started.elapsed().as_secs_f64()
    );
    Ok(dst)
}

/// CTranslate2 y sentencepiece se compilan con CMake: si no está en PATH se usa el de VS.
fn configure_cmake(cmd: &mut Command) {
    if std::env::var_os("CMAKE").is_some() || which("cmake.exe") {
        return;
    }
    let found = vs_install_roots()
        .into_iter()
        .map(|r| r.join(r"Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe"))
        .find(|p| p.is_file());
    if let Some(found) = found {
        println!("build-worker: CMAKE={}", found.display());
        cmd.env("CMAKE", &found);
        // También en PATH: algunos build scripts invocan `cmake` directamente.
        let mut paths: Vec<PathBuf> = vec![found.parent().unwrap().to_path_buf()];
        if let Some(p) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&p));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
    }
}

fn which(exe: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
        .unwrap_or(false)
}

/// Genera `vendor/licenses/THIRD-PARTY-NOTICES.txt` con cargo-about (instalar con
/// `cargo install cargo-about --locked --features cli`) y copia `licenses/MODELS-NOTICE.txt`.
/// El MSI instala `vendor/licenses/**` en `licenses\`.
fn notices(root: &Path) -> Result<()> {
    let lic = root.join("vendor").join("licenses");
    fs::create_dir_all(&lic)?;
    let out = lic.join("THIRD-PARTY-NOTICES.txt");
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .current_dir(root)
        .args(["about", "generate", "about.hbs", "--locked", "--fail", "-o"])
        .arg(&out)
        .status()
        .context("no se pudo lanzar `cargo about` (cargo install cargo-about --locked --features cli)")?;
    if !status.success() {
        bail!("cargo about falló ({status})");
    }
    copy_to(
        &root.join("licenses").join("MODELS-NOTICE.txt"),
        &lic.join("MODELS-NOTICE.txt"),
    )?;
    println!(
        "notices: {} ({:.1} KiB)",
        out.display(),
        fs::metadata(&out)?.len() as f64 / 1024.0
    );
    Ok(())
}

fn selftest(root: &Path, release: bool) -> Result<()> {
    let exe = build_worker(root, release)?;
    let vendor = root.join("vendor");
    if !vendor.join("bin").join("onnxruntime.dll").is_file() {
        bail!("vendor/ incompleto: ejecutar antes `cargo xtask fetch`");
    }
    println!("selftest: {} selftest --resources {}", exe.display(), vendor.display());
    let started = Instant::now();
    let status = Command::new(&exe)
        .args(["selftest", "--resources"])
        .arg(&vendor)
        .env("AC_LOG", std::env::var("AC_LOG").unwrap_or_else(|_| "info".into()))
        .status()?;
    println!(
        "selftest: terminado en {:.1}s ({status})",
        started.elapsed().as_secs_f64()
    );
    if !status.success() {
        bail!("selftest falló");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_outputs_are_unique_and_relative() {
        let mut seen = std::collections::HashSet::new();
        for a in ARTIFACTS {
            assert!(!a.outputs.is_empty(), "{} sin salidas", a.name);
            // Hash vacío solo se tolera durante el primer `fetch` de una versión nueva.
            for (_, dst) in a.outputs {
                assert!(!dst.starts_with('/') && !dst.contains(".."), "{dst}");
                assert!(seen.insert(*dst), "salida duplicada {dst}");
            }
            assert!(a.sha256.is_empty() || a.sha256.len() == 64, "{}", a.name);
            assert!(a.url.starts_with("https://"), "{}", a.name);
        }
    }

    #[test]
    fn contract_files_are_fetched() {
        let outs: Vec<&str> = ARTIFACTS.iter().flat_map(|a| a.outputs.iter().map(|o| o.1)).collect();
        for needed in [
            "bin/pdfium.dll",
            "bin/onnxruntime.dll",
            "models/ocr/pp-ocrv6_small_det.onnx",
            "models/ocr/pp-ocrv6_small_rec.onnx",
            "models/ocr/ppocrv6_dict.txt",
            "models/mt/es-en/model.bin",
            "models/mt/en-es/model.bin",
        ] {
            assert!(outs.contains(&needed), "falta {needed}");
        }
    }

    #[test]
    fn sha256_known_vector() {
        let dir = std::env::temp_dir().join(format!("xtask-sha-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("abc.txt");
        fs::write(&f, b"abc").unwrap();
        assert_eq!(
            sha256_file(&f).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
