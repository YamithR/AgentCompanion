// Tipos y envoltorios de los comandos Tauri (espejo de ac_core::settings y src-tauri/src/commands.rs).
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export type UiLanguage = 'es' | 'en';
export type OnlineEngine = 'none' | 'gtx';
export type OutputNaming = 'stemThenFullName' | 'fullName';
export type ScreenOcrMode = 'fast' | 'accurate';
export type HotkeyAction = 'clipnotes' | 'translateSelection' | 'translator' | 'screenOcr' | 'converter' | 'heel' | 'etc';

/** Herramientas habilitadas (instalador y Configuración). `installerSnapshot` lo gestiona la app. */
export interface ToolsSettings {
  clipnotes: boolean;
  translator: boolean;
  converter: boolean;
  screenOcr: boolean;
  heel: boolean;
  etc: boolean;
  installerSnapshot: string | null;
}
export type ToolId = Exclude<keyof ToolsSettings, 'installerSnapshot'>;

export interface Settings {
  schemaVersion: number;
  general: { uiLanguage: UiLanguage; autostart: boolean };
  hotkeys: Record<HotkeyAction, string>;
  clipnotes: {
    root: string | null;
    stripExtensions: boolean;
    alwaysOnTop: boolean;
    windowWidth: number;
    windowHeight: number;
    extensions: string[];
  };
  translator: {
    sourceLang: string;
    targetLang: string;
    onlineEngine: OnlineEngine;
    autoCopy: boolean;
    autoTranslate: boolean;
    historySize: number;
    protectedTerms: string[];
    windowWidth: number;
    windowHeight: number;
    /** Aviso único tras la migración que puso Google como motor en línea (se cierra desde el traductor). */
    onlineNoticePending: boolean;
  };
  converter: {
    outputDir: string | null;
    ocrEnabled: boolean;
    ocrEmbeddedImages: boolean;
    markitdown: MarkItDownSettings;
    recursive: boolean;
    overwrite: boolean;
    naming: OutputNaming;
  };
  screenOcr: { mode: ScreenOcrMode };
  marine: { etc: EtcParams; heel: HeelParams };
  tools: ToolsSettings;
  legacyImported: boolean;
  // Claves desconocidas (versiones futuras) se conservan tal cual.
  [extra: string]: unknown;
}

export type AcceleratorError =
  | { code: 'emptyToken' }
  | { code: 'unknownKey'; token: string }
  | { code: 'missingKey' }
  | { code: 'multipleKeys'; first: string; second: string }
  | { code: 'missingModifier' }
  | { code: 'shiftOnly' }
  | { code: 'reserved' };

export type HotkeyError =
  | { kind: 'invalid'; action: HotkeyAction; accelerator: string; error: AcceleratorError }
  | { kind: 'duplicate'; action: HotkeyAction; other: HotkeyAction; accelerator: string }
  | { kind: 'conflict'; action: HotkeyAction; accelerator: string; message: string };

export interface FieldError {
  field: string;
  code: string;
}

export type SaveError =
  | { kind: 'validation'; error: FieldError }
  | { kind: 'hotkey'; error: HotkeyError }
  | { kind: 'io'; message: string };

export interface SaveWarning {
  code: 'hotkeyUnavailable' | 'autostartFailed' | 'trayFailed';
  detail: string;
  action?: HotkeyAction;
  accelerator?: string;
}

export interface SaveOutcome {
  settings: Settings;
  warnings: SaveWarning[];
}

export interface HotkeyFailure {
  action: HotkeyAction;
  accelerator: string;
  message: string;
}

export interface HotkeyStatus {
  action: HotkeyAction;
  accelerator: string;
  registered: boolean;
}

export interface AppInfo {
  name: string;
  version: string;
  tauriVersion: string;
  webviewVersion: string | null;
  os: string;
  debug: boolean;
  settingsPath: string;
  logsDir: string;
  resourceDir: string | null;
  licensesDir: string | null;
}

export const SETTINGS_CHANGED = 'settings-changed';
export const SETTINGS_OPEN_TAB = 'settings-open-tab';
export const CLIPNOTES_SHOWN = 'clipnotes-shown';

