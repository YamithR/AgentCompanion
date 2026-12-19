//! Cálculos marinos de AgentCompanion, sin interfaz ni E/S.
//!
//! - [`compute_heel`]: escora (inclinación transversal) a partir de las lecturas de un manómetro de tubo en U.
//!   Fórmula: `tan θ = (estribor − babor) ÷ L`, con L la distancia entre los tubos.
//! - [`compute_etc`]: tiempo estimado de finalización de carga (ETC), intermedio, desatraque e inspección
//!   subacuática. Todas las constantes del cálculo vienen de [`EtcSettings`] (por defecto, las de la
//!   calculadora original: 10 min por paso, 1 h de tiempo muerto base, 4 h y 6 h).
//!
//! Los campos de entrada aceptan expresiones (`40000+10000`, `22,5`). Los errores son [`MarineError`], que
//! la UI traduce por código. Las marcas de tiempo son segundos Unix; el formato de fecha lo decide la UI.

pub mod expr;

use ac_core::settings::EtcSettings;
use serde::{Deserialize, Serialize};

pub use expr::evaluate;

/// Límite de dibujo de la escora. Por encima se calcula con exactitud, pero el dibujo se detiene aquí.
pub const DRAW_LIMIT_DEG: f64 = 45.0;

/// Pasos restantes máximos aceptados por la calculadora ETC (una remesa real tiene unos pocos cientos).
pub const MAX_STEPS: f64 = 100_000.0;

/// Horas máximas representables en un resultado ETC (unos 114 años). Por encima se rechaza el cálculo.
pub const MAX_RESULT_HOURS: f64 = 1_000_000.0;

/// Campo de entrada, para indicar en qué valor está el error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    Port,
    Starboard,
    Distance,
    TotalCargo,
    LoadedCargo,
    TrimmingCargo,
    LoadingRate,
    StepsRemaining,
}

/// Error de cálculo. Se serializa con `code` (y `field` cuando aplica) para que la UI lo traduzca.
#[derive(Debug, Clone, PartialEq, thiserror::Error, Serialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum MarineError {
    #[error("valor no numérico en {field:?}")]
    InvalidNumber { field: Field },
    #[error("valor negativo en {field:?}")]
    Negative { field: Field },
    #[error("la distancia entre tubos debe ser mayor que 0")]
    DistanceNotPositive,
    #[error("la tasa de carga debe ser mayor que 0")]
    LoadingRateNotPositive,
    #[error("la carga cargada no puede superar la carga total")]
    LoadedExceedsTotal,
    #[error("la carga de corte no puede ser negativa")]
    TrimmingNegative,
    #[error("la carga de corte no puede superar la carga total")]
    TrimmingExceedsTotal,
    #[error("los pasos restantes deben ser un entero mayor o igual que 1")]
    StepsInvalid,
    #[error("el intermedio ya se ha superado")]
    IntermediatePassed {
        cargo_before_intermediate: f64,
        loaded_cargo: f64,
    },
    #[error("parámetro no válido: {name}")]
    InvalidParam { name: &'static str },
    #[error("el resultado queda fuera del rango representable")]
    ResultOutOfRange,
}

// ---------------------------------------------------------------------------
// Escora por manómetro
// ---------------------------------------------------------------------------

/// Entradas de la escora. Los valores llegan como texto (pueden ser expresiones).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeelInput {
    /// Lectura de babor en cm.
    pub port: String,
    /// Lectura de estribor en cm.
    pub starboard: String,
    /// Distancia horizontal entre los ejes de los dos tubos, en cm.
    pub distance: String,
    /// Convención invertida: la lectura mayor no está en el lado que se hunde.
    pub invert: bool,
}

/// Lado al que escora el buque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Upright,
    Starboard,
    Port,
}

/// Resultado de la escora.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeelResult {
    pub side: Side,
    /// Ángulo con signo: positivo hacia estribor, negativo hacia babor.
    pub angle_deg: f64,
    /// Ángulo absoluto en grados decimales.
    pub abs_deg: f64,
    /// Grados enteros y minutos con una decimal (`3° 26,0′`).
    pub dms_deg: u32,
    pub dms_minutes: f64,
    /// Tangente con signo y radianes con signo.
    pub tan: f64,
    pub radians: f64,
    /// Desnivel Δh entre las lecturas, en cm (absoluto).
    pub level_difference_cm: f64,
    /// Desnivel por metro (absoluto), en cm/m.
    pub slope_cm_per_m: f64,
    /// Ángulo que se dibuja (limitado a ±[`DRAW_LIMIT_DEG`]).
    pub draw_angle_deg: f64,
    /// El ángulo supera el límite de dibujo.
    pub clipped: bool,
    pub port_cm: f64,
    pub starboard_cm: f64,
    pub distance_cm: f64,
    /// Términos de la fórmula mostrada: `tan θ = (minuend − subtrahend) ÷ distance`.
    pub minuend_cm: f64,
    pub subtrahend_cm: f64,
}

