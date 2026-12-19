// Backend falso para capturas del README (temporal). Simula los comandos de Tauri con datos de ejemplo.
(function () {
  const now = Date.now();
  const callbacks = new Map();
  const listeners = new Map(); // event -> [callbackId]
  let nextId = 1;

  const settings = {
    schemaVersion: 3,
    general: { uiLanguage: 'es', autostart: true },
    hotkeys: { clipnotes: 'Ctrl+Alt+N', translateSelection: 'Ctrl+Alt+T', translator: 'Ctrl+Alt+Shift+T', screenOcr: 'Ctrl+Alt+O', converter: 'Ctrl+Alt+C', heel: 'Ctrl+Alt+H', etc: 'Ctrl+Alt+E' },
    clipnotes: { root: 'C:\\Users\\agente\\Documents\\Notas', stripExtensions: true, alwaysOnTop: true, windowWidth: 360, windowHeight: 450, extensions: ['txt', 'md'] },
    translator: { sourceLang: 'auto', targetLang: 'en', onlineEngine: 'gtx', autoCopy: false, autoTranslate: true, historySize: 50, windowWidth: 560, windowHeight: 440, protectedTerms: [] },
    converter: { outputDir: null, naming: 'stemThenFullName', recursive: false, overwrite: false, ocrEnabled: true, ocrEmbeddedImages: false, markitdown: { enabled: true, endpoint: '' } },
    screenOcr: { mode: 'fast' },
    marine: { etc: { stepMinutes: 10, deadTimeBaseHours: 1, intermediateStepDeduction: 1, unberthingHours: 4, underwaterInspectionHours: 6 }, heel: { defaultDistanceCm: 100, invertConvention: false } },
    tools: { clipnotes: true, translator: true, converter: true, screenOcr: true, heel: true, etc: true, installerSnapshot: null },
    legacyImported: true,
  };

  const entry = (name, kind, rel, size = 420) => ({ name, displayName: name.replace(/\.(txt|md)$/, ''), rel, kind, size, modifiedMs: now - 3600e3 });
  const listing = {
    rel: '',
    parent: null,
    breadcrumbs: [],
    entries: [
      entry('Plantillas', 'folder', 'Plantillas', 0),
      entry('Puertos', 'folder', 'Puertos', 0),
      entry('Notice of Readiness.txt', 'note', 'Notice of Readiness.txt'),
      entry('Saludo al capitán.md', 'note', 'Saludo al capitán.md'),
      entry('Documentos de arribo.txt', 'note', 'Documentos de arribo.txt'),
      entry('Contactos de agencia.txt', 'note', 'Contactos de agencia.txt'),
      entry('Statement of Facts - plantilla.md', 'note', 'Statement of Facts - plantilla.md'),
      entry('Pre-arrival checklist.txt', 'note', 'Pre-arrival checklist.txt'),
    ],
  };

  const num = (v, field) => {
    const s = String(v).trim().replace(/,/g, '.');
    if (!/^[\d\s.+\-*/()]+$/.test(s)) throw { code: 'invalidNumber', field };
    return Function('return (' + s + ')')();
  };

  async function invoke(cmd, args) {
    switch (cmd) {
      case 'get_settings': return JSON.parse(JSON.stringify(settings));
      case 'plugin:event|listen': {
        const arr = listeners.get(args.event) || [];
        arr.push(args.handler);
        listeners.set(args.event, arr);
        return nextId++;
      }
      case 'plugin:event|unlisten': return null;
      case 'get_hotkey_status': return [[], []];
      case 'get_app_info': return { name: 'AgentCompanion', version: '0.6.0', tauriVersion: '2', webviewVersion: '1', os: 'Windows', debug: false, settingsPath: 'C:\\Users\\agente\\AppData\\Roaming\\AgentCompanion\\settings.json', logsDir: 'C:\\Users\\agente\\AppData\\Local\\AgentCompanion\\logs', resourceDir: null, licensesDir: null };
      case 'translator_worker_status': return { status: { state: 'ready' }, pid: 1, exe: 'ac-worker.exe', exeFound: true, resourcesDir: '', models: { esEn: true, enEs: true } };
      case 'converter_state': return { settings: settings.converter, extensions: ['pdf', 'docx', 'pptx', 'xlsx', 'html', 'eml', 'msg', 'png', 'jpg'], workerStatus: { state: 'ready' }, workerExeFound: true, ocrAvailable: true };
      case 'markitdown_local_status': return { installed: true, running: true, version: '0.1.10' };
      case 'popup_pinned': return false;
      case 'marine_settings': return JSON.parse(JSON.stringify(settings.marine));
      case 'marine_heel': {
        const i = args.input;
        const p = num(i.port, 'port'), s = num(i.starboard, 'starboard'), L = num(i.distance, 'distance');
        const tan = (s - p) / L, rad = Math.atan(tan), deg = (rad * 180) / Math.PI, a = Math.abs(deg);
        return { angleDeg: deg, absDeg: a, side: a < 0.005 ? 'upright' : deg > 0 ? 'starboard' : 'port', tan, radians: rad, dmsDeg: Math.floor(a), dmsMinutes: (a - Math.floor(a)) * 60, levelDifferenceCm: Math.abs(s - p), slopeCmPerM: Math.abs(tan) * 100, minuendCm: s, subtrahendCm: p, distanceCm: L, portCm: p, starboardCm: s, clipped: a > 45 };
      }
      case 'marine_etc': {
        const i = args.input, P = args.params;
        const total = num(i.totalCargo, 'totalCargo'), loaded = num(i.loadedCargo, 'loadedCargo'), trim = num(i.trimmingCargo, 'trimmingCargo'), rate = num(i.loadingRate, 'loadingRate'), steps = num(i.stepsRemaining, 'stepsRemaining');
        const loading = (total - loaded) / rate, dead = (steps * P.stepMinutes) / 60 + P.deadTimeBaseHours, totalH = loading + dead;
        const before = total - trim, lb = (before - loaded) / rate, wait = Math.max(0, ((steps - P.intermediateStepDeduction) * P.stepMinutes) / 60), toInt = lb + wait;
        const nowS = Math.floor(new Date(2026, 11, 18, 14, 30).getTime() / 1000), inter = nowS + toInt * 3600;
        return { totalCargo: total, loadedCargo: loaded, trimmingCargo: trim, cargoBeforeIntermediate: before, loadingRate: rate, stepsRemaining: steps, loadingTimeH: loading, deadTimeH: dead, totalCompletionTimeH: totalH, loadingTimeBeforeIntermediateH: lb, intermediateWaitingTimeH: wait, timeToIntermediateH: toInt, nowEpoch: nowS, intermediateEpoch: inter, unberthingEpoch: inter + P.unberthingHours * 3600, underwaterInspectionEpoch: inter + P.underwaterInspectionHours * 3600, etcEpoch: nowS + totalH * 3600 };
      }
      case 'clipnotes_state': return { status: 'ready', root: settings.clipnotes.root, lastRel: '', generation: 1 };
      case 'clipnotes_list': return listing;
      case 'clipnotes_set_modal': return null;
      case 'clipnotes_search': {
        const hit = (e, matchedName, snippet) => ({ entry: e, matchedName, snippet });
        return {
          generation: args.generation,
          stale: false,
          result: {
            truncated: false,
            scannedFiles: 42,
            hits: [
              hit(entry('Práctico y remolcadores.txt', 'note', 'Puertos/Práctico y remolcadores.txt'), true, null),
              hit(entry('Notice of Readiness.txt', 'note', 'Notice of Readiness.txt'), false, '…tendered on arrival, subject to free pratique and pilot boarding…'),
              hit(entry('Saludo al capitán.md', 'note', 'Saludo al capitán.md'), false, '…el práctico subirá a bordo a las 05:30 en la boya de recalada…'),
              hit(entry('Pre-arrival checklist.txt', 'note', 'Pre-arrival checklist.txt'), false, '…confirmar ETA al práctico con 24 h de antelación…'),
            ],
          },
        };
      }
      case 'translator_history': return [];
      case 'translator_next_generation': return nextId++;
      case 'translate':
        return { text: 'The vessel is expected to berth tomorrow at 06:00 LT. Please confirm the availability of the pilot and two tugboats, and send the updated pre-arrival documents.', src: 'es', tgt: 'en', detected: 'es', engine: 'gtx', fellBackFrom: null, warnings: [], warningTexts: [], generation: args.generation, elapsedMs: 412 };
      default:
        return null;
    }
  }

  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: location.pathname.split('/').pop().replace('.html', '') }, currentWebview: { label: location.pathname.split('/').pop().replace('.html', '') } },
    transformCallback(cb) {
      const id = nextId++;
      callbacks.set(id, cb);
      return id;
    },
    unregisterCallback(id) {
      callbacks.delete(id);
    },
    invoke,
    convertFileSrc: (p) => p,
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };

  /** Emite un evento a los oyentes registrados por la página. */
  window.__shotEmit = function (event, payload) {
    for (const id of listeners.get(event) || []) {
      const cb = callbacks.get(id);
      if (cb) cb({ event, id: 0, payload });
    }
  };

  /** Rellena un campo como lo haría el usuario. */
  window.__shotType = function (el, value) {
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
  };
})();
