//! Configuración tipada y versionada.
//!
//! - Todos los campos tienen `#[serde(default)]`: una clave ausente nunca invalida el archivo.
//! - Las claves desconocidas se conservan (`extra`) para no perder datos de versiones futuras.
//! - `schema_version` permite migraciones paso a paso; antes de migrar se guarda una copia `.bak`.
//! - La escritura es atómica ([`crate::fsx::write_atomic`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Versión actual del esquema de configuración.
///
/// - 1 → 2: el motor en línea por defecto pasa a Google (`gtx`, sin clave). Ver [`migrate_1_to_2`].
/// - 2 → 3: el OCR del convertidor (imágenes sueltas y embebidas) se activa por defecto. Ver [`migrate_2_to_3`].
pub const SCHEMA_VERSION: u32 = 3;

/// Idioma de la interfaz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    #[default]
    Es,
    En,
}

/// Atajos globales (sintaxis de acelerador: `Ctrl+Alt+N`). Cadena vacía = desactivado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hotkeys {
    pub clipnotes: String,
    pub translate_selection: String,
    pub translator: String,
    pub screen_ocr: String,
    /// Abre el convertidor a Markdown. Ausente en archivos anteriores → `Ctrl+Alt+C` (por `serde(default)`).
    pub converter: String,
    /// Abre la escora por manómetro. Ausente en archivos anteriores → `Ctrl+Alt+H`.
    pub heel: String,
    /// Abre la calculadora ETC. Ausente en archivos anteriores → `Ctrl+Alt+E`.
    pub etc: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            clipnotes: "Ctrl+Alt+N".into(),
            translate_selection: "Ctrl+Alt+T".into(),
            translator: "Ctrl+Alt+Shift+T".into(),
            screen_ocr: "Ctrl+Alt+O".into(),
            converter: "Ctrl+Alt+C".into(),
            heel: "Ctrl+Alt+H".into(),
            etc: "Ctrl+Alt+E".into(),
        }
    }
}

/// Opciones generales.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GeneralSettings {
    pub ui_language: UiLanguage,
    pub autostart: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            ui_language: UiLanguage::Es,
            autostart: false,
        }
    }
}

/// Opciones de ClipNotes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClipNotesSettings {
    /// Carpeta raíz de snippets; `None` = sin configurar.
    pub root: Option<PathBuf>,
    /// Ocultar extensiones en la lista.
    pub strip_extensions: bool,
    pub always_on_top: bool,
    pub window_width: u32,
    pub window_height: u32,
    /// Extensiones consideradas notas (minúsculas, sin punto).
    pub extensions: Vec<String>,
}

impl Default for ClipNotesSettings {
    fn default() -> Self {
        Self {
            root: None,
            strip_extensions: true,
            always_on_top: true,
            window_width: 360,
            window_height: 450,
            extensions: default_note_extensions(),
        }
    }
}

/// Lista de extensiones de ClipNotes heredada de la versión Electron (`main.js:188`).
pub fn default_note_extensions() -> Vec<String> {
    [
        "txt", "md", "json", "xml", "html", "css", "js", "ts", "py", "java", "c", "cpp", "h", "yaml", "yml", "ini",
        "cfg", "conf", "log", "csv", "env", "sh", "bat", "ps1", "sql", "rb", "php", "go", "rs", "toml",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Motor de traducción en línea. Por defecto, Google (`gtx`): sin clave ni configuración. `none` es
/// «Usar solo offline». Cualquier otro valor escrito a mano se lee como `gtx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OnlineEngine {
    /// Solo el traductor sin conexión.
    None,
    /// Google Translate (endpoint web, sin clave).
    #[default]
    #[serde(other)]
    Gtx,
}

/// Opciones del traductor. No hay claves de API: el motor en línea por defecto no las necesita.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TranslatorSettings {
    /// Código ISO 639-1 o `auto`.
    pub source_lang: String,
    pub target_lang: String,
    pub online_engine: OnlineEngine,
    /// Copiar automáticamente el resultado.
    pub auto_copy: bool,
    /// Traducir automáticamente tras una pausa al escribir.
    pub auto_translate: bool,
    pub history_size: u32,
    /// Términos que nunca se traducen (nombres de buques, códigos…).
    pub protected_terms: Vec<String>,
    /// Tamaño lógico de la ventana del traductor (se guarda al ocultarla, solo si cambió).
    pub window_width: u32,
    pub window_height: u32,
    /// La actualización cambió el motor en línea a Google sin preguntar: la UI lo avisa una vez y el usuario
    /// cierra el aviso (pasa a `false`). Lo activa [`load`] al migrar un archivo anterior.
    #[serde(default)]
    pub online_notice_pending: bool,
}