fn reading(raw: &str, field: Field) -> Result<f64, MarineError> {
    let value = evaluate(raw).ok_or(MarineError::InvalidNumber { field })?;
    if value < 0.0 {
        return Err(MarineError::Negative { field });
    }
    Ok(value)
}

/// Calcula la escora a partir de las lecturas del manómetro.
pub fn compute_heel(input: &HeelInput) -> Result<HeelResult, MarineError> {
    let port = reading(&input.port, Field::Port)?;
    let starboard = reading(&input.starboard, Field::Starboard)?;
    let distance = evaluate(&input.distance).ok_or(MarineError::InvalidNumber { field: Field::Distance })?;
    if distance <= 0.0 {
        return Err(MarineError::DistanceNotPositive);
    }

    // Convención por defecto: la lectura mayor está en el lado que se hunde → diff = estribor − babor.
    let (minuend, subtrahend) = if input.invert {
        (port, starboard)
    } else {
        (starboard, port)
    };
    let diff = minuend - subtrahend;
    let tan = diff / distance;
    let radians = tan.atan();
    let angle_deg = radians.to_degrees();
    let abs_deg = angle_deg.abs();

    let side = if diff.abs() < 1e-9 {
        Side::Upright
    } else if angle_deg > 0.0 {
        Side::Starboard
    } else {
        Side::Port
    };
    // Décimas de minuto para redondear como la calculadora original (un decimal en los minutos).
    let tenths = (abs_deg * 600.0).round() as u64;

    Ok(HeelResult {
        side,
        angle_deg,
        abs_deg,
        dms_deg: (tenths / 600) as u32,
        dms_minutes: (tenths % 600) as f64 / 10.0,
        tan,
        radians,
        level_difference_cm: diff.abs(),
        slope_cm_per_m: tan.abs() * 100.0,
        draw_angle_deg: angle_deg.clamp(-DRAW_LIMIT_DEG, DRAW_LIMIT_DEG),
        clipped: abs_deg > DRAW_LIMIT_DEG,
        port_cm: port,
        starboard_cm: starboard,
        distance_cm: distance,
        minuend_cm: minuend,
        subtrahend_cm: subtrahend,
    })
}

// ---------------------------------------------------------------------------
// Calculadora ETC
// ---------------------------------------------------------------------------

/// Entradas de la calculadora ETC. Los valores llegan como texto (pueden ser expresiones).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EtcInput {
    /// Carga total a embarcar, en toneladas métricas (MT).
    pub total_cargo: String,
    /// Carga ya cargada, en MT.
    pub loaded_cargo: String,
    /// Carga de corte (trimming), en MT. Se descuenta de la total para el intermedio.
    pub trimming_cargo: String,
    /// Tasa de carga, en MT/h.
    pub loading_rate: String,
    /// Pasos restantes de la remesa (entero ≥ 1).
    pub steps_remaining: String,
}

/// Resultado de la calculadora ETC. Los tiempos son horas; las marcas, segundos Unix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EtcResult {
    pub total_cargo: f64,
    pub loaded_cargo: f64,
    pub trimming_cargo: f64,
    pub cargo_before_intermediate: f64,
    pub loading_rate: f64,
    pub steps_remaining: u32,
    pub loading_time_h: f64,
    pub dead_time_h: f64,
    pub total_completion_time_h: f64,
    pub loading_time_before_intermediate_h: f64,
    pub intermediate_waiting_time_h: f64,
    pub time_to_intermediate_h: f64,
    pub now_epoch: i64,
    pub intermediate_epoch: i64,
    pub unberthing_epoch: i64,
    pub underwater_inspection_epoch: i64,
    pub etc_epoch: i64,
}

