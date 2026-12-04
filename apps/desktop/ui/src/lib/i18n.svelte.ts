// Catálogo de la UI web (es/en). El idioma sale de settings.general.uiLanguage y cambia en vivo
// al recibir el evento 'settings-changed'. El español es el idioma por defecto y la referencia:
// TypeScript obliga a que el inglés tenga exactamente las mismas claves.
import { api, onSettingsChanged, type AcceleratorError, type HotkeyAction, type HotkeyError, type SaveError, type UiLanguage } from './api';

const es = {
  'app.name': 'AgentCompanion',
  'common.close': 'Cerrar',
  'common.save': 'Guardar',
  'common.discard': 'Descartar',
  'common.browse': 'Examinar…',
  'common.clear': 'Quitar',
  'common.saved': 'Cambios guardados',
  'common.unsaved': 'Hay cambios sin guardar',
  'common.copied': 'Copiado al portapapeles',
  'common.notSet': 'Sin configurar',
  'common.comingSoon': 'Disponible en la próxima versión',
  'common.comingSoonDesc': 'Este módulo se está construyendo y llegará en una próxima actualización.',
  'common.loading': 'Cargando…',

  'module.clipnotes': 'ClipNotes',
  'module.translator': 'Traductor',
  'module.converter': 'Convertir a Markdown',
  'module.overlay': 'Extraer texto de pantalla',
  'clipnotes.root': 'Carpeta: {path}',
  'clipnotes.openSettings': 'Configurar ClipNotes',

  'settings.title': 'Configuración',
  'settings.tab.general': 'General',
  'settings.tab.hotkeys': 'Atajos',
  'settings.tab.clipnotes': 'ClipNotes',
  'settings.tab.translator': 'Traductor',
  'settings.tab.converter': 'Convertidor',
  'settings.tab.about': 'Acerca de',

  'settings.general.language': 'Idioma de la interfaz',
  'settings.general.languageDesc': 'Se aplica al instante a todas las ventanas y al menú de la bandeja.',
  'settings.general.autostart': 'Iniciar con Windows',
  'settings.general.autostartDesc': 'Arranca AgentCompanion en la bandeja al iniciar sesión.',
  'settings.general.dataFolder': 'Archivo de configuración',
  'settings.general.logs': 'Registros (logs)',
  'settings.general.openLogs': 'Abrir carpeta',

  'settings.hotkeys.intro': 'Haz clic en un atajo y pulsa la nueva combinación. Esc cancela; Supr lo desactiva.',
  'settings.hotkeys.clipnotes': 'Abrir ClipNotes',
  'settings.hotkeys.translateSelection': 'Traducir el texto seleccionado',
  'settings.hotkeys.translator': 'Abrir el traductor',
  'settings.hotkeys.screenOcr': 'Extraer texto de pantalla',
  'settings.hotkeys.press': 'Pulsa la combinación…',
  'settings.hotkeys.disabled': 'Desactivado',
  'settings.hotkeys.notRegistered': 'No registrado: {message}',
  'settings.hotkeys.startupFailures': 'Algunos atajos no se pudieron registrar al arrancar (posiblemente los usa otra aplicación).',
  'settings.hotkeys.duplicateLocal': 'Ya se usa para «{other}»',
  'settings.hotkeys.reset': 'Restaurar',

  'settings.clipnotes.root': 'Carpeta de snippets',
  'settings.clipnotes.rootDesc': 'Carpeta raíz cuyos archivos de texto se muestran en ClipNotes.',
  'settings.clipnotes.pick': 'Elegir la carpeta de snippets',
  'settings.clipnotes.strip': 'Ocultar extensiones',
  'settings.clipnotes.stripDesc': 'Muestra «saludo» en vez de «saludo.txt».',
  'settings.clipnotes.onTop': 'Siempre al frente',
  'settings.clipnotes.onTopDesc': 'La ventana de ClipNotes queda sobre las demás (se aplica sin reiniciar).',

  'settings.translator.source': 'Idioma de origen',
  'settings.translator.target': 'Idioma de destino',
  'settings.translator.auto': 'Detectar automáticamente',
  'settings.translator.engine': 'Motor online (opcional)',
  'settings.translator.engineDesc': 'Sin motor online se usa siempre la traducción local (offline).',
  'settings.translator.engine.none': 'Ninguno (solo offline)',
  'settings.translator.engine.deepl': 'DeepL API',
  'settings.translator.engine.azure': 'Azure Translator',
  'settings.translator.azureRegion': 'Región de Azure',
  'settings.translator.apiKey': 'Clave de API',
  'settings.translator.apiKeyDesc': 'Se guardará cifrada en el Administrador de credenciales de Windows (próxima versión).',
  'settings.translator.autoCopy': 'Copiar el resultado automáticamente',

  'settings.converter.outputDir': 'Carpeta de destino por defecto',
  'settings.converter.outputDirDesc': 'Si no se indica, el Markdown se guarda junto al archivo original.',
  'settings.converter.pick': 'Elegir la carpeta de destino',
  'settings.converter.ocr': 'OCR de páginas escaneadas',
  'settings.converter.ocrDesc': 'Reconoce el texto de las páginas sin capa de texto.',
  'settings.converter.ocrImages': 'OCR de imágenes incrustadas',
  'settings.converter.ocrImagesDesc': 'Extrae el texto de capturas pegadas en PDF, Word, PowerPoint y Excel.',
  'settings.converter.recursive': 'Incluir subcarpetas',
  'settings.converter.overwrite': 'Sobrescribir archivos existentes',
  'settings.converter.naming': 'Nombre de salida',
  'settings.converter.naming.stem': 'informe.md (informe.pdf.md si ya existe)',
  'settings.converter.naming.full': 'Siempre informe.pdf.md',

  'lang.es': 'Español',
  'lang.en': 'Inglés',

  'about.version': 'Versión {version}',
  'about.tagline': 'Herramientas de escritorio para la agencia marítima.',
  'about.licenses': 'Licencias de terceros',
  'about.licensesMissing': 'La carpeta de licencias no está disponible en esta instalación.',
  'about.diagnostics': 'Copiar diagnóstico',
  'about.diagnosticsDesc': 'Copia versión, sistema y registros recientes para enviarlos a soporte.',
  'about.openLogs': 'Abrir registros',
  'about.system': 'Sistema',

  'err.validation.folderNotFound': 'La carpeta no existe.',
  'err.validation.outOfRange': 'Valor fuera de rango.',
  'err.validation.required': 'Este campo es obligatorio.',
  'err.validation.invalidLanguage': 'Idioma no válido.',
  'err.validation.sameLanguages': 'El idioma de origen y el de destino son iguales.',
  'err.validation.notAbsolute': 'Indica una ruta completa.',
  'err.hotkey.invalid': 'Atajo inválido para «{action}»: {reason}',
  'err.hotkey.duplicate': '«{action}» y «{other}» usan el mismo atajo ({accelerator}).',
  'err.hotkey.conflict': 'No se pudo registrar {accelerator} para «{action}»: probablemente lo usa otra aplicación.',
  'err.io': 'No se pudo guardar la configuración: {message}',
  'err.accel.emptyToken': 'hay un elemento vacío',
  'err.accel.unknownKey': 'tecla desconocida «{token}»',
  'err.accel.missingKey': 'falta la tecla principal',
  'err.accel.multipleKeys': 'solo se admite una tecla principal',
  'err.accel.missingModifier': 'necesita Ctrl, Alt o Win',
  'err.accel.shiftOnly': 'Shift solo no basta',
  'err.accel.reserved': 'combinación reservada por Windows',
  'warn.hotkeyUnavailable': 'El atajo {accelerator} («{action}») no está disponible: {detail}',
  'warn.autostartFailed': 'No se pudo cambiar el inicio con Windows: {detail}',
  'warn.trayFailed': 'No se pudo actualizar el menú de la bandeja: {detail}',
};