// --- ClipNotes (espejo de ac_clipnotes y src-tauri/src/clipnotes.rs) ---

export type EntryKind = 'folder' | 'note';

export interface Entry {
  name: string;
  displayName: string;
  rel: string;
  kind: EntryKind;
  size: number;
  modifiedMs: number | null;
}

export interface Crumb {
  name: string;
  rel: string;
}

export interface Listing {
  rel: string;
  parent: string | null;
  breadcrumbs: Crumb[];
  entries: Entry[];
}

export interface SearchHit {
  entry: Entry;
  matchedName: boolean;
  snippet: string | null;
}

export interface SearchResult {
  hits: SearchHit[];
  truncated: boolean;
  scannedFiles: number;
}

export interface SearchResponse {
  generation: number;
  stale: boolean;
  result: SearchResult;
}

export type LibraryStatus = 'ready' | 'noRoot' | 'rootMissing';

export interface ClipNotesInfo {
  status: LibraryStatus;
  root: string | null;
  lastRel: string;
  /** Generación de la biblioteca (cambia con la raíz). Se devuelve en las operaciones que modifican. */
  generation: number;
}

/** Nota abierta en el editor. */
export interface NoteDoc {
  text: string;
  /** Huella del contenido en disco: se envía al guardar para detectar cambios externos. */
  version: string;
  /** Bytes no decodificables: el editor la abre en solo lectura. */
  lossy: boolean;
}

export interface SavedNote {
  entry: Entry;
  version: string;
}

/** Códigos de `ClipError::InvalidName`. */
export type InvalidNameCode =
  | 'empty'
  | 'dotName'
  | 'tooLong'
  | 'trailingDotOrSpace'
  | 'forbiddenChar'
  | 'reserved'
  | 'hidden'
  | 'nul'
  | 'alternateDataStream'
  | 'root';

export type ClipError =
  | { kind: 'notFound' }
  | { kind: 'outsideRoot' }
  /** `detail`: ruta relativa del elemento que ya existe. */
  | { kind: 'alreadyExists'; detail?: string }
  /** Nunca se reemplaza (destino carpeta, o carpeta sobre archivo): la UI no ofrece sobrescribir. */
  | { kind: 'cannotReplace'; detail?: string }
  | { kind: 'invalidName'; detail: InvalidNameCode }
  | { kind: 'tooLarge' }
  | { kind: 'locked' }
  | { kind: 'conflict' }
  | { kind: 'lossy' }
  | { kind: 'libraryChanged' }
  | { kind: 'io'; detail: string }
  | { kind: 'noLibrary' }
  | { kind: 'clipboard'; detail: string }
  | { kind: 'internal'; detail: string };

export function isClipError(e: unknown): e is ClipError {
  return typeof e === 'object' && e !== null && 'kind' in e && typeof (e as { kind: unknown }).kind === 'string';
}

export const clipnotes = {
  state: (retry = false) => invoke<ClipNotesInfo>('clipnotes_state', { retry }),
  pickRoot: (title: string) => invoke<ClipNotesInfo | null>('clipnotes_pick_root', { title }),
  list: (rel: string) => invoke<Listing>('clipnotes_list', { rel }),
  read: (rel: string, maxChars?: number) => invoke<string>('clipnotes_read', { rel, maxChars }),
  copy: (rel: string, hide = true) => invoke<void>('clipnotes_copy', { rel, hide }),
  search: (query: string, generation: number) => invoke<SearchResponse>('clipnotes_search', { query, generation }),
  openNote: (rel: string, libGen?: number) => invoke<NoteDoc>('clipnotes_open_note', { rel, libGen }),
  createNote: (dir: string, name: string, libGen?: number, content = '') =>
    invoke<Entry>('clipnotes_create_note', { dir, name, content, libGen }),
  createFolder: (dir: string, name: string, libGen?: number) =>
    invoke<Entry>('clipnotes_create_folder', { dir, name, libGen }),
  /** `expected = null` sobrescribe sin comprobar cambios externos. */
  save: (rel: string, content: string, expected: string | null, libGen?: number) =>
    invoke<SavedNote>('clipnotes_save', { rel, content, expected, libGen }),
  /** `overwrite = true` solo después de que el usuario confirme el reemplazo del destino listado. */
  rename: (rel: string, newName: string, libGen?: number, overwrite?: boolean) =>
    invoke<Entry>('clipnotes_rename', { rel, newName, libGen, overwrite }),
  remove: (rel: string, libGen?: number) => invoke<void>('clipnotes_delete', { rel, libGen }),
  openInExplorer: (rel: string) => invoke<void>('clipnotes_open_in_explorer', { rel }),
  setModal: (open: boolean) => invoke<void>('clipnotes_set_modal', { open }),
  openSettings: () => invoke<void>('clipnotes_open_settings'),
};

