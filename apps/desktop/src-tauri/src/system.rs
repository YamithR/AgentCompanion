//! Integración con el sistema: autoarranque (plugin autostart) e información del SO.

use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt;

/// Argumento con el que el autoarranque lanza la app (para distinguirlo de un arranque manual).
pub const AUTOSTART_ARG: &str = "--autostart";

/// Sincroniza el autoarranque con la configuración.
///
/// - `true`: (re)escribe la entrada `Run` (refresca la ruta del exe tras actualizar/mover).
/// - `false`: borra la entrada `Run` de HKCU (y la de HKLM si existe y hay permisos).
pub fn sync_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    if enabled {
        manager.enable().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        if !hkcu_run_entry_exists(&app.package_info().name) {
            // auto-launch intenta primero HKLM: si el proceso está elevado la entrada queda para
            // todos los usuarios. Lo dejamos registrado para diagnóstico.
            tracing::warn!("autoarranque escrito fuera de HKCU (¿proceso elevado?)");
        }
    } else {
        manager.disable().map_err(|e| e.to_string())?;
    }
    tracing::info!(enabled, "autoarranque sincronizado");
    Ok(())
}

#[cfg(windows)]
fn hkcu_run_entry_exists(name: &str) -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run")
        .and_then(|k| k.get_value::<String, _>(name))
        .is_ok()
}

/// Descripción legible del sistema operativo (`Windows 10 IoT Enterprise LTSC 2021 21H2 (build 19044.1234)`).
pub fn os_description() -> String {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_LOCAL_MACHINE;
        if let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") {
            let product: String = k.get_value("ProductName").unwrap_or_else(|_| "Windows".into());
            let display: String = k
                .get_value("DisplayVersion")
                .or_else(|_| k.get_value("ReleaseId"))
                .unwrap_or_default();
            let build: String = k.get_value("CurrentBuild").unwrap_or_default();
            let ubr: u32 = k.get_value("UBR").unwrap_or(0);
            return format!("{product} {display} (build {build}.{ubr}) {}", std::env::consts::ARCH).replace("  ", " ");
        }
    }
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Carpeta de recursos (junto al exe en la instalación; `target/<perfil>` en desarrollo).
pub fn resource_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().resource_dir().ok().map(strip_verbatim)
}

/// Quita el prefijo `\\?\` de rutas locales (`\\?\C:\…` → `C:\…`): el Explorador no lo acepta.
fn strip_verbatim(p: std::path::PathBuf) -> std::path::PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => std::path::PathBuf::from(rest),
        _ => p,
    }
}

#[cfg(test)]
mod tests {
    use super::strip_verbatim;
    use std::path::PathBuf;

    #[test]
    fn strips_only_local_verbatim_prefix() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\Apps\AC")),
            PathBuf::from(r"C:\Apps\AC")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\?\UNC\srv\share")
        );
        assert_eq!(strip_verbatim(PathBuf::from(r"C:\x")), PathBuf::from(r"C:\x"));
    }
}