export type MessageKey = keyof typeof es;

const en: Record<MessageKey, string> = {
  'app.name': 'AgentCompanion',
  'common.close': 'Close',
  'common.save': 'Save',
  'common.discard': 'Discard',
  'common.browse': 'Browse…',
  'common.clear': 'Clear',
  'common.saved': 'Changes saved',
  'common.unsaved': 'You have unsaved changes',
  'common.copied': 'Copied to clipboard',
  'common.notSet': 'Not set',
  'common.comingSoon': 'Available in the next version',
  'common.comingSoonDesc': 'This module is under construction and will ship in an upcoming update.',
  'common.loading': 'Loading…',

  'module.clipnotes': 'ClipNotes',
  'module.translator': 'Translator',
  'module.converter': 'Convert to Markdown',
  'module.overlay': 'Extract text from screen',
  'clipnotes.root': 'Folder: {path}',
  'clipnotes.openSettings': 'Configure ClipNotes',

  'settings.title': 'Settings',
  'settings.tab.general': 'General',
  'settings.tab.hotkeys': 'Shortcuts',
  'settings.tab.clipnotes': 'ClipNotes',
  'settings.tab.translator': 'Translator',
  'settings.tab.converter': 'Converter',
  'settings.tab.about': 'About',

  'settings.general.language': 'Interface language',
  'settings.general.languageDesc': 'Applied instantly to every window and to the tray menu.',
  'settings.general.autostart': 'Start with Windows',
  'settings.general.autostartDesc': 'Launch AgentCompanion in the tray when you sign in.',
  'settings.general.dataFolder': 'Settings file',
  'settings.general.logs': 'Logs',
  'settings.general.openLogs': 'Open folder',

  'settings.hotkeys.intro': 'Click a shortcut and press the new combination. Esc cancels; Del disables it.',
  'settings.hotkeys.clipnotes': 'Open ClipNotes',
  'settings.hotkeys.translateSelection': 'Translate selected text',
  'settings.hotkeys.translator': 'Open the translator',
  'settings.hotkeys.screenOcr': 'Extract text from screen',
  'settings.hotkeys.press': 'Press the combination…',
  'settings.hotkeys.disabled': 'Disabled',
  'settings.hotkeys.notRegistered': 'Not registered: {message}',
  'settings.hotkeys.startupFailures': 'Some shortcuts could not be registered at startup (another app may be using them).',
  'settings.hotkeys.duplicateLocal': 'Already used for “{other}”',
  'settings.hotkeys.reset': 'Reset',

  'settings.clipnotes.root': 'Snippets folder',
  'settings.clipnotes.rootDesc': 'Root folder whose text files are listed in ClipNotes.',
  'settings.clipnotes.pick': 'Choose the snippets folder',
  'settings.clipnotes.strip': 'Hide file extensions',
  'settings.clipnotes.stripDesc': 'Shows “greeting” instead of “greeting.txt”.',
  'settings.clipnotes.onTop': 'Always on top',
  'settings.clipnotes.onTopDesc': 'Keeps the ClipNotes window above others (applied without restarting).',

  'settings.translator.source': 'Source language',
  'settings.translator.target': 'Target language',
  'settings.translator.auto': 'Detect automatically',
  'settings.translator.engine': 'Online engine (optional)',
  'settings.translator.engineDesc': 'Without an online engine, local (offline) translation is always used.',
  'settings.translator.engine.none': 'None (offline only)',
  'settings.translator.engine.deepl': 'DeepL API',
  'settings.translator.engine.azure': 'Azure Translator',
  'settings.translator.azureRegion': 'Azure region',
  'settings.translator.apiKey': 'API key',
  'settings.translator.apiKeyDesc': 'Will be stored encrypted in Windows Credential Manager (next version).',
  'settings.translator.autoCopy': 'Copy the result automatically',

  'settings.converter.outputDir': 'Default output folder',
  'settings.converter.outputDirDesc': 'If empty, the Markdown is saved next to the original file.',
  'settings.converter.pick': 'Choose the output folder',
  'settings.converter.ocr': 'OCR for scanned pages',
  'settings.converter.ocrDesc': 'Recognizes text on pages without a text layer.',
  'settings.converter.ocrImages': 'OCR for embedded images',
  'settings.converter.ocrImagesDesc': 'Extracts text from screenshots pasted into PDF, Word, PowerPoint and Excel.',
  'settings.converter.recursive': 'Include subfolders',
  'settings.converter.overwrite': 'Overwrite existing files',
  'settings.converter.naming': 'Output name',
  'settings.converter.naming.stem': 'report.md (report.pdf.md if it exists)',
  'settings.converter.naming.full': 'Always report.pdf.md',

  'lang.es': 'Spanish',
  'lang.en': 'English',

  'about.version': 'Version {version}',
  'about.tagline': 'Desktop tools for the shipping agency.',
  'about.licenses': 'Third-party licenses',
  'about.licensesMissing': 'The licenses folder is not available in this installation.',
  'about.diagnostics': 'Copy diagnostics',
  'about.diagnosticsDesc': 'Copies version, system and recent logs to send to support.',
  'about.openLogs': 'Open logs',
  'about.system': 'System',

  'err.validation.folderNotFound': 'The folder does not exist.',
  'err.validation.outOfRange': 'Value out of range.',
  'err.validation.required': 'This field is required.',
  'err.validation.invalidLanguage': 'Invalid language.',
  'err.validation.sameLanguages': 'Source and target languages are the same.',
  'err.validation.notAbsolute': 'Enter a full path.',
  'err.hotkey.invalid': 'Invalid shortcut for “{action}”: {reason}',
  'err.hotkey.duplicate': '“{action}” and “{other}” use the same shortcut ({accelerator}).',
  'err.hotkey.conflict': 'Could not register {accelerator} for “{action}”: another app is probably using it.',
  'err.io': 'Could not save settings: {message}',
  'err.accel.emptyToken': 'there is an empty element',
  'err.accel.unknownKey': 'unknown key “{token}”',
  'err.accel.missingKey': 'the main key is missing',
  'err.accel.multipleKeys': 'only one main key is allowed',
  'err.accel.missingModifier': 'needs Ctrl, Alt or Win',
  'err.accel.shiftOnly': 'Shift alone is not enough',
  'err.accel.reserved': 'combination reserved by Windows',
  'warn.hotkeyUnavailable': 'Shortcut {accelerator} (“{action}”) is unavailable: {detail}',
  'warn.autostartFailed': 'Could not change start with Windows: {detail}',
  'warn.trayFailed': 'Could not update the tray menu: {detail}',
};