// --- Herramientas marinas (espejo de ac_core::settings::{EtcSettings, HeelSettings} y ac_marine) ---

/** Constantes configurables de la calculadora ETC (valores por defecto = calculadora original). */
export interface EtcParams {
  /** Duración de un paso de remesa, en minutos. */
  stepMinutes: number;
  /** Tiempo muerto fijo que se suma, en horas. */
  deadTimeBaseHours: number;
  /** Pasos que se descuentan de los restantes para la espera hasta el intermedio. */
  intermediateStepDeduction: number;
  /** Horas desde el intermedio hasta el desatraque. */
  unberthingHours: number;
  /** Horas desde el intermedio hasta la inspección subacuática. */
  underwaterInspectionHours: number;
}

export interface HeelParams {
  defaultDistanceCm: number;
  invertConvention: boolean;
}

export interface MarineSettings {
  etc: EtcParams;
  heel: HeelParams;
}

export interface HeelInput {
  port: string;
  starboard: string;
  distance: string;
  invert: boolean;
}

export type HeelSide = 'upright' | 'starboard' | 'port';

export interface HeelResult {
  side: HeelSide;
  angleDeg: number;
  absDeg: number;
  dmsDeg: number;
  dmsMinutes: number;
  tan: number;
  radians: number;
  levelDifferenceCm: number;
  slopeCmPerM: number;
  drawAngleDeg: number;
  clipped: boolean;
  portCm: number;
  starboardCm: number;
  distanceCm: number;
  minuendCm: number;
  subtrahendCm: number;
}

export interface EtcInput {
  totalCargo: string;
  loadedCargo: string;
  trimmingCargo: string;
  loadingRate: string;
  stepsRemaining: string;
}

export interface EtcResult {
  totalCargo: number;
  loadedCargo: number;
  trimmingCargo: number;
  cargoBeforeIntermediate: number;
  loadingRate: number;
  stepsRemaining: number;
  loadingTimeH: number;
  deadTimeH: number;
  totalCompletionTimeH: number;
  loadingTimeBeforeIntermediateH: number;
  intermediateWaitingTimeH: number;
  timeToIntermediateH: number;
  nowEpoch: number;
  intermediateEpoch: number;
  unberthingEpoch: number;
  underwaterInspectionEpoch: number;
  etcEpoch: number;
}

/** Error de cálculo de `ac_marine::MarineError` (código para traducir en la UI). */
export type MarineError =
  | { code: 'invalidNumber'; field: MarineField }
  | { code: 'negative'; field: MarineField }
  | { code: 'distanceNotPositive' }
  | { code: 'loadingRateNotPositive' }
  | { code: 'loadedExceedsTotal' }
  | { code: 'trimmingNegative' }
  | { code: 'trimmingExceedsTotal' }
  | { code: 'stepsInvalid' }
  | { code: 'intermediatePassed'; cargoBeforeIntermediate: number; loadedCargo: number }
  | { code: 'invalidParam'; name: string };

export type MarineField =
  | 'port'
  | 'starboard'
  | 'distance'
  | 'totalCargo'
  | 'loadedCargo'
  | 'trimmingCargo'
  | 'loadingRate'
  | 'stepsRemaining';

export type MarineSaveError = { kind: 'invalid'; error: MarineError } | { kind: 'io'; message: string };