impl Default for TranslatorSettings {
    fn default() -> Self {
        Self {
            source_lang: "auto".into(),
            target_lang: "en".into(),
            online_engine: OnlineEngine::Gtx,
            auto_copy: false,
            auto_translate: false,
            history_size: 50,
            protected_terms: Vec::new(),
            window_width: 560,
            window_height: 440,
            online_notice_pending: false,
        }
    }
}

/// Política de nombre de salida del convertidor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OutputNaming {
    /// `informe.md`; si colisiona, `informe.pdf.md`; si aún colisiona, `informe.pdf (2).md`.
    #[default]
    StemThenFullName,
    /// Siempre `informe.pdf.md`.
    FullName,
}

/// Servicio MarkItDown del convertidor: motor principal cuando responde; si no, el convertidor offline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MarkItDownSettings {
    /// Interruptor manual. `false` usa siempre el convertidor offline, aunque haya endpoint.
    pub enabled: bool,
    /// Dirección del servicio propio (p. ej. `http://127.0.0.1:8765`). Vacía = no configurado.
    pub endpoint: String,
}

impl Default for MarkItDownSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            endpoint: String::new(),
        }
    }
}

/// Opciones del convertidor a Markdown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConverterSettings {
    pub output_dir: Option<PathBuf>,
    pub ocr_enabled: bool,
    pub ocr_embedded_images: bool,
    pub recursive: bool,
    pub overwrite: bool,
    pub naming: OutputNaming,
    pub markitdown: MarkItDownSettings,
}

impl Default for ConverterSettings {
    fn default() -> Self {
        Self {
            output_dir: None,
            // Con el worker `ocr` y sus modelos instalados, el OCR va activado (esquema 3).
            ocr_enabled: true,
            ocr_embedded_images: true,
            recursive: false,
            overwrite: false,
            naming: OutputNaming::StemThenFullName,
            markitdown: MarkItDownSettings::default(),
        }
    }
}

/// Modo del extractor de pantalla.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ScreenOcrMode {
    /// Windows.Media.Ocr (rápido) con caída a Paddle si no hay idioma instalado.
    #[default]
    Fast,
    /// PaddleOCR (preciso).
    Accurate,
}

/// Herramientas habilitadas. Una herramienta desactivada no aparece en la bandeja, no registra su atajo y
/// su ventana no se abre. Todas activas por defecto (archivos anteriores incluidos).
///
/// El instalador (MSI) deja la selección de herramientas en el registro; `installerSnapshot` guarda la última
/// selección aplicada, para adoptar solo los cambios del instalador y respetar lo que el usuario cambie aquí.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ToolsSettings {
    pub clipnotes: bool,
    pub translator: bool,
    pub converter: bool,
    pub screen_ocr: bool,
    pub heel: bool,
    pub etc: bool,
    /// Selección del instalador ya aplicada (`clipnotes=1;translator=0;…`). La UI no la edita.
    pub installer_snapshot: Option<String>,
}