const catalogs: Record<UiLanguage, Record<MessageKey, string>> = { es, en };

class I18n {
  lang = $state<UiLanguage>('es');
}

export const i18n = new I18n();

/** Traduce `key` en el idioma actual, sustituyendo `{nombre}` por `vars.nombre`. Reactivo en Svelte. */
export function t(key: MessageKey, vars?: Record<string, string | number>): string {
  const text = catalogs[i18n.lang][key] ?? es[key] ?? key;
  if (!vars) return text;
  return text.replace(/\{(\w+)\}/g, (m, name: string) => (name in vars ? String(vars[name]) : m));
}

export function hotkeyActionLabel(a: HotkeyAction): string {
  return t(`settings.hotkeys.${a}` as MessageKey);
}

export function acceleratorErrorText(e: AcceleratorError): string {
  return t(`err.accel.${e.code}` as MessageKey, 'token' in e ? { token: e.token } : undefined);
}

export function hotkeyErrorText(e: HotkeyError): string {
  switch (e.kind) {
    case 'invalid':
      return t('err.hotkey.invalid', { action: hotkeyActionLabel(e.action), reason: acceleratorErrorText(e.error) });
    case 'duplicate':
      return t('err.hotkey.duplicate', {
        action: hotkeyActionLabel(e.action),
        other: hotkeyActionLabel(e.other),
        accelerator: e.accelerator,
      });
    case 'conflict':
      return t('err.hotkey.conflict', { action: hotkeyActionLabel(e.action), accelerator: e.accelerator });
  }
}

export function saveErrorText(e: SaveError): string {
  switch (e.kind) {
    case 'validation':
      return t(`err.validation.${e.error.code}` as MessageKey);
    case 'hotkey':
      return hotkeyErrorText(e.error);
    case 'io':
      return t('err.io', { message: e.message });
  }
}

/** Carga el idioma desde la configuración y escucha los cambios. Llamar una vez por ventana. */
export async function initI18n(): Promise<void> {
  document.documentElement.lang = i18n.lang;
  try {
    const s = await api.getSettings();
    i18n.lang = s.general.uiLanguage;
  } catch (e) {
    console.error('i18n: no se pudo leer la configuración', e);
  }
  document.documentElement.lang = i18n.lang;
  await onSettingsChanged((s) => {
    i18n.lang = s.general.uiLanguage;
    document.documentElement.lang = i18n.lang;
  });
}
