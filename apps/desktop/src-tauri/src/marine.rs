//! Herramientas marinas en la bandeja: escora por manómetro y calculadora ETC.
//!
//! El cálculo vive en `ac-marine` (puro, con pruebas). Este módulo solo expone comandos:
//! - `marine_heel` y `marine_etc` calculan con los valores que escribe el usuario (texto, con expresiones).
//! - `marine_save_etc` / `marine_save_heel` guardan los parámetros configurables en `settings.json`.
//!   Son los mismos valores que usa el cálculo en cada petición, así que un cambio surte efecto al instante.

use ac_core::settings::{EtcSettings, HeelSettings, MarineSettings};
use ac_marine::{EtcInput, EtcResult, HeelInput, HeelResult, MarineError};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::commands::SETTINGS_CHANGED;
use crate::state::AppState;

/// Error al guardar un parámetro: o no es válido (con el motivo del cálculo) o no se pudo escribir.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveFailure {
    Invalid { error: MarineError },
    Io { message: String },
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Escora a partir de las lecturas del manómetro.
#[tauri::command]
pub fn marine_heel(input: HeelInput) -> Result<HeelResult, MarineError> {
    ac_marine::compute_heel(&input)
}

/// Calcula el ETC con los parámetros indicados (los de la pantalla, que pueden no estar guardados aún).
#[tauri::command]
pub fn marine_etc(input: EtcInput, params: EtcSettings) -> Result<EtcResult, MarineError> {
    ac_marine::compute_etc(&input, &params, now_epoch())
}

/// Parámetros guardados de las dos herramientas.
#[tauri::command]
pub fn marine_settings(state: State<'_, AppState>) -> MarineSettings {
    state.store.get().marine
}

/// Guarda los parámetros del ETC como predeterminados.
#[tauri::command]
pub fn marine_save_etc(
    app: AppHandle,
    state: State<'_, AppState>,
    params: EtcSettings,
) -> Result<MarineSettings, SaveFailure> {
    ac_marine::validate_etc_params(&params).map_err(|error| SaveFailure::Invalid { error })?;
    save_marine(&app, &state, |m| m.etc = params)
}

/// Guarda los parámetros de la escora como predeterminados.
#[tauri::command]
pub fn marine_save_heel(
    app: AppHandle,
    state: State<'_, AppState>,
    params: HeelSettings,
) -> Result<MarineSettings, SaveFailure> {
    if !params.default_distance_cm.is_finite()
        || params.default_distance_cm <= 0.0
        || params.default_distance_cm > 100_000.0
    {
        return Err(SaveFailure::Invalid {
            error: MarineError::DistanceNotPositive,
        });
    }
    save_marine(&app, &state, |m| m.heel = params)
}

fn save_marine(
    app: &AppHandle,
    state: &State<'_, AppState>,
    change: impl FnOnce(&mut MarineSettings),
) -> Result<MarineSettings, SaveFailure> {
    let saved = state
        .store
        .update(|s| change(&mut s.marine))
        .map_err(|e| SaveFailure::Io {
            message: format!("{e:#}"),
        })?;
    // Las ventanas de Configuración abiertas recargan sus ajustes (no se pisan con un borrador antiguo).
    if let Err(e) = app.emit(SETTINGS_CHANGED, &saved) {
        tracing::warn!(error = %e, "no se pudo emitir settings-changed tras guardar parámetros marinos");
    }
    Ok(saved.marine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_epoch_is_after_2020() {
        assert!(now_epoch() > 1_577_836_800);
    }

    #[test]
    fn heel_command_delegates_to_calculation() {
        let r = marine_heel(HeelInput {
            port: "22".into(),
            starboard: "28".into(),
            distance: "100".into(),
            invert: false,
        })
        .unwrap();
        assert!((r.tan - 0.06).abs() < 1e-12);
    }

    #[test]
    fn etc_command_rejects_bad_params_before_calculating() {
        let input = EtcInput {
            total_cargo: "50000".into(),
            loaded_cargo: "20000".into(),
            trimming_cargo: "5000".into(),
            loading_rate: "1500".into(),
            steps_remaining: "3".into(),
        };
        let params = EtcSettings {
            step_minutes: -1.0,
            ..EtcSettings::default()
        };
        assert!(marine_etc(input, params).is_err());
    }
}
