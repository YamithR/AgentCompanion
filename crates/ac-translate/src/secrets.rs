//! Claves de los motores online en el Administrador de credenciales de Windows.
//!
//! Servicio `AgentCompanion`, usuario `deepl` / `azure` (credencial genérica `deepl.AgentCompanion`,
//! persistencia *Local*: no viaja con el perfil itinerante). Las claves nunca se registran ni se guardan
//! en `settings.json`.

use serde::{Deserialize, Serialize};

use crate::error::EngineId;

pub const SERVICE: &str = "AgentCompanion";
/// Longitud máxima aceptada de una clave.
const MAX_KEY_LEN: usize = 512;

/// Error del almacén de credenciales (sin incluir nunca la clave).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum SecretError {
    /// El motor offline no tiene clave.
    #[error("este motor no usa clave")]
    NoKeyForEngine,
    /// Clave vacía, demasiado larga o con caracteres de control.
    #[error("clave inválida")]
    InvalidKey,
    /// Fallo del almacén de credenciales.
    #[error("almacén de credenciales: {0}")]
    Store(String),
}

fn user_for(engine: EngineId) -> Result<&'static str, SecretError> {
    match engine {
        EngineId::Deepl => Ok("deepl"),
        EngineId::Azure => Ok("azure"),
        // gtx no usa clave: nunca se guarda ni se lee una para él.
        EngineId::Offline | EngineId::Gtx => Err(SecretError::NoKeyForEngine),
    }
}

fn validate(key: &str) -> Result<&str, SecretError> {
    let k = key.trim();
    if k.is_empty() || k.len() > MAX_KEY_LEN || k.chars().any(char::is_control) {
        return Err(SecretError::InvalidKey);
    }
    Ok(k)
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;

    use keyring_core::api::CredentialStoreApi;

    use super::SecretError;

    fn store_err(e: keyring_core::Error) -> SecretError {
        // El mensaje de keyring-core no contiene el secreto.
        SecretError::Store(e.to_string())
    }

    pub fn entry(service: &str, user: &str) -> Result<keyring_core::Entry, SecretError> {
        let store = windows_native_keyring_store::Store::new().map_err(store_err)?;
        let mods = HashMap::from([("persistence", "Local")]);
        store.build(service, user, Some(&mods)).map_err(store_err)
    }

    pub fn set(service: &str, user: &str, key: &str) -> Result<(), SecretError> {
        entry(service, user)?.set_password(key).map_err(store_err)
    }

    pub fn get(service: &str, user: &str) -> Result<Option<String>, SecretError> {
        match entry(service, user)?.get_password() {
            Ok(k) => Ok(Some(k)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(store_err(e)),
        }
    }

    pub fn delete(service: &str, user: &str) -> Result<(), SecretError> {
        match entry(service, user)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(store_err(e)),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::SecretError;

    fn unsupported() -> SecretError {
        SecretError::Store("solo disponible en Windows".into())
    }
    pub fn set(_: &str, _: &str, _: &str) -> Result<(), SecretError> {
        Err(unsupported())
    }
    pub fn get(_: &str, _: &str) -> Result<Option<String>, SecretError> {
        Err(unsupported())
    }
    pub fn delete(_: &str, _: &str) -> Result<(), SecretError> {
        Err(unsupported())
    }
}

/// Guarda (o reemplaza) la clave del motor.
pub fn set_key(engine: EngineId, key: &str) -> Result<(), SecretError> {
    set_key_in(SERVICE, engine, key)
}

/// Clave del motor, o `None` si no hay (o si el almacén falla; el fallo se registra sin la clave).
pub fn get_key(engine: EngineId) -> Option<String> {
    match try_get_key(engine) {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!(%engine, "no se pudo leer la clave: {e}");
            None
        }
    }
}

/// Como [`get_key`] pero distinguiendo «no hay clave» de «el almacén falló».
pub fn try_get_key(engine: EngineId) -> Result<Option<String>, SecretError> {
    get_key_in(SERVICE, engine)
}

/// Borra la clave del motor (no es error si no existía).
pub fn delete_key(engine: EngineId) -> Result<(), SecretError> {
    delete_key_in(SERVICE, engine)
}

/// `true` si hay clave guardada para el motor.
pub fn has_key(engine: EngineId) -> bool {
    get_key(engine).is_some()
}

pub(crate) fn set_key_in(service: &str, engine: EngineId, key: &str) -> Result<(), SecretError> {
    let user = user_for(engine)?;
    imp::set(service, user, validate(key)?)
}

pub(crate) fn get_key_in(service: &str, engine: EngineId) -> Result<Option<String>, SecretError> {
    imp::get(service, user_for(engine)?)
}

pub(crate) fn delete_key_in(service: &str, engine: EngineId) -> Result<(), SecretError> {
    imp::delete(service, user_for(engine)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation() {
        assert_eq!(validate("  abc  ").unwrap(), "abc");
        assert_eq!(validate(""), Err(SecretError::InvalidKey));
        assert_eq!(validate("a\nb"), Err(SecretError::InvalidKey));
        assert_eq!(validate(&"x".repeat(600)), Err(SecretError::InvalidKey));
        assert_eq!(set_key(EngineId::Offline, "x"), Err(SecretError::NoKeyForEngine));
        assert_eq!(get_key_in(SERVICE, EngineId::Offline), Err(SecretError::NoKeyForEngine));
    }

    /// Escribe una clave **ficticia** en un servicio de prueba propio (`AgentCompanion-test-<pid>`) del
    /// Administrador de credenciales y la borra. Ignorada por defecto: toca el almacén del usuario.
    /// Ejecutar con `cargo test -p ac-translate -- --ignored credential_manager_roundtrip`.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn credential_manager_roundtrip() {
        let svc = format!("AgentCompanion-test-{}", std::process::id());
        assert_eq!(get_key_in(&svc, EngineId::Deepl).unwrap(), None);
        set_key_in(&svc, EngineId::Deepl, "dummy-key-not-real:fx").unwrap();
        assert_eq!(
            get_key_in(&svc, EngineId::Deepl).unwrap().as_deref(),
            Some("dummy-key-not-real:fx")
        );
        set_key_in(&svc, EngineId::Deepl, "dummy-2").unwrap();
        assert_eq!(get_key_in(&svc, EngineId::Deepl).unwrap().as_deref(), Some("dummy-2"));
        assert_eq!(get_key_in(&svc, EngineId::Azure).unwrap(), None);
        delete_key_in(&svc, EngineId::Deepl).unwrap();
        delete_key_in(&svc, EngineId::Deepl).unwrap(); // idempotente
        assert_eq!(get_key_in(&svc, EngineId::Deepl).unwrap(), None);
    }
}