export const marine = {
  settings: () => invoke<MarineSettings>('marine_settings'),
  heel: (input: HeelInput) => invoke<HeelResult>('marine_heel', { input }),
  etc: (input: EtcInput, params: EtcParams) => invoke<EtcResult>('marine_etc', { input, params }),
  saveEtc: (params: EtcParams) => invoke<MarineSettings>('marine_save_etc', { params }),
  saveHeel: (params: HeelParams) => invoke<MarineSettings>('marine_save_heel', { params }),
};

export const api = {
  getSettings: () => invoke<Settings>('get_settings'),
  saveSettings: (settings: Settings) => invoke<SaveOutcome>('save_settings', { settings }),
  validateHotkey: (accelerator: string) => invoke<string | null>('validate_hotkey', { accelerator }),
  setHotkeysSuspended: (suspended: boolean) => invoke<HotkeyFailure[]>('set_hotkeys_suspended', { suspended }),
  getHotkeyStatus: () => invoke<[HotkeyStatus[], HotkeyFailure[]]>('get_hotkey_status'),
  getAppInfo: () => invoke<AppInfo>('get_app_info'),
  copyDiagnostics: () => invoke<string>('copy_diagnostics'),
  openLogsFolder: () => invoke<void>('open_logs_folder'),
  openLicensesFolder: () => invoke<void>('open_licenses_folder'),
  pickFolder: (title?: string, defaultPath?: string | null) =>
    invoke<string | null>('pick_folder', { title, defaultPath: defaultPath ?? undefined }),
  showWindow: (label: 'clipnotes' | 'translator' | 'converter' | 'heel' | 'etc' | 'settings' | 'about', tab?: string) =>
    invoke<void>('show_window', { label, tab }),
  closeCurrentWindow: () => invoke<void>('close_current_window'),
};

// --- Traductor (espejo de src-tauri/src/translator.rs y ac_translate) ---

export type Lang = 'es' | 'en';
export type SourceLang = 'auto' | Lang;
export type EngineId = 'offline' | 'gtx';

/** `TranslateError` serializado (`{kind, detail}`). */
export interface TranslateErrorJson {
  kind: string;
  detail?: unknown;
}

export interface TranslateResult {
  text: string;
  src: Lang;
  tgt: Lang;
  detected: Lang | null;
  engine: EngineId;
  /** Motor online que falló antes de caer al offline, con su error. */
  fellBackFrom: [EngineId, TranslateErrorJson] | null;
  /** Códigos de aviso (`placeholderLost:1`, `onlineFallback:gtx:timeout`…). */
  warnings: string[];
  /** Avisos ya traducidos al idioma de la UI (mismo orden que `warnings`). */
  warningTexts: string[];
  generation: number;
  elapsedMs: number;
}

export type FailureKind =
  | 'cancelled'
  | 'offline'
  | 'timeout'
  | 'rateLimited'
  | 'quota'
  | 'blocked'
  | 'offlineUnavailable'
  | 'workerDisabled'
  | 'worker'
  | 'serviceUnavailable'
  | 'badResponse'
  | 'tooLong'
  | 'internal';

export interface TranslateFailure {
  generation: number;
  kind: FailureKind;
  code: string;
  retryAfterS: number | null;
  detail: string | null;
}

export function isTranslateFailure(e: unknown): e is TranslateFailure {
  return typeof e === 'object' && e !== null && 'kind' in e && 'generation' in e;
}

export interface HistoryEntry {
  tsMs: number;
  src: Lang;
  tgt: Lang;
  engine: EngineId;
  input: string;
  output: string;
  /** La entrada o la salida se guardó recortada (máx. 2000 caracteres). */
  truncated: boolean;
}

export interface EngineTest {
  engine: EngineId;
  elapsedMs: number;
  sample: string;
}

export type WorkerStatus =
  | { state: 'stopped' }
  | { state: 'starting' }
  | { state: 'ready' }
  | { state: 'crashed'; detail: { count: number } }
  | { state: 'disabled'; detail: DisabledReason };

