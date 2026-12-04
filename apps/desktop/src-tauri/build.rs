//! Script de compilación.
//!
//! `tauri.conf.json` declara el sidecar `binaries/ac-worker` y los recursos nativos de `vendor/`
//! (pdfium, onnxruntime, modelos, licencias), tal como exige el MSI. `tauri-build` falla si
//! alguno no existe, lo que impediría `cargo build`/`cargo test` antes de `cargo xtask fetch`.
//!
//! Por eso, **solo** para la compilación de cargo, se quitan del config las entradas cuyo origen
//! falta (vía `TAURI_CONFIG`, que tauri-build fusiona como JSON merge patch) y se avisa.
//! El empaquetado (`tauri build`) usa el config completo y sí falla si falta algo: antes hay que
//! ejecutar `cargo xtask fetch` y `cargo xtask build-worker`.

use std::path::Path;

fn main() {
    if let Err(e) = prune_missing_bundle_inputs() {
        println!("cargo:warning=no se pudo revisar los recursos del bundle: {e}");
    }
    tauri_build::build();
}

fn prune_missing_bundle_inputs() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")?;
    let root = Path::new(&manifest_dir);
    let conf: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("tauri.conf.json"))?)?;
    let target = std::env::var("TARGET")?;
    let bundle = &conf["bundle"];

    let mut missing: Vec<String> = Vec::new();
    let mut patch_bundle = serde_json::Map::new();

    // Sidecars: `binaries/ac-worker` → `binaries/ac-worker-<triple>.exe`.
    if let Some(bins) = bundle["externalBin"].as_array() {
        let ext = if target.contains("windows") { ".exe" } else { "" };
        let present: Vec<serde_json::Value> = bins
            .iter()
            .filter_map(|b| b.as_str())
            .filter(|b| {
                let p = root.join(format!("{b}-{target}{ext}"));
                println!("cargo:rerun-if-changed={}", p.display());
                let ok = p.exists();
                if !ok {
                    missing.push(p.display().to_string());
                }
                ok
            })
            .map(|b| serde_json::Value::String(b.to_string()))
            .collect();
        if present.len() != bins.len() {
            patch_bundle.insert("externalBin".into(), serde_json::Value::Array(present));
        }
    }

    // Recursos en forma de mapa: origen relativo a src-tauri.
    if let Some(map) = bundle["resources"].as_object() {
        let mut kept = serde_json::Map::new();
        for (src, dst) in map {
            let p = root.join(src);
            println!("cargo:rerun-if-changed={}", p.display());
            if p.exists() {
                kept.insert(src.clone(), dst.clone());
            } else {
                missing.push(p.display().to_string());
            }
        }
        if kept.len() != map.len() {
            // Merge patch: `null` elimina la clave y luego se reponen solo las presentes.
            let mut res = serde_json::Map::new();
            for src in map.keys() {
                res.insert(src.clone(), kept.get(src).cloned().unwrap_or(serde_json::Value::Null));
            }
            patch_bundle.insert("resources".into(), serde_json::Value::Object(res));
        }
    }

    if missing.is_empty() {
        return Ok(());
    }
    for m in &missing {
        println!("cargo:warning=recurso de bundle ausente (se omite en esta compilación): {m}");
    }
    println!("cargo:warning=ejecuta `cargo xtask fetch` y `cargo xtask build-worker` antes de empaquetar el MSI");

    let mut merged: serde_json::Value = match std::env::var("TAURI_CONFIG") {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s)?,
        _ => serde_json::json!({}),
    };
    let obj = merged.as_object_mut().ok_or("TAURI_CONFIG no es un objeto")?;
    let b = obj.entry("bundle").or_insert_with(|| serde_json::json!({}));
    if let Some(bm) = b.as_object_mut() {
        for (k, v) in patch_bundle {
            bm.insert(k, v);
        }
    }
    let merged = serde_json::to_string(&merged)?;
    // SAFETY: el script de compilación es monohilo en este punto.
    unsafe { std::env::set_var("TAURI_CONFIG", &merged) };
    // También para `generate_context!` (proc-macro dentro de rustc).
    println!("cargo:rustc-env=TAURI_CONFIG={merged}");
    Ok(())
}