impl Default for ToolsSettings {
    fn default() -> Self {
        Self {
            clipnotes: true,
            translator: true,
            converter: true,
            screen_ocr: true,
            heel: true,
            etc: true,
            installer_snapshot: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ScreenOcrSettings {
    pub mode: ScreenOcrMode,
}

/// Parámetros de la calculadora ETC (tiempo estimado de finalización de carga). Cada constante del cálculo
/// es configurable; los valores por defecto reproducen la fórmula original de la calculadora.
///
/// - Tiempo muerto = `pasos × duración del paso / 60 + tiempo muerto base`.
/// - Espera hasta el intermedio = `(pasos − descuento) × duración del paso / 60` (sin valores negativos).
/// - Desatraque = intermedio + `unberthingHours`; inspección subacuática = intermedio + `underwaterInspectionHours`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EtcSettings {
    /// Duración de un paso de remesa, en minutos.
    pub step_minutes: f64,
    /// Tiempo muerto fijo que se suma al tiempo de pasos, en horas.
    pub dead_time_base_hours: f64,
    /// Pasos que se descuentan de los pasos restantes para la espera hasta el intermedio.
    pub intermediate_step_deduction: u32,
    /// Horas desde el intermedio hasta el desatraque.
    pub unberthing_hours: f64,
    /// Horas desde el intermedio hasta la inspección subacuática.
    pub underwater_inspection_hours: f64,
}

impl Default for EtcSettings {
    fn default() -> Self {
        Self {
            step_minutes: 10.0,
            dead_time_base_hours: 1.0,
            intermediate_step_deduction: 1,
            unberthing_hours: 4.0,
            underwater_inspection_hours: 6.0,
        }
    }
}

/// Parámetros de la escora por manómetro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeelSettings {
    /// Distancia horizontal por defecto entre los dos tubos del manómetro, en centímetros.
    pub default_distance_cm: f64,
    /// Convención invertida por defecto (la lectura mayor no está en el lado que se hunde).
    pub invert_convention: bool,
}

impl Default for HeelSettings {
    fn default() -> Self {
        Self {
            default_distance_cm: 100.0,
            invert_convention: false,
        }
    }
}

/// Configuración de las herramientas marinas (escora por manómetro y ETC).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MarineSettings {
    pub etc: EtcSettings,
    pub heel: HeelSettings,
}

/// Configuración completa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub schema_version: u32,
    pub general: GeneralSettings,
    pub hotkeys: Hotkeys,
    pub clipnotes: ClipNotesSettings,
    pub translator: TranslatorSettings,
    pub converter: ConverterSettings,
    pub screen_ocr: ScreenOcrSettings,
    pub marine: MarineSettings,
    /// Herramientas habilitadas (selección del instalador y de Configuración).
    pub tools: ToolsSettings,
    /// Indica si ya se intentó importar la configuración de ClipNotes (Electron).
    pub legacy_imported: bool,
    /// Claves desconocidas (versiones futuras), conservadas al guardar.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            general: Default::default(),
            hotkeys: Default::default(),
            clipnotes: Default::default(),
            translator: Default::default(),
            converter: Default::default(),
            screen_ocr: Default::default(),
            marine: Default::default(),
            tools: Default::default(),
            legacy_imported: false,
            extra: BTreeMap::new(),
        }
    }
}

/// Resultado de cargar la configuración.
#[derive(Debug)]
pub struct LoadOutcome {
    pub settings: Settings,
    /// El archivo no existía (primer arranque).
    pub created: bool,
    /// El archivo estaba corrupto y se apartó como `.corrupt`.
    pub recovered_from_corruption: bool,
    pub migrated_from: Option<u32>,
}

/// 1 → 2: el motor en línea por defecto pasa a Google (`gtx`). Una sola vez, al cambiar la versión del
/// archivo: todo archivo v1 pasa a `gtx`, también el que tenía `none` (antes el valor por defecto) o un
/// motor de clave (DeepL/Azure, cuyas claves ya no se usan). Quien quiera solo offline lo elige después,
/// con el interruptor «Usar solo offline».
fn migrate_1_to_2(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        let translator = obj
            .entry("translator")
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if let Some(t) = translator.as_object_mut() {
            t.insert("onlineEngine".into(), serde_json::Value::from("gtx"));
        }
    }
}