/** Por qué el worker `mt` quedó deshabilitado (se rearma con `translator.resetWorker`). */
export type DisabledReason = { kind: 'exeMissing'; path: string } | { kind: 'tooManyCrashes'; count: number; windowS: number };

export interface WorkerInfo {
  status: WorkerStatus;
  pid: number | null;
  exe: string;
  exeFound: boolean;
  resourcesDir: string;
  models: { esEn: boolean; enEs: boolean };
}

export type SelectionError =
  | { kind: 'nothingSelected' }
  | { kind: 'elevatedTarget' }
  | { kind: 'timeout' }
  | { kind: 'clipboardBusy' }
  | { kind: 'internal'; detail: string };

export type SelectionPayload =
  | { kind: 'captured'; text: string; method: 'uia' | 'clipboard'; sourceProcess: string | null }
  | { kind: 'text'; text: string }
  | { kind: 'failed'; error: SelectionError };

export const TRANSLATOR_SHOWN = 'translator-shown';
export const TRANSLATOR_HIDDEN = 'translator-hidden';
export const TRANSLATOR_SELECTION_READY = 'translator-selection-ready';
export const TRANSLATOR_WORKER_STATUS = 'translator-worker-status';

export const translator = {
  nextGeneration: () => invoke<number>('translator_next_generation'),
  translate: (text: string, src: SourceLang, tgt: Lang, generation: number) =>
    invoke<TranslateResult>('translate', { text, src, tgt, generation }),
  cancel: () => invoke<void>('translate_cancel'),
  history: (n: number) => invoke<HistoryEntry[]>('translator_history', { n }),
  clearHistory: () => invoke<void>('translator_history_clear'),
  testEngine: (engine: EngineId) => invoke<EngineTest>('translator_test_engine', { engine }),
  workerStatus: () => invoke<WorkerInfo>('translator_worker_status'),
  /** «Reiniciar motor offline»: rearma el worker deshabilitado (circuit breaker / exe ausente). */
  resetWorker: () => invoke<WorkerInfo>('translator_worker_reset'),
  takeSelection: () => invoke<SelectionPayload | null>('translator_take_selection'),
};

export function onWorkerStatus(cb: (w: WorkerInfo) => void): Promise<UnlistenFn> {
  return listen<WorkerInfo>(TRANSLATOR_WORKER_STATUS, (e) => cb(e.payload));
}

export function onSettingsChanged(cb: (s: Settings) => void): Promise<UnlistenFn> {
  return listen<Settings>(SETTINGS_CHANGED, (e) => cb(e.payload));
}

// --- Convertidor (espejo de src-tauri/src/converter.rs y ac_convert) ---

export type ConvertState = 'queued' | 'running' | 'done' | 'failed' | 'skipped';

/** `FileReport` de ac_convert (camelCase). */
export interface ConvertReport {
  /** Códigos legibles por máquina: `ocrPageError:<n>`, `imagesSkipped:<n>`, `pdfPageError:<n>`… */
  warnings: string[];
  emptyOutput: boolean;
  imagesFound: number;
  pagesWithoutText: number[];
  /** Páginas PDF (base 1) cuyo texto sale de OCR. */
  ocrPages: number[];
  /** Imágenes o fotogramas reconocidos con OCR. */
  ocrImages: number;
  /** Imágenes embebidas omitidas por tamaño. */
  imagesSkipped: number;
}

/** `ConvertError` serializado (`{kind, detail}`). */
export type ConvertError =
  | { kind: 'unsupported'; detail: string }
  | { kind: 'tooLarge' }
  | { kind: 'corrupt'; detail: string }
  | { kind: 'limit'; detail: string }
  | { kind: 'encrypted' }
  | { kind: 'io'; detail: string }
  | { kind: 'cancelled' }
  | { kind: 'ocrUnavailable' };

/** Evento `converter-progress`. `index` identifica el archivo dentro del trabajo. */
export interface ConvertProgress {
  job: number;
  index: number;
  file: string;
  state: ConvertState;
  output: string | null;
  report: ConvertReport | null;
  error: ConvertError | null;
  reason: string | null;
  /** Motor que produjo la salida cuando `state === 'done'`. */
  engine: ConvertEngine | null;
}

