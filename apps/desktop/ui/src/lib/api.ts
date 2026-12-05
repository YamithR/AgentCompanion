// Tipos y envoltorios de los comandos Tauri (espejo de ac_core::settings y src-tauri/src/commands.rs).
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export type UiLanguage = 'es' | 'en';
export type OnlineEngine = 'none' | 'deepl' | 'azure';
export type OutputNaming = 'stemThenFullName' | 'fullName';
export type ScreenOcrMode = 'fast' | 'accurate';
export type HotkeyAction = 'clipnotes' | 'translateSelection' | 'translator' | 'screenOcr';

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
    azureRegion: string;
    autoCopy: boolean;
    autoTranslate: boolean;
    historySize: number;
    protectedTerms: string[];
    windowWidth: number;
    windowHeight: number;
  };
  converter: {
    outputDir: string | null;
    ocrEnabled: boolean;
    ocrEmbeddedImages: boolean;
    recursive: boolean;
    overwrite: boolean;
    naming: OutputNaming;
  };
  screenOcr: { mode: ScreenOcrMode };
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
  | { kind: 'alreadyExists' }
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
  rename: (rel: string, newName: string, libGen?: number) =>
    invoke<Entry>('clipnotes_rename', { rel, newName, libGen }),
  remove: (rel: string, libGen?: number) => invoke<void>('clipnotes_delete', { rel, libGen }),
  openInExplorer: (rel: string) => invoke<void>('clipnotes_open_in_explorer', { rel }),
  setModal: (open: boolean) => invoke<void>('clipnotes_set_modal', { open }),
  openSettings: () => invoke<void>('clipnotes_open_settings'),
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
  showWindow: (label: 'clipnotes' | 'translator' | 'converter' | 'settings' | 'about', tab?: string) =>
    invoke<void>('show_window', { label, tab }),
  closeCurrentWindow: () => invoke<void>('close_current_window'),
};

// --- Traductor: claves de los motores online (solo en el Administrador de credenciales) ---

export type KeyedEngine = 'deepl' | 'azure';
export interface KeyStatus {
  deepl: boolean;
  azure: boolean;
}
export type SecretError =
  | { kind: 'noKeyForEngine' }
  | { kind: 'invalidKey' }
  | { kind: 'store'; detail: string };

export function isSecretError(e: unknown): e is SecretError {
  return typeof e === 'object' && e !== null && 'kind' in e;
}

export const translatorKeys = {
  status: () => invoke<KeyStatus>('translator_key_status'),
  set: (engine: KeyedEngine, key: string) => invoke<KeyStatus>('translator_set_key', { engine, key }),
  clear: (engine: KeyedEngine) => invoke<KeyStatus>('translator_clear_key', { engine }),
};

// --- Traductor (espejo de src-tauri/src/translator.rs y ac_translate) ---

export type Lang = 'es' | 'en';
export type SourceLang = 'auto' | Lang;
export type EngineId = 'offline' | 'deepl' | 'azure';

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
  /** Códigos de aviso (`placeholderLost:1`, `onlineFallback:deepl:timeout`…). */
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
  | 'auth'
  | 'offlineUnavailable'
  | 'workerDisabled'
  | 'worker'
  | 'serviceUnavailable'
  | 'badResponse'
  | 'noKey'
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
  testEngine: (engine: EngineId, region?: string) => invoke<EngineTest>('translator_test_engine', { engine, region }),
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
