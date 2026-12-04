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
    historySize: number;
    protectedTerms: string[];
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
  showWindow: (label: 'clipnotes' | 'translator' | 'converter' | 'settings' | 'about') =>
    invoke<void>('show_window', { label }),
  closeCurrentWindow: () => invoke<void>('close_current_window'),
};

export function onSettingsChanged(cb: (s: Settings) => void): Promise<UnlistenFn> {
  return listen<Settings>(SETTINGS_CHANGED, (e) => cb(e.payload));
}