/** Motor de conversión de un archivo: MarkItDown (servicio propio) u offline (convertidor de siempre). */
export type ConvertEngine = 'markitdown' | 'offline';

/** Configuración del servicio MarkItDown (`converter.markitdown` en los ajustes). */
export interface MarkItDownSettings {
  enabled: boolean;
  endpoint: string;
}

/** Errores del servicio MarkItDown (como los serializa el backend). */
export type MarkItDownError =
  | { code: 'invalidEndpoint' }
  | { code: 'unreachable' }
  | { code: 'rejected'; status: number }
  | { code: 'badResponse' }
  | { code: 'tooLarge' }
  | { code: 'uploadTooLarge' }
  | { code: 'readFile' }
  | { code: 'clientSetup' };

/** Resultado de «Probar conexión». */
export interface MarkItDownProbe {
  reachable: boolean;
  error: MarkItDownError | null;
}

/** Servicio MarkItDown local instalado por el MSI. */
export interface MarkItDownLocalStatus {
  installed: boolean;
  running: boolean;
  version: string | null;
}

export interface ConverterInfo {
  settings: Settings['converter'];
  extensions: string[];
  workerStatus: WorkerStatus;
  workerExeFound: boolean;
  ocrAvailable: boolean;
}

export interface ConvertStartOptions {
  recursive: boolean;
  overwrite: boolean;
  outputDir: string | null;
  naming: OutputNaming;
  /** OCR activo para este trabajo (ajuste de la ventana: solo true si el OCR está disponible). */
  ocrEnabled: boolean;
  /** OCR de imágenes embebidas (DOCX, PPTX, XLSX, ODS). Solo aplica si `ocrEnabled`. */
  ocrEmbeddedImages: boolean;
  /** MarkItDown activo para este trabajo (ajuste de la ventana). Sin endpoint o sin conexión, va offline. */
  markitdown: boolean;
}

export interface ConvertPreview {
  text: string;
  truncated: boolean;
  size: number;
}

/** Avisos de un trabajo: archivos o entradas que no entraron en la cola (evento converter-job-notice). */
export interface ConvertNotice {
  job: number;
  omittedFiles: number;
  omittedSkipped: number;
  entriesTruncated: boolean;
  /** Límites del backend (para el texto del aviso). */
  maxFiles: number;
  maxEntries: number;
}

export const CONVERTER_PROGRESS = 'converter-progress';
export const CONVERTER_JOB_DONE = 'converter-job-done';
export const CONVERTER_JOB_NOTICE = 'converter-job-notice';

/** Archivo de la lista de riesgo (supera el umbral de tamaño antes de convertir). */
export interface RiskFile {
  path: string;
  size: number;
}

/** Respuesta de `converter_start`: arranca o pide confirmar por archivos grandes. */
export type StartOutcome =
  | { status: 'started'; job: number }
  | {
      status: 'needsConfirmation';
      pending: number;
      token: string;
      files: RiskFile[];
      thresholdBytes: number;
      /** Salidas existentes que se reemplazarían (solo con Sobrescribir). */
      overwriteFiles: string[];
    };

export const converter = {
  state: () => invoke<ConverterInfo>('converter_state'),
  start: (paths: string[], options: ConvertStartOptions) =>
    invoke<StartOutcome>('converter_start', { paths, options }),
  /** `remove` = rutas de riesgo que se quitan de la cola; `[]` convierte todo. */
  startConfirmed: (pending: number, token: string, remove: string[]) =>
    invoke<number>('converter_start_confirmed', { pending, token, remove }),
  discardPending: (pending: number, token: string) =>
    invoke<void>('converter_discard_pending', { pending, token }),
  cancel: (job: number) => invoke<void>('converter_cancel', { job }),
  retry: (job: number, file: string) => invoke<number>('converter_retry', { job, file }),
  pickFiles: (title?: string, filterLabel?: string) =>
    invoke<string[] | null>('converter_pick_files', { title, filterLabel }),
  readOutput: (path: string) => invoke<ConvertPreview>('converter_read_output', { path }),
  openOutputDir: (path: string) => invoke<void>('converter_open_output_dir', { path }),
};