/// Comprueba que los parámetros configurables son razonables. Un valor fuera de rango impide calcular.
pub fn validate_etc_params(p: &EtcSettings) -> Result<(), MarineError> {
    let checks: [(&'static str, f64, f64, f64); 4] = [
        ("stepMinutes", p.step_minutes, f64::MIN_POSITIVE, 120.0),
        ("deadTimeBaseHours", p.dead_time_base_hours, 0.0, 24.0),
        ("unberthingHours", p.unberthing_hours, 0.0, 240.0),
        ("underwaterInspectionHours", p.underwater_inspection_hours, 0.0, 240.0),
    ];
    for (name, value, min, max) in checks {
        if !value.is_finite() || value < min || value > max {
            return Err(MarineError::InvalidParam { name });
        }
    }
    if p.intermediate_step_deduction > 1000 {
        return Err(MarineError::InvalidParam {
            name: "intermediateStepDeduction",
        });
    }
    Ok(())
}

fn number(raw: &str, field: Field) -> Result<f64, MarineError> {
    evaluate(raw).ok_or(MarineError::InvalidNumber { field })
}

/// Calcula el ETC. `now_epoch` es el instante actual en segundos Unix (se pasa para que la función sea pura).
pub fn compute_etc(input: &EtcInput, params: &EtcSettings, now_epoch: i64) -> Result<EtcResult, MarineError> {
    validate_etc_params(params)?;

    let total = number(&input.total_cargo, Field::TotalCargo)?;
    let loaded = number(&input.loaded_cargo, Field::LoadedCargo)?;
    let trimming = number(&input.trimming_cargo, Field::TrimmingCargo)?;
    let rate = number(&input.loading_rate, Field::LoadingRate)?;
    let steps_raw = number(&input.steps_remaining, Field::StepsRemaining)?;

    if total < 0.0 {
        return Err(MarineError::Negative {
            field: Field::TotalCargo,
        });
    }
    if loaded < 0.0 {
        return Err(MarineError::Negative {
            field: Field::LoadedCargo,
        });
    }
    if rate <= 0.0 {
        return Err(MarineError::LoadingRateNotPositive);
    }
    if loaded > total {
        return Err(MarineError::LoadedExceedsTotal);
    }
    if trimming < 0.0 {
        return Err(MarineError::TrimmingNegative);
    }
    if trimming > total {
        return Err(MarineError::TrimmingExceedsTotal);
    }
    let steps = steps_raw.round();
    if steps < 1.0 || steps > MAX_STEPS || (steps_raw - steps).abs() > 0.0001 {
        return Err(MarineError::StepsInvalid);
    }
    let steps_u = steps as u32;

    let cargo_before = total - trimming;
    if cargo_before < loaded {
        return Err(MarineError::IntermediatePassed {
            cargo_before_intermediate: cargo_before,
            loaded_cargo: loaded,
        });
    }

    let step_h = params.step_minutes / 60.0;
    let loading_time = (total - loaded) / rate;
    let dead_time = steps * step_h + params.dead_time_base_hours;
    let total_completion = loading_time + dead_time;

    let loading_before = (cargo_before - loaded) / rate;
    let waiting_steps = (steps - f64::from(params.intermediate_step_deduction)).max(0.0);
    let waiting = waiting_steps * step_h;
    let to_intermediate = loading_before + waiting;

    // Un tiempo fuera de rango (tasa casi nula, por ejemplo) no se puede representar como fecha: se rechaza
    // antes de convertir a segundos, así las sumas de marcas no pueden desbordar.
    let within = |h: f64| h.is_finite() && h.abs() <= MAX_RESULT_HOURS;
    if !(within(total_completion) && within(to_intermediate) && within(loading_before)) {
        return Err(MarineError::ResultOutOfRange);
    }

    let to_secs = |hours: f64| (hours * 3600.0).round() as i64;
    let intermediate_epoch = now_epoch + to_secs(to_intermediate);

    Ok(EtcResult {
        total_cargo: total,
        loaded_cargo: loaded,
        trimming_cargo: trimming,
        cargo_before_intermediate: cargo_before,
        loading_rate: rate,
        steps_remaining: steps_u,
        loading_time_h: loading_time,
        dead_time_h: dead_time,
        total_completion_time_h: total_completion,
        loading_time_before_intermediate_h: loading_before,
        intermediate_waiting_time_h: waiting,
        time_to_intermediate_h: to_intermediate,
        now_epoch,
        intermediate_epoch,
        unberthing_epoch: intermediate_epoch + to_secs(params.unberthing_hours),
        underwater_inspection_epoch: intermediate_epoch + to_secs(params.underwater_inspection_hours),
        etc_epoch: now_epoch + to_secs(total_completion),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heel(port: &str, starboard: &str, distance: &str, invert: bool) -> Result<HeelResult, MarineError> {
        compute_heel(&HeelInput {
            port: port.into(),
            starboard: starboard.into(),
            distance: distance.into(),
            invert,
        })
    }

    fn etc(total: &str, loaded: &str, trim: &str, rate: &str, steps: &str) -> EtcInput {
        EtcInput {
            total_cargo: total.into(),
            loaded_cargo: loaded.into(),
            trimming_cargo: trim.into(),
            loading_rate: rate.into(),
            steps_remaining: steps.into(),
        }
    }

    #[test]
    fn heel_upright_when_readings_match() {
        let r = heel("22", "22", "100", false).unwrap();
        assert_eq!(r.side, Side::Upright);
        assert_eq!(r.angle_deg, 0.0);
        assert_eq!(r.level_difference_cm, 0.0);
    }

    #[test]
    fn heel_sample_values_match_original_formula() {
        // Valores de ejemplo de la calculadora: 22 y 28 cm, L = 100 cm → tan = 0,06.
        let r = heel("22,0", "28,0", "100", false).unwrap();
        assert_eq!(r.side, Side::Starboard);
        assert!((r.tan - 0.06).abs() < 1e-12);
        assert!((r.abs_deg - 3.4336).abs() < 1e-3);
        assert_eq!((r.dms_deg, r.dms_minutes), (3, 26.0));
        assert!((r.level_difference_cm - 6.0).abs() < 1e-12);
        assert!((r.slope_cm_per_m - 6.0).abs() < 1e-12);
        assert_eq!(r.minuend_cm, 28.0);
        assert_eq!(r.subtrahend_cm, 22.0);
        assert!(!r.clipped);
    }

    #[test]
    fn heel_to_port_is_negative_and_invert_flips_sign() {
        let r = heel("28", "22", "100", false).unwrap();
        assert_eq!(r.side, Side::Port);
        assert!(r.angle_deg < 0.0);
        let inv = heel("22", "28", "100", true).unwrap();
        assert_eq!(inv.side, Side::Port, "con convención invertida, 22 < 28 escora a babor");
        assert!((inv.angle_deg - r.angle_deg).abs() < 1e-12);
    }

    #[test]
    fn heel_clips_drawing_but_keeps_exact_angle() {
        let r = heel("0", "200", "100", false).unwrap();
        assert!(r.clipped);
        assert_eq!(r.draw_angle_deg, DRAW_LIMIT_DEG);
        assert!((r.abs_deg - 63.4349).abs() < 1e-3);
    }

    #[test]
    fn heel_accepts_expressions_and_rejects_bad_input() {
        let r = heel("(20+2)", "40000/1000+22", "10*10", false).unwrap();
        assert_eq!(r.port_cm, 22.0);
        assert_eq!(r.starboard_cm, 62.0);
        assert_eq!(
            heel("-1", "2", "100", false),
            Err(MarineError::Negative { field: Field::Port })
        );
        assert_eq!(
            heel("1", "x", "100", false),
            Err(MarineError::InvalidNumber {
                field: Field::Starboard
            })
        );
        assert_eq!(heel("1", "2", "0", false), Err(MarineError::DistanceNotPositive));
    }

    #[test]
    fn etc_sample_values_match_original_calculator() {
        // Total 50 000, cargado 20 000, corte 5 000, 1 500 MT/h, 3 pasos. Con now = 0:
        // carga 20 h, muerto 3·10/60 + 1 = 1,5 h → ETC 21,5 h; intermedio 16,667 + 0,333 = 17 h.
        let r = compute_etc(&etc("50000", "20000", "5000", "1500", "3"), &EtcSettings::default(), 0).unwrap();
        assert!((r.loading_time_h - 20.0).abs() < 1e-9);
        assert!((r.dead_time_h - 1.5).abs() < 1e-9);
        assert!((r.total_completion_time_h - 21.5).abs() < 1e-9);
        assert!((r.time_to_intermediate_h - 17.0).abs() < 1e-9);
        assert_eq!(r.intermediate_epoch, 61_200);
        assert_eq!(r.unberthing_epoch, 61_200 + 4 * 3600);
        assert_eq!(r.underwater_inspection_epoch, 61_200 + 6 * 3600);
        assert_eq!(r.etc_epoch, 77_400);
    }

    #[test]
    fn etc_parameters_change_the_result() {
        let params = EtcSettings {
            step_minutes: 15.0,
            dead_time_base_hours: 2.0,
            intermediate_step_deduction: 0,
            unberthing_hours: 5.0,
            underwater_inspection_hours: 7.0,
        };
        let r = compute_etc(&etc("50000", "20000", "5000", "1500", "3"), &params, 1_000).unwrap();
        // Muerto: 3·15/60 + 2 = 2,75 h. Espera: 3 pasos·15/60 = 0,75 h.
        assert!((r.dead_time_h - 2.75).abs() < 1e-9);
        assert!((r.intermediate_waiting_time_h - 0.75).abs() < 1e-9);
        assert!((r.time_to_intermediate_h - (16.6666666667 + 0.75)).abs() < 1e-6);
        assert_eq!(r.now_epoch, 1_000);
        assert_eq!(r.unberthing_epoch - r.intermediate_epoch, 5 * 3600);
        assert_eq!(r.underwater_inspection_epoch - r.intermediate_epoch, 7 * 3600);
    }

    #[test]
    fn etc_waiting_never_negative() {
        let params = EtcSettings {
            intermediate_step_deduction: 10,
            ..EtcSettings::default()
        };
        let r = compute_etc(&etc("50000", "20000", "5000", "1500", "3"), &params, 0).unwrap();
        assert_eq!(r.intermediate_waiting_time_h, 0.0);
    }

    #[test]
    fn etc_validation_errors() {
        let p = EtcSettings::default();
        assert_eq!(
            compute_etc(&etc("50000", "20000", "5000", "0", "3"), &p, 0),
            Err(MarineError::LoadingRateNotPositive)
        );
        assert_eq!(
            compute_etc(&etc("50000", "60000", "5000", "1500", "3"), &p, 0),
            Err(MarineError::LoadedExceedsTotal)
        );
        assert_eq!(
            compute_etc(&etc("50000", "20000", "-1", "1500", "3"), &p, 0),
            Err(MarineError::TrimmingNegative)
        );
        assert_eq!(
            compute_etc(&etc("50000", "20000", "60000", "1500", "3"), &p, 0),
            Err(MarineError::TrimmingExceedsTotal)
        );
        assert_eq!(
            compute_etc(&etc("50000", "20000", "5000", "1500", "2,5"), &p, 0),
            Err(MarineError::StepsInvalid)
        );
        assert_eq!(
            compute_etc(&etc("50000", "20000", "5000", "1500", "0"), &p, 0),
            Err(MarineError::StepsInvalid)
        );
        assert_eq!(
            compute_etc(&etc("50000", "abc", "5000", "1500", "3"), &p, 0),
            Err(MarineError::InvalidNumber {
                field: Field::LoadedCargo
            })
        );
    }

    #[test]
    fn etc_detects_intermediate_already_passed() {
        let err = compute_etc(&etc("50000", "46000", "5000", "1500", "3"), &EtcSettings::default(), 0).unwrap_err();
        assert_eq!(
            err,
            MarineError::IntermediatePassed {
                cargo_before_intermediate: 45_000.0,
                loaded_cargo: 46_000.0
            }
        );
    }

    #[test]
    fn etc_rejects_negative_total_and_loaded() {
        let p = EtcSettings::default();
        // Antes, una carga cargada negativa pasaba sin error y el tiempo salía inflado.
        assert_eq!(
            compute_etc(&etc("50000", "-5000", "5000", "1500", "3"), &p, 0),
            Err(MarineError::Negative {
                field: Field::LoadedCargo
            })
        );
        assert_eq!(
            compute_etc(&etc("-1", "0", "0", "1500", "3"), &p, 0),
            Err(MarineError::Negative {
                field: Field::TotalCargo
            })
        );
    }

    #[test]
    fn etc_rejects_too_many_steps_and_out_of_range_results() {
        let p = EtcSettings::default();
        // Más pasos de los que caben en u32: antes se truncaban y la pantalla mostraba otro número.
        assert_eq!(
            compute_etc(&etc("50000", "20000", "5000", "1500", "5000000000"), &p, 0),
            Err(MarineError::StepsInvalid)
        );
        // Tasa casi nula: las horas se salen del rango representable como fecha (antes desbordaban i64).
        assert_eq!(
            compute_etc(&etc("50000", "0", "0", "0.00000000001", "1"), &p, 0),
            Err(MarineError::ResultOutOfRange)
        );
    }

    #[test]
    fn etc_rejects_invalid_parameters() {
        let input = etc("50000", "20000", "5000", "1500", "3");
        let bad_step = EtcSettings {
            step_minutes: 0.0,
            ..EtcSettings::default()
        };
        assert_eq!(
            compute_etc(&input, &bad_step, 0),
            Err(MarineError::InvalidParam { name: "stepMinutes" })
        );
        let nan_base = EtcSettings {
            dead_time_base_hours: f64::NAN,
            ..EtcSettings::default()
        };
        assert_eq!(
            compute_etc(&input, &nan_base, 0),
            Err(MarineError::InvalidParam {
                name: "deadTimeBaseHours"
            })
        );
    }
}