/// 2 → 3: el OCR del convertidor (imágenes sueltas y embebidas) pasa a activado por defecto. Se aplica una
/// sola vez, al cambiar la versión del archivo: quien lo desactive después conserva su elección.
fn migrate_2_to_3(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        let converter = obj
            .entry("converter")
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if let Some(c) = converter.as_object_mut() {
            c.insert("ocrEnabled".into(), serde_json::Value::Bool(true));
            c.insert("ocrEmbeddedImages".into(), serde_json::Value::Bool(true));
        }
    }
}

/// Aplica las migraciones necesarias sobre el JSON crudo. Cada paso eleva la versión en 1.
fn migrate(mut value: serde_json::Value) -> (serde_json::Value, Option<u32>) {
    let from = value.get("schemaVersion").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if from >= SCHEMA_VERSION {
        return (value, None);
    }
    let mut v = from;
    while v < SCHEMA_VERSION {
        #[allow(clippy::single_match)]
        match v {
            // 0 → 1: archivo sin versión (no hay datos previos que transformar).
            0 => {}
            1 => migrate_1_to_2(&mut value),
            2 => migrate_2_to_3(&mut value),
            _ => {}
        }
        v += 1;
    }
    if let Some(obj) = value.as_object_mut() {
        obj.insert("schemaVersion".into(), serde_json::Value::from(SCHEMA_VERSION));
    }
    (value, Some(from))
}

/// Carga la configuración desde `path`. Nunca falla por contenido inválido: lo aparta y usa valores por defecto.
pub fn load(path: &Path) -> Result<LoadOutcome> {
    let raw = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LoadOutcome {
                settings: Settings::default(),
                created: true,
                recovered_from_corruption: false,
                migrated_from: None,
            });
        }
        Err(e) => return Err(e).with_context(|| format!("no se pudo leer {}", path.display())),
    };
    let value: serde_json::Value = match serde_json::from_slice(&raw) {
        Ok(v @ serde_json::Value::Object(_)) => v,
        _ => {
            let bad = path.with_extension("json.corrupt");
            let _ = std::fs::rename(path, &bad);
            tracing::warn!(file = %path.display(), "configuración corrupta; apartada en {}", bad.display());
            return Ok(LoadOutcome {
                settings: Settings::default(),
                created: false,
                recovered_from_corruption: true,
                migrated_from: None,
            });
        }
    };
    let (value, migrated_from) = migrate(value);
    if migrated_from.is_some() {
        let _ = std::fs::write(
            path.with_extension(format!("json.v{}.bak", migrated_from.unwrap_or(0))),
            &raw,
        );
    }
    let mut settings: Settings = serde_json::from_value(value).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "configuración con tipos inválidos; se usan valores por defecto");
        Settings::default()
    });
    if matches!(migrated_from, Some(from) if from < 2) {
        // La migración 1→2 cambió el motor en línea: se avisa una vez, sin tocar la elección ya migrada.
        // (La 2→3 solo toca el convertidor y no debe disparar este aviso.)
        settings.translator.online_notice_pending = true;
    }
    Ok(LoadOutcome {
        settings,
        created: false,
        recovered_from_corruption: false,
        migrated_from,
    })
}

/// Guarda la configuración de forma atómica.
pub fn save(path: &Path, settings: &Settings) -> Result<()> {
    let json = serde_json::to_vec_pretty(settings)?;
    crate::fsx::write_atomic(path, &json)
}

/// Almacén compartido (hilo-seguro) con guardado explícito.
#[derive(Clone)]
pub struct SettingsStore {
    path: PathBuf,
    inner: Arc<RwLock<Settings>>,
}