/** Pop-ups flotantes (Escora, ETC): chincheta para que no se oculten al perder el foco. */
export const popup = {
  setPinned: (pinned: boolean) => invoke<void>('popup_set_pinned', { pinned }),
  pinned: () => invoke<boolean>('popup_pinned'),
};

/** Servicio MarkItDown: comprobación de conexión (no guarda nada). */
export const markitdown = {
  probe: (endpoint: string) => invoke<MarkItDownProbe>('markitdown_probe', { endpoint }),
  localStatus: () => invoke<MarkItDownLocalStatus>('markitdown_local_status'),
};

export function onConvertProgress(cb: (p: ConvertProgress) => void): Promise<UnlistenFn> {
  return listen<ConvertProgress>(CONVERTER_PROGRESS, (e) => cb(e.payload));
}

export function onConvertJobDone(cb: (job: number) => void): Promise<UnlistenFn> {
  return listen<{ job: number }>(CONVERTER_JOB_DONE, (e) => cb(e.payload.job));
}

export function onConvertJobNotice(cb: (n: ConvertNotice) => void): Promise<UnlistenFn> {
  return listen<ConvertNotice>(CONVERTER_JOB_NOTICE, (e) => cb(e.payload));
}

// ---------------------------------------------------------------------------
// OCR de pantalla (fase 6). Espejo de los comandos `screen_*` del backend.
// Los campos viajan en camelCase; los argumentos de `invoke` se pasan tal cual
// (Tauri convierte camelCase de JS a snake_case de Rust).
// ---------------------------------------------------------------------------

/** Rectángulo en píxeles de la captura del monitor (no del CSS). */
export interface ScreenRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Respuesta de `screen_overlay_frame`: PNG en base64 de la captura de un monitor. */
export interface ScreenOverlayFrame {
  pngDataUrl: string;
  width: number;
  height: number;
  scale: number;
}

/** Respuesta de `screen_ocr_run`. */
export interface ScreenOcrResult {
  text: string;
  engine: 'paddle' | 'windows';
  /** Líneas tal como las devuelve el worker (`{text, bbox, confidence}`). */
  lines: unknown[];
}

/** Acción tras reconocer la selección. */
export type ScreenOcrAction = 'copy' | 'translate';

/** `ScreenOcrError` serializado (`{kind}`). */
export type ScreenOcrError =
  | { kind: 'noMonitors' }
  | { kind: 'capture'; detail: string }
  | { kind: 'ocrUnavailable' }
  | { kind: 'emptyResult' }
  | { kind: 'sessionExpired' }
  | { kind: 'invalidSelection' };

export function isScreenOcrError(e: unknown): e is ScreenOcrError {
  return typeof e === 'object' && e !== null && typeof (e as { kind?: unknown }).kind === 'string' && 'kind' in e
    && ['noMonitors', 'capture', 'ocrUnavailable', 'emptyResult', 'sessionExpired', 'invalidSelection'].includes(
      (e as { kind: string }).kind,
    );
}

export const screenOcr = {
  /** Fotograma de un monitor de la sesión. */
  overlayFrame: (session: string, monitor: number) =>
    invoke<ScreenOverlayFrame>('screen_overlay_frame', { session, monitor }),
  /** Reconoce la selección; el backend cierra los overlays y libera la captura al terminar. */
  run: (session: string, monitor: number, rect: ScreenRect, mode: ScreenOcrMode, action: ScreenOcrAction) =>
    invoke<ScreenOcrResult>('screen_ocr_run', { session, monitor, rect, mode, action }),
  /** Cancela la sesión (Esc): cierra overlays y libera la captura. */
  cancel: (session: string) => invoke<void>('screen_overlay_cancel', { session }),
  /** Latido: mantiene viva la sesión mientras el overlay está abierto. */
  touch: (session: string) => invoke<void>('screen_overlay_touch', { session }),
};
