# Arquitectura

AgentCompanion es un workspace Cargo (edición 2024, resolver 3) con una app de bandeja Tauri 2 y procesos *worker* separados para todo el código nativo pesado (ML, PDF). Las decisiones de fondo están en [decisions.md](decisions.md).

## Crates y paquetes

| Ruta | Paquete | Rol |
|---|---|---|
| `crates/ac-core` | `ac-core` | Rutas de datos (`paths::AppPaths`), configuración (`settings::{Settings, SettingsStore, Hotkeys, UiLanguage, …}` en JSON camelCase con `schema_version`, `#[serde(default)]`, migraciones con backup), escritura atómica (`fsx::write_atomic`: tmp + rename), logging `tracing` con rotación y retención (`logging::{init, tail_recent, tail_matching}`; filtro por defecto `info,ort=warn,ort::load_dynamic=info`, ampliable con `AC_LOG`; `tail_recent(dir, 200, 40) -> DiagnosticsTail{desktop, worker}` ordena por fecha del nombre y mezcla los logs de workers por marca de tiempo), claves i18n (`i18n::{t, Key}`), importación de la config de ClipNotes (`legacy::import_clipnotes`). |
| `crates/ac-clipnotes` | `ac-clipnotes` | Biblioteca de notas (`Library`): listado por nivel solo con metadatos, lectura con detección de codificación (UTF-8/BOM, UTF-16 con BOM, Windows-1252) y escritura atómica que la conserva, `open_note`/`write_checked` con versión (detección de conflictos) y rechazo de decodificaciones con pérdida, búsqueda con límites y cancelación, CRUD confinado a la raíz canónica (renombrar con `MoveFileExW` sin reemplazo, eliminar a la Papelera con `trash`). Errores `ClipError` serializados `{kind, detail}`. |
| `apps/desktop/src-tauri` | `agentcompanion` | Proceso de bandeja: tray y menú, atajos globales, ventanas, captura de selección y de pantalla, gestor de workers. **No carga código ML nativo.** |
| `apps/desktop/ui` | (npm) | Frontend TypeScript + Vite + Svelte 5. |
| `apps/worker` | `ac-worker` | Binario sidecar con roles `ocr` y `mt`, y subcomandos `selftest` y `convert`. Aquí viven `ort`, `oar-ocr`, `pdfium-render`, `ct2rs`. |
| `xtask` | `xtask` | Automatización: `fetch`, `build-worker [--release]`, `selftest [--release]`, `notices`. El MSI se genera con `npm run tauri build` desde `apps/desktop/ui`. |

Crates previstas en fases posteriores: `ac-ocr` (trait `OcrEngine` → `OcrPage{lines, bbox, conf}`; `PaddleEngine`, `WinOcrEngine`), `ac-convert` (trait `DocConverter` → modelo `Doc{Heading|Para|List|Table|Image|PageBreak}` → normalizador determinista → Markdown), `ac-translate` (trait `TranslateEngine`; `Ct2Engine`, `DeepLEngine`, `AzureEngine`; `EngineChain` con timeout y *generation id*).

Las dependencias nativas (`ort`, `oar-ocr`, `pdfium-render`, `ct2rs`, `windows`) se fijan con `=` y quedan detrás de traits propios.

## Procesos

```
┌──────────────────────────────┐   JSONL stdin/stdout   ┌─────────────────────────────┐
│ agentcompanion.exe (bandeja) │ ─────────────────────▶ │ ac-worker --role ocr        │ pdfium.dll, onnxruntime.dll,
│  Tauri + WebView2            │ ◀───────────────────── │  (conversión + OCR)         │ models\ocr\
│  tray, hotkeys, ventanas,    │                        └─────────────────────────────┘
│  captura, gestor de workers  │   JSONL stdin/stdout   ┌─────────────────────────────┐
│                              │ ─────────────────────▶ │ ac-worker --role mt         │ CTranslate2 (ct2rs),
│                              │ ◀───────────────────── │  (traducción offline)       │ models\mt\{es-en,en-es}\
└──────────────────────────────┘                        └─────────────────────────────┘
```

Gestión de workers (bandeja):