impl SettingsStore {
    /// Carga desde disco; si es el primer arranque, guarda los valores por defecto.
    pub fn open(path: PathBuf) -> Result<(Self, LoadOutcome)> {
        let outcome = load(&path)?;
        let store = Self {
            path,
            inner: Arc::new(RwLock::new(outcome.settings.clone())),
        };
        if outcome.created || outcome.migrated_from.is_some() || outcome.recovered_from_corruption {
            store.save()?;
        }
        Ok((store, outcome))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copia de la configuración actual.
    pub fn get(&self) -> Settings {
        self.inner.read().expect("settings lock envenenado").clone()
    }

    /// Modifica en memoria y guarda en disco. Devuelve la configuración resultante.
    pub fn update<F: FnOnce(&mut Settings)>(&self, f: F) -> Result<Settings> {
        let snapshot = {
            let mut g = self.inner.write().expect("settings lock envenenado");
            f(&mut g);
            g.clone()
        };
        save(&self.path, &snapshot)?;
        Ok(snapshot)
    }

    /// Reemplaza completamente (p. ej. desde la UI) y guarda.
    pub fn replace(&self, mut new: Settings) -> Result<Settings> {
        new.schema_version = SCHEMA_VERSION;
        self.update(|s| *s = new)
    }

    pub fn save(&self) -> Result<()> {
        save(&self.path, &self.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let d = tempfile::tempdir().unwrap();
        let out = load(&d.path().join("settings.json")).unwrap();
        assert!(out.created);
        assert_eq!(out.settings, Settings::default());
    }

    #[test]
    fn roundtrip_and_unknown_keys_preserved() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(
            &p,
            r#"{"schemaVersion":1,"futureKey":{"a":1},"clipnotes":{"stripExtensions":false}}"#,
        )
        .unwrap();
        let (store, _) = SettingsStore::open(p.clone()).unwrap();
        let s = store.get();
        assert!(!s.clipnotes.strip_extensions);
        assert_eq!(s.clipnotes.window_width, 360, "campos ausentes usan default");
        store.save().unwrap();
        let back: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(back["futureKey"]["a"], 1);
    }

    #[test]
    fn corrupt_file_is_set_aside() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, b"{ esto no es json").unwrap();
        let (store, out) = SettingsStore::open(p.clone()).unwrap();
        assert!(out.recovered_from_corruption);
        assert!(d.path().join("settings.json.corrupt").exists());
        assert_eq!(store.get(), Settings::default());
        assert!(p.exists(), "se reescribe un archivo válido");
    }

    #[test]
    fn unversioned_file_is_migrated_with_backup() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"general":{"uiLanguage":"en"}}"#).unwrap();
        let (store, out) = SettingsStore::open(p.clone()).unwrap();
        assert_eq!(out.migrated_from, Some(0));
        assert_eq!(store.get().general.ui_language, UiLanguage::En);
        assert!(d.path().join("settings.json.v0.bak").exists());
    }

    /// Archivos de la 0.1.x (sin `autoTranslate` ni el tamaño de la ventana del traductor): los campos
    /// nuevos toman su valor por defecto y el resto se conserva.
    /// El convertidor (0.3) no existe en archivos anteriores: se usan sus valores por defecto (OCR activado
    /// desde el esquema 3). Un bloque parcial completa lo que falta y con sobrescritura desactivada.
    #[test]
    fn converter_settings_default_when_missing_or_partial() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":3,"clipnotes":{"windowWidth":360}}"#).unwrap();
        let out = load(&p).unwrap();
        assert_eq!(out.settings.converter, ConverterSettings::default());
        assert!(!out.settings.converter.overwrite);
        assert!(out.settings.converter.ocr_enabled);
        assert!(out.settings.converter.ocr_embedded_images);

        // Una elección explícita del usuario (OCR desactivado) se respeta en el esquema actual.
        std::fs::write(
            &p,
            r#"{"schemaVersion":3,"converter":{"recursive":true,"naming":"fullName","ocrEnabled":false}}"#,
        )
        .unwrap();
        let out = load(&p).unwrap();
        let c = out.settings.converter;
        assert!(c.recursive);
        assert_eq!(c.naming, OutputNaming::FullName);
        assert!(!c.overwrite);
        assert_eq!(c.output_dir, None);
        assert!(!c.ocr_enabled);
        assert!(c.ocr_embedded_images, "campo ausente: valor por defecto");

        // Ida y vuelta: los nombres se escriben en camelCase y se leen igual.
        let (store, _) = SettingsStore::open(p.clone()).unwrap();
        store.save().unwrap();
        let back: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(back["converter"]["naming"], "fullName");
        assert_eq!(back["converter"]["ocrEmbeddedImages"], true);
        assert_eq!(back["converter"]["outputDir"], serde_json::Value::Null);
    }

    /// MarkItDown: sin sección se usa el interruptor encendido y ningún endpoint (convertidor offline).
    /// Con un endpoint guardado, la sección completa se lee tal cual.
    #[test]
    fn markitdown_settings_default_and_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":3,"converter":{"recursive":true}}"#).unwrap();
        let s = load(&p).unwrap().settings;
        assert_eq!(s.converter.markitdown, MarkItDownSettings::default());
        assert!(s.converter.markitdown.enabled);
        assert!(s.converter.markitdown.endpoint.is_empty());

        std::fs::write(
            &p,
            r#"{"schemaVersion":3,"converter":{"markitdown":{"enabled":false,"endpoint":"http://127.0.0.1:8765"}}}"#,
        )
        .unwrap();
        let s = load(&p).unwrap().settings;
        assert!(!s.converter.markitdown.enabled);
        assert_eq!(s.converter.markitdown.endpoint, "http://127.0.0.1:8765");
        assert!(s.converter.recursive == ConverterSettings::default().recursive);
    }

    #[test]
    fn tools_default_enabled_and_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":3}"#).unwrap();
        let s = load(&p).unwrap().settings;
        assert_eq!(s.tools, ToolsSettings::default());
        assert!(s.tools.heel && s.tools.etc && s.tools.clipnotes);

        std::fs::write(
            &p,
            r#"{"schemaVersion":3,"tools":{"heel":false,"installerSnapshot":"heel=0"}}"#,
        )
        .unwrap();
        let s = load(&p).unwrap().settings;
        assert!(!s.tools.heel);
        assert!(s.tools.etc, "las ausentes siguen activas");
        assert_eq!(s.tools.installer_snapshot.as_deref(), Some("heel=0"));
    }

    /// Archivos anteriores a las herramientas marinas: sin `marine` ni `heel`/`etc` en atajos, se usan los valores
    /// por defecto de la calculadora original (10 min por paso, 1 h base, 4 h y 6 h de desatraque e inspección).
    #[test]
    fn marine_settings_default_when_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":3,"hotkeys":{"clipnotes":"Ctrl+Alt+N"}}"#).unwrap();
        let s = load(&p).unwrap().settings;
        assert_eq!(s.marine, MarineSettings::default());
        assert_eq!(s.marine.etc.step_minutes, 10.0);
        assert_eq!(s.marine.etc.dead_time_base_hours, 1.0);
        assert_eq!(s.marine.etc.intermediate_step_deduction, 1);
        assert_eq!(s.marine.etc.unberthing_hours, 4.0);
        assert_eq!(s.marine.etc.underwater_inspection_hours, 6.0);
        assert_eq!(s.marine.heel.default_distance_cm, 100.0);
        assert!(!s.marine.heel.invert_convention);
        assert_eq!(s.hotkeys.heel, "Ctrl+Alt+H");
        assert_eq!(s.hotkeys.etc, "Ctrl+Alt+E");
        assert_eq!(s.hotkeys.clipnotes, "Ctrl+Alt+N", "el atajo existente se respeta");
    }

    /// Un bloque `marine` parcial completa lo que falta y la ida y vuelta conserva los valores.
    #[test]
    fn marine_settings_partial_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":3,"marine":{"etc":{"stepMinutes":15}}}"#).unwrap();
        let (store, _) = SettingsStore::open(p.clone()).unwrap();
        let s = store.get();
        assert_eq!(s.marine.etc.step_minutes, 15.0);
        assert_eq!(s.marine.etc.unberthing_hours, 4.0);
        store.save().unwrap();
        let back: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(back["marine"]["etc"]["stepMinutes"], 15.0);
        assert_eq!(back["marine"]["heel"]["defaultDistanceCm"], 100.0);
        assert_eq!(back["hotkeys"]["etc"], "Ctrl+Alt+E");
    }

    /// Migración 2 → 3: el OCR pasa a activado (imágenes sueltas y embebidas), una sola vez, con copia
    /// de seguridad. No dispara el aviso de cambio de motor de la migración 1 → 2.
    #[test]
    fn migration_2_to_3_enables_ocr_once_with_backup() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        let original = r#"{"schemaVersion":2,"converter":{"recursive":true,"ocrEnabled":false},"translator":{"onlineEngine":"gtx"}}"#;
        std::fs::write(&p, original).unwrap();
        let (store, out) = SettingsStore::open(p.clone()).unwrap();
        assert_eq!(out.migrated_from, Some(2));
        let s = store.get();
        assert_eq!(s.schema_version, 3);
        assert!(s.converter.ocr_enabled);
        assert!(s.converter.ocr_embedded_images);
        assert!(s.converter.recursive, "el resto del bloque se conserva");
        assert!(
            !s.translator.online_notice_pending,
            "la 2→3 no avisa de cambio de motor"
        );
        assert_eq!(
            std::fs::read(d.path().join("settings.json.v2.bak")).unwrap(),
            original.as_bytes()
        );

        // Abrir de nuevo no vuelve a migrar: la elección posterior del usuario se mantiene.
        store
            .update(|s| {
                s.converter.ocr_enabled = false;
            })
            .unwrap();
        let (again, out) = SettingsStore::open(p.clone()).unwrap();
        assert_eq!(out.migrated_from, None);
        assert!(!again.get().converter.ocr_enabled);
    }

    /// Un archivo v1 pasa por 1→2 y 2→3 en una sola apertura: motor en línea a Google y OCR activado.
    #[test]
    fn migration_chain_from_v1_reaches_current_schema() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":1,"translator":{"onlineEngine":"none"}}"#).unwrap();
        let (store, out) = SettingsStore::open(p.clone()).unwrap();
        assert_eq!(out.migrated_from, Some(1));
        let s = store.get();
        assert_eq!(s.schema_version, SCHEMA_VERSION);
        assert_eq!(s.translator.online_engine, OnlineEngine::Gtx);
        assert!(s.translator.online_notice_pending);
        assert!(s.converter.ocr_enabled && s.converter.ocr_embedded_images);
    }

    #[test]
    fn schema_is_3_and_new_installs_have_ocr_on() {
        assert_eq!(SCHEMA_VERSION, 3);
        let d = tempfile::tempdir().unwrap();
        let (store, out) = SettingsStore::open(d.path().join("settings.json")).unwrap();
        assert!(out.created);
        assert!(store.get().converter.ocr_enabled);
        assert!(store.get().converter.ocr_embedded_images);
    }

    /// Un archivo escrito antes del atajo del convertidor (sin `converter`) recibe `Ctrl+Alt+C`,
    /// conserva los atajos que ya tenía y, al guardarlo, escribe el campo.
    #[test]
    fn converter_hotkey_defaults_when_missing_and_keeps_others() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(
            &p,
            r#"{"schemaVersion":2,"hotkeys":{"clipnotes":"Ctrl+Alt+M","translator":"Ctrl+Alt+Shift+T"}}"#,
        )
        .unwrap();
        let (store, _) = SettingsStore::open(p.clone()).unwrap();
        let h = store.get().hotkeys;
        assert_eq!(h.converter, "Ctrl+Alt+C");
        assert_eq!(h.clipnotes, "Ctrl+Alt+M");
        assert_eq!(h.screen_ocr, "Ctrl+Alt+O");
        store.save().unwrap();
        let back: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(back["hotkeys"]["converter"], "Ctrl+Alt+C");
    }

    #[test]
    fn translator_fields_added_in_0_2_default_when_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(
            &p,
            r#"{"schemaVersion":1,"translator":{"sourceLang":"es","targetLang":"en","autoCopy":true,"historySize":20,"protectedTerms":["NORDIC SEA"]}}"#,
        )
        .unwrap();
        let (store, out) = SettingsStore::open(p.clone()).unwrap();
        assert_eq!(out.migrated_from, Some(1));
        let t = store.get().translator;
        assert_eq!(t.source_lang, "es");
        assert!(t.auto_copy);
        assert_eq!(t.history_size, 20);
        assert_eq!(t.protected_terms, vec!["NORDIC SEA".to_string()]);
        assert!(!t.auto_translate);
        assert_eq!((t.window_width, t.window_height), (560, 440));
        assert_eq!(t.online_engine, OnlineEngine::Gtx);
        // Y se guardan con nombres camelCase.
        store.save().unwrap();
        let back: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(back["translator"]["autoTranslate"], false);
        assert_eq!(back["translator"]["windowWidth"], 560);
        assert_eq!(back["translator"]["windowHeight"], 440);
        assert_eq!(back["translator"]["onlineEngine"], "gtx");
    }

    /// Migración 1 → 2 (motor en línea por defecto = Google): todo archivo v1 pasa a `gtx` una sola vez,
    /// también el que tenía `none`, DeepL o Azure. Un archivo ya en v2 con «solo offline» se respeta.
    #[test]
    fn v1_online_engine_moves_to_gtx_once() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        for old in [r#""none""#, r#""deepl""#, r#""azure""#] {
            std::fs::write(
                &p,
                format!(r#"{{"schemaVersion":1,"translator":{{"onlineEngine":{old},"azureRegion":"westeurope"}}}}"#),
            )
            .unwrap();
            let (store, out) = SettingsStore::open(p.clone()).unwrap();
            assert_eq!(out.migrated_from, Some(1), "{old}");
            assert_eq!(store.get().translator.online_engine, OnlineEngine::Gtx, "{old}");
            assert!(
                store.get().translator.online_notice_pending,
                "{old}: aviso de cambio de motor"
            );
            assert!(d.path().join("settings.json.v1.bak").exists());
            std::fs::remove_file(d.path().join("settings.json.v1.bak")).unwrap();
        }
        // Ya migrado: el usuario que elige «solo offline» lo conserva al reabrir.
        std::fs::write(&p, r#"{"schemaVersion":3,"translator":{"onlineEngine":"none"}}"#).unwrap();
        let (store, out) = SettingsStore::open(p.clone()).unwrap();
        assert_eq!(out.migrated_from, None);
        assert_eq!(store.get().translator.online_engine, OnlineEngine::None);
        assert!(!store.get().translator.online_notice_pending);
        // Un valor desconocido escrito a mano se lee como gtx (nunca invalida el archivo).
        std::fs::write(&p, r#"{"schemaVersion":3,"translator":{"onlineEngine":"deepl"}}"#).unwrap();
        let out = load(&p).unwrap();
        assert_eq!(out.settings.translator.online_engine, OnlineEngine::Gtx);
    }

    #[test]
    fn new_installs_are_online_by_default() {
        let d = tempfile::tempdir().unwrap();
        let (store, out) = SettingsStore::open(d.path().join("settings.json")).unwrap();
        assert!(out.created);
        assert_eq!(store.get().schema_version, SCHEMA_VERSION);
        assert_eq!(store.get().translator.online_engine, OnlineEngine::Gtx);
    }

    #[test]
    fn wrong_types_fall_back_to_defaults() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"schemaVersion":2,"clipnotes":{"windowWidth":"ancho"}}"#).unwrap();
        let out = load(&p).unwrap();
        assert_eq!(out.settings.clipnotes.window_width, 360);
    }
}
