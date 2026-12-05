// Catálogo de la UI web (es/en). El idioma sale de settings.general.uiLanguage y cambia en vivo
// al recibir el evento 'settings-changed'. El español es el idioma por defecto y la referencia:
// TypeScript obliga a que el inglés tenga exactamente las mismas claves.
import {
  api,
  isClipError,
  onSettingsChanged,
  type AcceleratorError,
  type HotkeyAction,
  type HotkeyError,
  type SaveError,
  type SelectionError,
  type TranslateFailure,
  type UiLanguage,
  type WorkerInfo,
} from './api';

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
  'clipnotes.search': 'Buscar notas…',
  'clipnotes.clearSearch': 'Borrar la búsqueda (Esc)',
  'clipnotes.up': 'Subir un nivel (Retroceso)',
  'clipnotes.new': 'Nuevo',
  'clipnotes.newNote': 'Nueva nota',
  'clipnotes.newFolder': 'Nueva carpeta',
  'clipnotes.copied': 'Copiado',
  'clipnotes.empty': 'Esta carpeta está vacía.',
  'clipnotes.emptyHint': 'Crea una nota con Ctrl+N o con el botón +.',
  'clipnotes.noResults': 'Sin resultados para «{query}».',
  'clipnotes.results': '{count} resultados',
  'clipnotes.result1': '1 resultado',
  'clipnotes.truncated': 'Resultados truncados: afina la búsqueda.',
  'clipnotes.searching': 'Buscando…',
  'clipnotes.loading': 'Cargando…',
  'clipnotes.inRoot': 'Carpeta raíz',
  'clipnotes.onboardTitle': 'Elige tu carpeta de notas',
  'clipnotes.onboardDesc': 'ClipNotes muestra los archivos de texto de una carpeta. Un clic en una nota la copia al portapapeles.',
  'clipnotes.pickFolder': 'Elegir carpeta',
  'clipnotes.pickTitle': 'Elegir la carpeta de notas',
  'clipnotes.missingTitle': 'No se encuentra la carpeta',
  'clipnotes.missingDesc': 'La carpeta «{path}» no existe o no está disponible.',
  'clipnotes.retry': 'Reintentar',
  'clipnotes.menu.copy': 'Copiar',
  'clipnotes.menu.open': 'Abrir',
  'clipnotes.menu.edit': 'Editar',
  'clipnotes.menu.rename': 'Renombrar',
  'clipnotes.menu.reveal': 'Mostrar en el Explorador',
  'clipnotes.menu.delete': 'Eliminar (Papelera)',
  'clipnotes.dialog.rename': 'Renombrar «{name}»',
  'clipnotes.dialog.namePlaceholder': 'Nombre',
  'clipnotes.dialog.create': 'Crear',
  'clipnotes.dialog.renameOk': 'Renombrar',
  'clipnotes.dialog.cancel': 'Cancelar',
  'clipnotes.dialog.deleteTitle': '¿Enviar a la Papelera?',
  'clipnotes.dialog.deleteNote': 'La nota «{name}» se enviará a la Papelera de reciclaje.',
  'clipnotes.dialog.deleteFolder': 'La carpeta «{name}» y todo su contenido se enviarán a la Papelera de reciclaje.',
  'clipnotes.dialog.deleteOk': 'Enviar a la Papelera',
  'clipnotes.deleted': 'Enviado a la Papelera',
  'clipnotes.renamed': 'Renombrado',
  'clipnotes.created': 'Creado',
  'clipnotes.editor.title': 'Editando «{name}»',
  'clipnotes.editor.mono': 'Monoespaciada',
  'clipnotes.editor.saved': 'Guardado',
  'clipnotes.editor.discardTitle': '¿Descartar los cambios?',
  'clipnotes.editor.discardDesc': 'Los cambios en «{name}» no se han guardado.',
  'clipnotes.editor.keepEditing': 'Seguir editando',
  'clipnotes.editor.hint': 'Ctrl+S guarda · Esc cancela',
  'clipnotes.editor.readOnly': 'Solo lectura: la nota contiene bytes que no son texto válido en su codificación. Edítala con otro programa para no dañarla.',
  'clipnotes.editor.conflictDesc': 'Otro programa o una sincronización modificó «{name}» mientras la editabas. ¿Recargar la versión del disco (pierdes tus cambios) o sobrescribirla con la tuya?',
  'clipnotes.editor.reload': 'Recargar',
  'clipnotes.editor.overwrite': 'Sobrescribir',
  'clipnotes.preview.empty': '(nota vacía)',
  'clipnotes.preview.error': 'Sin vista previa: {reason}',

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
  'settings.clipnotes.extensions': 'Extensiones de notas',
  'settings.clipnotes.extensionsDesc': 'Separadas por comas (txt, md, json…). Vacío = todos los archivos.',
  'settings.clipnotes.extensionsInvalid': 'Extensión no válida: «{ext}». Usa letras, números, «_», «-» o «+» (máx. 16).',
  'settings.clipnotes.extensionsDefault': 'Valores por defecto',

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
  'settings.translator.apiKeyDesc': 'Se guarda cifrada en el Administrador de credenciales de Windows, nunca en el archivo de configuración.',
  'settings.translator.apiKey.placeholder': 'Pega aquí la clave',
  'settings.translator.apiKey.saved': 'Clave guardada',
  'settings.translator.apiKey.missing': 'Sin clave: se usará la traducción local',
  'settings.translator.apiKey.save': 'Guardar clave',
  'settings.translator.apiKey.remove': 'Borrar clave',
  'settings.translator.apiKey.done': 'Clave guardada en el Administrador de credenciales',
  'settings.translator.apiKey.removed': 'Clave borrada',
  'settings.translator.apiKey.err.invalidKey': 'La clave no es válida (vacía, demasiado larga o con caracteres de control).',
  'settings.translator.apiKey.err.noKeyForEngine': 'Este motor no usa clave.',
  'settings.translator.apiKey.err.store': 'No se pudo usar el Administrador de credenciales: {detail}',
  'settings.translator.terms': 'Términos protegidos',
  'settings.translator.termsDesc': 'Nunca se traducen (nombres de buques, códigos de puerto, marcas…). No distingue mayúsculas.',
  'settings.translator.terms.placeholder': 'Nuevo término',
  'settings.translator.terms.add': 'Añadir',
  'settings.translator.terms.remove': 'Quitar «{term}»',
  'settings.translator.terms.empty': 'Sin términos propios (se aplican igualmente las siglas marítimas incorporadas).',
  'settings.translator.terms.tooLong': 'Máximo {max} caracteres por término.',
  'settings.translator.terms.tooMany': 'Máximo {max} términos.',
  'settings.translator.autoCopy': 'Copiar el resultado automáticamente',
  'settings.translator.autoCopyDesc': 'Cada traducción terminada se copia al portapapeles.',
  'settings.translator.autoTranslate': 'Traducir al dejar de escribir',
  'settings.translator.autoTranslateDesc': 'Traduce sola tras una pausa breve; si no, use Ctrl+Enter.',
  'settings.translator.historySize': 'Tamaño del historial',
  'settings.translator.historySizeDesc': 'Traducciones recientes que se guardan (0 = no guardar; máx. 1000).',
  'settings.translator.keys': 'Claves de los motores online',
  'settings.translator.key.deepl': 'Clave de DeepL',
  'settings.translator.key.azure': 'Clave de Azure Translator',
  'settings.translator.key.test': 'Probar',
  'settings.translator.test.running': 'Probando…',
  'settings.translator.test.ok': 'Funciona ({ms} ms): «{sample}»',
  'settings.translator.test.failed': 'La prueba falló: {reason}',
  'settings.translator.termsLines': 'Uno por línea. Nunca se traducen (nombres de buques, códigos de puerto, marcas…). No distingue mayúsculas; las siglas marítimas incorporadas se aplican igualmente.',
  'settings.translator.terms.count': '{n} términos',
  'settings.translator.worker': 'Motor offline',
  'settings.translator.workerDesc': 'Traducción local (OPUS-MT) en un proceso aparte que se cierra solo tras 5 min sin uso.',
  'settings.translator.worker.test': 'Probar motor offline',

  'translator.from': 'Idioma de origen',
  'translator.to': 'Idioma de destino',
  'translator.auto': 'Detectar',
  'translator.swap': 'Intercambiar idiomas y textos',
  'translator.detected': 'Detectado: {lang}',
  'translator.detectedDir': 'Detectado: {from} → {to}',
  'translator.history.truncated': 'recortado',
  'translator.history.truncatedNotice':
    'Esta entrada del historial se guardó recortada (máx. {max} caracteres): el texto de origen y la traducción están incompletos. Pulsa Traducir para traducir de nuevo lo restaurado.',
  'translator.worker.reset': 'Reiniciar motor offline',
  'translator.worker.resetDone': 'Motor offline rearmado; se iniciará en la próxima traducción.',
  'translator.worker.disabled.exeMissing': 'Motor offline: desactivado (no se encontró el worker)',
  'translator.worker.disabled.tooManyCrashes': 'Motor offline: desactivado tras {count} caídas en {s} s',
  'translator.placeholder': 'Escribe o pega el texto… (Ctrl+Enter para traducir)',
  'translator.outputPlaceholder': 'La traducción aparecerá aquí.',
  'translator.translate': 'Traducir',
  'translator.translating': 'Traduciendo…',
  'translator.cancel': 'Cancelar',
  'translator.copy': 'Copiar',
  'translator.copied': 'Copiado',
  'translator.autoCopied': 'Copiado automáticamente',
  'translator.clear': 'Limpiar',
  'translator.chars': '{n} / {max}',
  'translator.elapsed': '{ms} ms',
  'translator.engine.offline': 'Offline',
  'translator.engine.deepl': 'DeepL',
  'translator.engine.azure': 'Azure',
  'translator.fallback': 'respaldo offline',
  'translator.fallbackTitle': '{engine} falló ({reason}); se usó el traductor sin conexión.',
  'translator.retry': 'Reintentar',
  'translator.history': 'Historial',
  'translator.history.empty': 'Sin traducciones recientes.',
  'translator.history.clear': 'Borrar historial',
  'translator.history.disabled': 'El historial está desactivado (Configuración › Traductor).',
  'translator.history.restore': 'Clic para restaurar',
  'translator.settings': 'Configurar el traductor',
  'translator.err.cancelled': 'Traducción cancelada.',
  'translator.err.offline': 'Sin conexión a internet.',
  'translator.err.timeout': 'Tiempo de espera agotado.',
  'translator.err.rateLimited': 'Límite de peticiones alcanzado; espera un momento.',
  'translator.err.rateLimitedIn': 'Límite de peticiones alcanzado; reintenta en {s} s.',
  'translator.err.quota': 'Cuota del servicio agotada.',
  'translator.err.auth': 'Clave de API inválida o sin permisos.',
  'translator.err.offlineUnavailable': 'El motor offline no está disponible (falta el worker o el modelo).',
  'translator.err.workerDisabled':
    'El motor offline se desactivó (falló varias veces seguidas o no se encontró el worker). Pulsa «Reiniciar motor offline» para volver a intentarlo.',
  'translator.err.worker': 'El worker de traducción falló. Reintenta: se reinicia solo.',
  'translator.err.serviceUnavailable': 'El servicio online no está disponible.',
  'translator.err.badResponse': 'El motor devolvió una respuesta inválida.',
  'translator.err.noKey': 'No hay clave guardada para este motor.',
  'translator.err.tooLong': 'El texto es demasiado largo (máx. {max} caracteres).',
  'translator.err.internal': 'Error interno del traductor.',
  'translator.sel.nothingSelected': 'No hay texto seleccionado en la ventana activa.',
  'translator.sel.elevatedTarget': 'La ventana activa se ejecuta como administrador: no se puede leer su selección.',
  'translator.sel.clipboardBusy': 'El portapapeles está ocupado por otro programa; inténtalo de nuevo.',
  'translator.sel.timeout': 'La aplicación activa no respondió a tiempo.',
  'translator.sel.internal': 'No se pudo capturar la selección: {detail}',
  'translator.worker.stopped': 'Motor offline: en reposo',
  'translator.worker.starting': 'Motor offline: iniciando…',
  'translator.worker.ready': 'Motor offline: listo',
  'translator.worker.crashed': 'Motor offline: se cayó ({count}); se reinicia en la próxima traducción',
  'translator.worker.exeMissing': 'No se encuentra el worker: {exe}',
  'translator.worker.modelsMissing': 'Faltan modelos: {pairs}',
  'about.worker': 'Traductor offline',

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
  'err.validation.invalidExtension': 'Hay una extensión de notas no válida.',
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
  'err.clip.notFound': 'El elemento ya no existe.',
  'err.clip.outsideRoot': 'La ruta queda fuera de la carpeta de notas.',
  'err.clip.alreadyExists': 'Ya existe un elemento con ese nombre.',
  'err.clip.invalidName': 'Nombre no válido: {reason}.',
  'err.clip.tooLarge': 'El archivo es demasiado grande (máx. 2 MB).',
  'err.clip.locked': 'El archivo está abierto en otro programa. Ciérralo e inténtalo de nuevo.',
  'err.clip.conflict': 'La nota cambió en disco desde que la abriste.',
  'err.clip.lossy': 'La nota contiene caracteres que no se pueden leer correctamente; guardarla los alteraría.',
  'err.clip.libraryChanged': 'La carpeta de notas cambió mientras tanto. Vuelve a abrir el elemento.',
  'err.clip.io': 'Error de disco: {detail}',
  'err.clip.noLibrary': 'No hay una carpeta de notas disponible.',
  'err.clip.clipboard': 'No se pudo copiar al portapapeles: {detail}',
  'err.clip.internal': 'Error interno: {detail}',
  'err.clip.name.empty': 'el nombre está vacío',
  'err.clip.name.dotName': 'no puede ser «.» ni «..»',
  'err.clip.name.tooLong': 'es demasiado largo (máx. 200 caracteres)',
  'err.clip.name.trailingDotOrSpace': 'no puede terminar en punto ni en espacio',
  'err.clip.name.forbiddenChar': 'contiene caracteres no permitidos (\\ / : * ? " < > |)',
  'err.clip.name.reserved': 'es un nombre reservado de Windows (CON, PRN, AUX, NUL, COM1…)',
  'err.clip.name.hidden': 'no puede empezar por «.» ni por «~$»',
  'err.clip.name.nul': 'contiene un carácter nulo',
  'err.clip.name.alternateDataStream': 'no puede contener «:»',
  'err.clip.name.root': 'no se puede aplicar a la carpeta raíz',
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
  'clipnotes.search': 'Search notes…',
  'clipnotes.clearSearch': 'Clear search (Esc)',
  'clipnotes.up': 'Up one level (Backspace)',
  'clipnotes.new': 'New',
  'clipnotes.newNote': 'New note',
  'clipnotes.newFolder': 'New folder',
  'clipnotes.copied': 'Copied',
  'clipnotes.empty': 'This folder is empty.',
  'clipnotes.emptyHint': 'Create a note with Ctrl+N or the + button.',
  'clipnotes.noResults': 'No results for “{query}”.',
  'clipnotes.results': '{count} results',
  'clipnotes.result1': '1 result',
  'clipnotes.truncated': 'Results truncated: refine your search.',
  'clipnotes.searching': 'Searching…',
  'clipnotes.loading': 'Loading…',
  'clipnotes.inRoot': 'Root folder',
  'clipnotes.onboardTitle': 'Choose your notes folder',
  'clipnotes.onboardDesc': 'ClipNotes lists the text files in a folder. Clicking a note copies it to the clipboard.',
  'clipnotes.pickFolder': 'Choose folder',
  'clipnotes.pickTitle': 'Choose the notes folder',
  'clipnotes.missingTitle': 'Folder not found',
  'clipnotes.missingDesc': 'The folder “{path}” does not exist or is not available.',
  'clipnotes.retry': 'Retry',
  'clipnotes.menu.copy': 'Copy',
  'clipnotes.menu.open': 'Open',
  'clipnotes.menu.edit': 'Edit',
  'clipnotes.menu.rename': 'Rename',
  'clipnotes.menu.reveal': 'Show in Explorer',
  'clipnotes.menu.delete': 'Delete (Recycle Bin)',
  'clipnotes.dialog.rename': 'Rename “{name}”',
  'clipnotes.dialog.namePlaceholder': 'Name',
  'clipnotes.dialog.create': 'Create',
  'clipnotes.dialog.renameOk': 'Rename',
  'clipnotes.dialog.cancel': 'Cancel',
  'clipnotes.dialog.deleteTitle': 'Move to the Recycle Bin?',
  'clipnotes.dialog.deleteNote': 'The note “{name}” will be moved to the Recycle Bin.',
  'clipnotes.dialog.deleteFolder': 'The folder “{name}” and everything in it will be moved to the Recycle Bin.',
  'clipnotes.dialog.deleteOk': 'Move to Recycle Bin',
  'clipnotes.deleted': 'Moved to the Recycle Bin',
  'clipnotes.renamed': 'Renamed',
  'clipnotes.created': 'Created',
  'clipnotes.editor.title': 'Editing “{name}”',
  'clipnotes.editor.mono': 'Monospace',
  'clipnotes.editor.saved': 'Saved',
  'clipnotes.editor.discardTitle': 'Discard changes?',
  'clipnotes.editor.discardDesc': 'Your changes to “{name}” have not been saved.',
  'clipnotes.editor.keepEditing': 'Keep editing',
  'clipnotes.editor.hint': 'Ctrl+S saves · Esc cancels',
  'clipnotes.editor.readOnly': 'Read-only: the note contains bytes that are not valid text in its encoding. Edit it with another program to avoid damaging it.',
  'clipnotes.editor.conflictDesc': 'Another program or a sync client modified “{name}” while you were editing it. Reload the version on disk (your changes are lost) or overwrite it with yours?',
  'clipnotes.editor.reload': 'Reload',
  'clipnotes.editor.overwrite': 'Overwrite',
  'clipnotes.preview.empty': '(empty note)',
  'clipnotes.preview.error': 'No preview: {reason}',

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
  'settings.clipnotes.extensions': 'Note extensions',
  'settings.clipnotes.extensionsDesc': 'Comma separated (txt, md, json…). Empty = all files.',
  'settings.clipnotes.extensionsInvalid': 'Invalid extension: “{ext}”. Use letters, digits, “_”, “-” or “+” (max. 16).',
  'settings.clipnotes.extensionsDefault': 'Defaults',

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
  'settings.translator.apiKeyDesc': 'Stored encrypted in Windows Credential Manager, never in the settings file.',
  'settings.translator.apiKey.placeholder': 'Paste the key here',
  'settings.translator.apiKey.saved': 'Key saved',
  'settings.translator.apiKey.missing': 'No key: local translation will be used',
  'settings.translator.apiKey.save': 'Save key',
  'settings.translator.apiKey.remove': 'Delete key',
  'settings.translator.apiKey.done': 'Key saved in Credential Manager',
  'settings.translator.apiKey.removed': 'Key deleted',
  'settings.translator.apiKey.err.invalidKey': 'The key is not valid (empty, too long or with control characters).',
  'settings.translator.apiKey.err.noKeyForEngine': 'This engine does not use a key.',
  'settings.translator.apiKey.err.store': 'Could not use Credential Manager: {detail}',
  'settings.translator.terms': 'Protected terms',
  'settings.translator.termsDesc': 'Never translated (vessel names, port codes, brands…). Case-insensitive.',
  'settings.translator.terms.placeholder': 'New term',
  'settings.translator.terms.add': 'Add',
  'settings.translator.terms.remove': 'Remove “{term}”',
  'settings.translator.terms.empty': 'No custom terms (built-in maritime acronyms still apply).',
  'settings.translator.terms.tooLong': 'At most {max} characters per term.',
  'settings.translator.terms.tooMany': 'At most {max} terms.',
  'settings.translator.autoCopy': 'Copy the result automatically',
  'settings.translator.autoCopyDesc': 'Each finished translation is copied to the clipboard.',
  'settings.translator.autoTranslate': 'Translate when you stop typing',
  'settings.translator.autoTranslateDesc': 'Translates by itself after a short pause; otherwise use Ctrl+Enter.',
  'settings.translator.historySize': 'History size',
  'settings.translator.historySizeDesc': 'Recent translations to keep (0 = do not keep; max. 1000).',
  'settings.translator.keys': 'Online engine keys',
  'settings.translator.key.deepl': 'DeepL key',
  'settings.translator.key.azure': 'Azure Translator key',
  'settings.translator.key.test': 'Test',
  'settings.translator.test.running': 'Testing…',
  'settings.translator.test.ok': 'Works ({ms} ms): “{sample}”',
  'settings.translator.test.failed': 'The test failed: {reason}',
  'settings.translator.termsLines': 'One per line. Never translated (vessel names, port codes, brands…). Case-insensitive; the built-in maritime acronyms still apply.',
  'settings.translator.terms.count': '{n} terms',
  'settings.translator.worker': 'Offline engine',
  'settings.translator.workerDesc': 'Local translation (OPUS-MT) in a separate process that closes itself after 5 min idle.',
  'settings.translator.worker.test': 'Test offline engine',

  'translator.from': 'Source language',
  'translator.to': 'Target language',
  'translator.auto': 'Detect',
  'translator.swap': 'Swap languages and texts',
  'translator.detected': 'Detected: {lang}',
  'translator.detectedDir': 'Detected: {from} → {to}',
  'translator.history.truncated': 'truncated',
  'translator.history.truncatedNotice':
    'This history entry was saved truncated (max. {max} characters): the source text and the translation are incomplete. Press Translate to translate the restored text again.',
  'translator.worker.reset': 'Restart offline engine',
  'translator.worker.resetDone': 'Offline engine re-armed; it will start on the next translation.',
  'translator.worker.disabled.exeMissing': 'Offline engine: disabled (worker not found)',
  'translator.worker.disabled.tooManyCrashes': 'Offline engine: disabled after {count} crashes in {s} s',
  'translator.placeholder': 'Type or paste text… (Ctrl+Enter to translate)',
  'translator.outputPlaceholder': 'The translation will appear here.',
  'translator.translate': 'Translate',
  'translator.translating': 'Translating…',
  'translator.cancel': 'Cancel',
  'translator.copy': 'Copy',
  'translator.copied': 'Copied',
  'translator.autoCopied': 'Copied automatically',
  'translator.clear': 'Clear',
  'translator.chars': '{n} / {max}',
  'translator.elapsed': '{ms} ms',
  'translator.engine.offline': 'Offline',
  'translator.engine.deepl': 'DeepL',
  'translator.engine.azure': 'Azure',
  'translator.fallback': 'offline fallback',
  'translator.fallbackTitle': '{engine} failed ({reason}); the offline translator was used.',
  'translator.retry': 'Retry',
  'translator.history': 'History',
  'translator.history.empty': 'No recent translations.',
  'translator.history.clear': 'Clear history',
  'translator.history.disabled': 'History is turned off (Settings › Translator).',
  'translator.history.restore': 'Click to restore',
  'translator.settings': 'Translator settings',
  'translator.err.cancelled': 'Translation cancelled.',
  'translator.err.offline': 'No internet connection.',
  'translator.err.timeout': 'The request timed out.',
  'translator.err.rateLimited': 'Rate limit reached; wait a moment.',
  'translator.err.rateLimitedIn': 'Rate limit reached; retry in {s} s.',
  'translator.err.quota': 'Service quota exhausted.',
  'translator.err.auth': 'Invalid API key or missing permissions.',
  'translator.err.offlineUnavailable': 'The offline engine is not available (worker or model missing).',
  'translator.err.workerDisabled':
    'The offline engine was disabled (it failed several times in a row or the worker was not found). Press “Restart offline engine” to try again.',
  'translator.err.worker': 'The translation worker failed. Retry: it restarts by itself.',
  'translator.err.serviceUnavailable': 'The online service is not available.',
  'translator.err.badResponse': 'The engine returned an invalid response.',
  'translator.err.noKey': 'There is no saved key for this engine.',
  'translator.err.tooLong': 'The text is too long (max. {max} characters).',
  'translator.err.internal': 'Internal translator error.',
  'translator.sel.nothingSelected': 'There is no selected text in the active window.',
  'translator.sel.elevatedTarget': 'The active window runs as administrator: its selection cannot be read.',
  'translator.sel.clipboardBusy': 'The clipboard is busy in another program; try again.',
  'translator.sel.timeout': 'The active application did not respond in time.',
  'translator.sel.internal': 'Could not capture the selection: {detail}',
  'translator.worker.stopped': 'Offline engine: idle',
  'translator.worker.starting': 'Offline engine: starting…',
  'translator.worker.ready': 'Offline engine: ready',
  'translator.worker.crashed': 'Offline engine: crashed ({count}); restarts on the next translation',
  'translator.worker.exeMissing': 'Worker not found: {exe}',
  'translator.worker.modelsMissing': 'Missing models: {pairs}',
  'about.worker': 'Offline translator',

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
  'err.validation.invalidExtension': 'One of the note extensions is invalid.',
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
  'err.clip.notFound': 'The item no longer exists.',
  'err.clip.outsideRoot': 'The path is outside the notes folder.',
  'err.clip.alreadyExists': 'An item with that name already exists.',
  'err.clip.invalidName': 'Invalid name: {reason}.',
  'err.clip.tooLarge': 'The file is too large (max. 2 MB).',
  'err.clip.locked': 'The file is open in another program. Close it and try again.',
  'err.clip.conflict': 'The note changed on disk since you opened it.',
  'err.clip.lossy': 'The note contains characters that cannot be read correctly; saving it would alter them.',
  'err.clip.libraryChanged': 'The notes folder changed in the meantime. Open the item again.',
  'err.clip.io': 'Disk error: {detail}',
  'err.clip.noLibrary': 'No notes folder is available.',
  'err.clip.clipboard': 'Could not copy to the clipboard: {detail}',
  'err.clip.internal': 'Internal error: {detail}',
  'err.clip.name.empty': 'the name is empty',
  'err.clip.name.dotName': 'it cannot be “.” or “..”',
  'err.clip.name.tooLong': 'it is too long (max. 200 characters)',
  'err.clip.name.trailingDotOrSpace': 'it cannot end with a dot or a space',
  'err.clip.name.forbiddenChar': 'it contains characters that are not allowed (\\ / : * ? " < > |)',
  'err.clip.name.reserved': 'it is a reserved Windows name (CON, PRN, AUX, NUL, COM1…)',
  'err.clip.name.hidden': 'it cannot start with “.” or “~$”',
  'err.clip.name.nul': 'it contains a null character',
  'err.clip.name.alternateDataStream': 'it cannot contain “:”',
  'err.clip.name.root': 'it cannot be applied to the root folder',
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