- Lanzados con `CREATE_NO_WINDOW` dentro de un **Job Object** con `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: mueren con la bandeja.
- Un archivo a la vez por worker (pdfium no es thread-safe) y **timeout por archivo**.
- **Cancelar = matar el worker y relanzarlo.** Si se cae, se reinicia con backoff.
- Se cierran tras N minutos sin uso para liberar RAM (presupuesto en reposo de la bandeja: < 150 MB).
- Las imágenes viajan como **rutas a archivos temporales** en `%LOCALAPPDATA%\AgentCompanion\tmp`, nunca en base64.
- OCR y MT en procesos distintos: evita choques de hilos/OpenMP entre CTranslate2 y ONNX Runtime, y aísla fallos.

## Contrato del worker (`ac-worker`)

### Línea de comandos

```
ac-worker --role ocr|mt [--resources <dir>]   servidor JSONL en stdin/stdout
ac-worker selftest --resources <dir>          carga pdfium + ORT + modelos OCR + MT y sale con código 0/≠0
ac-worker convert <rutas…> -o <dir>           conversión por lotes / regresión (stub en fase 1)
```

**Resolución del directorio de recursos:** argumento `--resources`; si no se da, el directorio del ejecutable. Disposición instalada: DLL junto al exe y modelos en `<exe_dir>\models\`. En desarrollo se pasa `--resources vendor` (que contiene `bin\` y `models\`).

Las DLL se cargan **siempre por ruta absoluta** (`Pdfium::bind_to_library(<dir>\pdfium.dll)`, `ort::init_from(<dir>\onnxruntime.dll)` con la feature `load-dynamic`). Hay equipos con un `onnxruntime.dll` v1.0 en `System32`: nunca se confía en el orden de búsqueda de DLL.

### Protocolo JSONL

- Una petición o respuesta JSON por línea, UTF-8, terminada en `\n`.
- **Un único escritor** de stdout dentro del worker (canal → hilo escritor); los logs van a stderr/archivo, nunca a stdout.
- Petición: `{"id": <número|string>, "cmd": "<comando>", ...parámetros}`.
- Respuesta: `{"id": <mismo id>, "ok": true, ...resultado}` o `{"id": <mismo id>, "ok": false, "error": {"kind": "...", "message": "..."}}`.
- `ping`:
  ```json
  {"id":1,"cmd":"ping"}
  {"id":1,"ok":true,"pong":true,"version":"0.2.0"}
  ```
- Un `id` desconocido o una línea que no es JSON produce `ok:false`; el worker no termina por una petición inválida.
- EOF en stdin = salida ordenada.

## Rutas

### En tiempo de ejecución (usuario)

| Qué | Ruta | API |
|---|---|---|
| Configuración | `%APPDATA%\AgentCompanion\settings.json` | `AppPaths::settings_file()` |
| Logs | `%LOCALAPPDATA%\AgentCompanion\logs\` | `AppPaths::logs_dir()` |
| Historial | `%LOCALAPPDATA%\AgentCompanion\history\` | `AppPaths::history_dir()` |
| Caché | `%LOCALAPPDATA%\AgentCompanion\cache\` | `AppPaths::cache_dir()` |
| Temporales | `%LOCALAPPDATA%\AgentCompanion\tmp\` | `AppPaths::temp_dir()` |
| Claves online | Administrador de credenciales (`keyring`) | — |
| Config heredada | `%APPDATA%\clipnotes-windows\config.json` (solo lectura, 1er arranque) | `legacy::import_clipnotes` |

Nunca se escribe en la carpeta de instalación. Desinstalar conserva los datos del usuario.

### En desarrollo / build

| Qué | Ruta |
|---|---|
| Runtimes nativos | `vendor\bin\{pdfium.dll, onnxruntime.dll}` (+ DLL del VC++ runtime) |
| Modelos OCR | `vendor\models\ocr\` (PP-OCRv6 small det/rec ONNX, `ppocrv6_dict.txt`, orientación de página y de línea) |
| Modelos MT | `vendor\models\mt\{es-en, en-es}\` (CTranslate2) |
| Licencias de terceros | `vendor\licenses\` |
| Sidecar | `apps\desktop\src-tauri\binaries\ac-worker-x86_64-pc-windows-msvc.exe` (`cargo xtask build-worker [--release]`) |
| MSI | `target\release\bundle\msi\` |

`vendor\` y `binaries\` están en `.gitignore`; `cargo xtask fetch` los regenera con verificación SHA-256.

### Instalación (MSI por máquina)

| Origen | Destino en `C:\Program Files\AgentCompanion\` |
|---|---|
| `agentcompanion.exe`, `ac-worker.exe` (externalBin `binaries/ac-worker`) | raíz |
| `vendor/bin/*` | raíz (junto al exe) |
| `vendor/models/**` | `models\` |
| `vendor/licenses/**` (incluye `THIRD-PARTY-NOTICES.txt` y `MODELS-NOTICE.txt`, copiados por `cargo xtask notices` o por CI) | `licenses\` |
| WebView2 | instalador offline embebido (`webviewInstallMode: offlineInstaller`) |

## Ventanas

- Precreadas ocultas (aparición instantánea, fondo oscuro para evitar destello): Launcher/ClipNotes y popup del traductor.
- Creadas al abrir y destruidas al cerrar: Convertidor, Configuración, Acerca de, overlay de captura.
- **Los comandos Tauri que crean ventanas deben ser `async`** (`show_window`, `clipnotes_open_settings`): un comando síncrono que crea un WebView2 se bloquea en Windows (la ventana queda en `about:blank`).
- ClipNotes (`src-tauri/src/clipnotes.rs`, estado `ClipNotesState`): todo acceso a disco va en `spawn_blocking`; la biblioteca se reconstruye solo si cambian raíz/extensiones/ocultar extensiones, y lleva un número de generación que invalida operaciones pendientes tras un cambio de raíz (`libraryChanged`). Una raíz ausente se reintenta como mucho cada 15 s. La búsqueda usa *generation id* con cancelación. Mientras hay un diálogo modal abierto la ventana no se oculta al perder el foco. Los títulos nativos de ventana siguen el idioma de la UI.
- El proceso declara DPI awareness *per-monitor v2*; la captura trabaja en píxeles físicos.