/** Mensaje traducido de un error de ClipNotes (`{kind, detail}`) o de cualquier otro error. */
export function clipErrorText(e: unknown): string {
  if (!isClipError(e)) return String(e);
  switch (e.kind) {
    case 'invalidName':
      return t('err.clip.invalidName', { reason: t(`err.clip.name.${e.detail}` as MessageKey) });
    case 'io':
    case 'clipboard':
    case 'internal':
      return t(`err.clip.${e.kind}`, { detail: e.detail });
    default:
      return t(`err.clip.${e.kind}` as MessageKey);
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

/** Mensaje de un error de traducción clasificado (banner con «Reintentar»). */
export function translateFailureText(f: TranslateFailure, maxChars = 20000): string {
  if (f.kind === 'rateLimited' && f.retryAfterS != null) return t('translator.err.rateLimitedIn', { s: f.retryAfterS });
  if (f.kind === 'tooLong') return t('translator.err.tooLong', { max: maxChars });
  return t(`translator.err.${f.kind}` as MessageKey);
}

/** Mensaje de un fallo al capturar la selección. */
export function selectionErrorText(e: SelectionError): string {
  if (e.kind === 'internal') return t('translator.sel.internal', { detail: e.detail });
  return t(`translator.sel.${e.kind}` as MessageKey);
}

/** Línea de estado del worker `mt` (y avisos de exe/modelos ausentes). */
export function workerStatusText(w: WorkerInfo): string {
  const st = w.status;
  let line: string;
  switch (st.state) {
    case 'crashed':
      line = t('translator.worker.crashed', { count: st.detail.count });
      break;
    case 'disabled':
      // Motivo legible por máquina (nunca el texto técnico en español del backend).
      line =
        st.detail.kind === 'tooManyCrashes'
          ? t('translator.worker.disabled.tooManyCrashes', { count: st.detail.count, s: st.detail.windowS })
          : t('translator.worker.disabled.exeMissing');
      break;
    default:
      line = t(`translator.worker.${st.state}` as MessageKey);
  }
  const extra: string[] = [];
  if (!w.exeFound) extra.push(t('translator.worker.exeMissing', { exe: w.exe }));
  const missing = [w.models.esEn ? null : 'es→en', w.models.enEs ? null : 'en→es'].filter(Boolean);
  if (missing.length) extra.push(t('translator.worker.modelsMissing', { pairs: missing.join(', ') }));
  return extra.length ? `${line} · ${extra.join(' · ')}` : line;
}
