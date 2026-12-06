# Arquitectura

AgentCompanion es un workspace Cargo (edición 2024, resolver 3) con una app de bandeja Tauri 2 y procesos *worker* separados para todo el código nativo pesado (ML, PDF). Las decisiones de fondo están en [decisions.md](decisions.md).

## Crates y paquetes

| Ruta | Paquete | Rol |
|---|---|---|
| `crates/ac-core` | `ac-core` | Rutas de datos (`paths::AppPaths`), configuración (`settings::{Settings, SettingsStore, Hotkeys, UiLanguage, …}` en JSON camelCase con `schema_version`, `#[serde(default)]`, migraciones con backup), escritura atómica (`fsx::write_atomic`: tmp + rename), logging `tracing` con rotación y retención (`logging::{init, tail_recent, tail_matching}`; filtro por defecto `info,ort=warn,ort::load_dynamic=info`, ampliable con `AC_LOG`; `tail_recent(dir, 200, 40) -> DiagnosticsTail{desktop, worker}` ordena por fecha del nombre y mezcla los logs de workers por marca de tiempo), claves i18n (`i18n::{t, Key}`), importación de la config de ClipNotes (`legacy::import_clipnotes`). |
| `crates/ac-clipnotes` | `ac-clipnotes` | Biblioteca de notas (`Library`): listado por nivel solo con metadatos, lectura con detección de codificación (UTF-8/BOM, UTF-16 con BOM, Windows-1252) y escritura atómica que la conserva, `open_note`/`write_checked` con versión (detección de conflictos) y rechazo de decodificaciones con pérdida, búsqueda con límites y cancelación, CRUD confinado a la raíz canónica (renombrar con `MoveFileExW` sin reemplazo, eliminar a la Papelera con `trash`). Errores `ClipError` serializados `{kind, detail}`. |
| `crates/ac-translate` | `ac-translate` | Traductor: trait `TranslateEngine`; motor en línea por defecto `GtxEngine` (`online/gtx.rs`: POST form al endpoint `translate_a/single` de Google, sin claves, timeout total de 6 s, trozos de ≤1500 caracteres); `DeepLEngine` y `AzureEngine` se conservan compilados pero no se usan desde la app; `MockEngine` para pruebas; `EngineChain` (timeout de extremo a extremo, caída al offline, enfriamiento de 60 s tras 429/403, *generation id*, `retire()`); `TermProtector` (marcadores `<n>`); `segment` (segmentación que conserva la estructura byte a byte); `history` (JSONL local); claves en Credential Manager (`keyring-core`); avisos `warnings` (i18n es/en). |
| `crates/ac-convert` | `ac-convert` | Convertidor sin red ni OCR: `convert_file(path, &ConvertOptions, cancel)` → `ConvertedFile{markdown, report}`. Lectores por formato (`formats/`: TXT, CSV, JSON, XML, HTML/HTM, DOCX, PPTX, XLSX/XLS/ODS, PDF con capa de texto, EML, MSG) → modelo `Doc` (`model.rs`) → `render_markdown` (normalizador determinista, `markdown.rs`). `PdfTextSource` (trait): el PDF lo aporta el llamante (la app, vía el worker `ocr`). `Limits` (tamaños, ZIP, XML, HTML, hojas) y `output_name` (nombres de salida sin colisión, con nombres reservados de Windows). Detalle en ADR-014 y ADR-015. |
| `crates/ac-workerhost` | `ac-workerhost` | `WorkerHandle`: supervisa un `ac-worker` (arranque perezoso, Job Object, `request_until` / `request_with_timeout`, `Aborted` vs `Cancelled`, circuito de fallos con `reset`, cierre por inactividad). |
| `crates/ac-selection` | `ac-selection` | Captura del texto seleccionado (`capture_selection`: UI Automation y, si falla, portapapeles con restauración) y `foreground_window_rect` para colocar la ventana. |
| `apps/desktop/src-tauri` | `agentcompanion` | Proceso de bandeja: tray y menú, atajos globales, ventanas, captura de selección y de pantalla, gestor de workers. **No carga código ML nativo.** |
| `apps/desktop/ui` | (npm) | Frontend TypeScript + Vite + Svelte 5. |
| `apps/worker` | `ac-worker` | Binario sidecar con roles `ocr` y `mt`, y subcomandos `selftest` y `convert`. Aquí viven `ort`, `oar-ocr`, `pdfium-render`, `ct2rs`. |
| `xtask` | `xtask` | Automatización: `fetch`, `build-worker [--release]`, `selftest [--release]`, `notices`. El MSI se genera con `npm run tauri build` desde `apps/desktop/ui`. |



Crates previstas en fases posteriores: `ac-ocr` (trait `OcrEngine` → `OcrPage{lines, bbox, conf}`; `PaddleEngine`, `WinOcrEngine`). El OCR del Convertidor (fase 5) se conectará a `ac-convert` por el mismo punto de extensión que `PdfTextSource`, sin cambiar el modelo `Doc`.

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
  {"id":1,"ok":true,"pong":true,"version":"0.3.1"}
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

## Traductor (fase 3)

**Flujo de una traducción** (`apps/desktop/src-tauri/src/translator.rs` → `ac-translate`):

1. La UI envía `translate` con un número de generación que asigna el backend (`translator_next_generation`, monótono también entre reconstrucciones de la cadena).
2. `EngineChain` segmenta el texto (`segment`), protege los términos (`TermProtector`, marcadores `<n>`) y prueba el motor online `gtx` (por defecto, salvo *Usar solo offline*). El presupuesto es de 6 s por ronda de peticiones (hasta 3 peticiones concurrentes, tope 20 s); cada petición tiene timeout de extremo a extremo.
3. Si gtx falla, expira, recibe 429/403/5xx o una respuesta mal formada, cae al motor offline con un aviso tipado (tras 429 o 403 omite gtx durante 60 s); si la petición queda obsoleta (otra generación más nueva), se cancela y su resultado nunca se entrega.
4. El motor offline (`OfflineEngine` en `offline.rs`) envía `translate_batch` al worker `mt` en trozos de 512 segmentos, con 90 s por petición y un reintento si otra petición lo abortó. Los errores del worker se mapean a tipos (`engine:` / `worker:` / `disabled:`) para que la UI muestre un mensaje concreto y el botón de reintentar o de reiniciar el motor.
5. Los términos perdidos por el motor se reinsertan por posición y se avisan (`placeholderLost:<N>`); los avisos llevan solo códigos, nunca texto del usuario.

**Cadena y configuración.** La cadena se reconstruye al cambiar términos o el ajuste *Usar solo offline*. La última reconstrucción gana: la cadena anterior se retira (`EngineChain::retire`, las peticiones en vuelo se cancelan y las nuevas se rechazan sin llamar a ningún motor online). No hay claves ni configuración de API: al arrancar, `translator::purge_legacy_keys()` borra las claves antiguas de DeepL/Azure del Credential Manager. Migración de ajustes 1→2: `onlineEngine` pasa a `gtx` una vez (se escribe `settings.json.v1.bak`) y se muestra un aviso único.

**Precarga y ventana.** Al mostrar la ventana se precarga el par de modelos por defecto. El tamaño se guarda con debounce de 600 ms. La posición se calcula cerca del cursor o de la ventana de origen (función pura con pruebas).

**Captura de la selección** (`translator_take_selection`, atajo `Ctrl+Alt+T`): `ac-selection::capture_selection` se ejecuta antes de mostrar ninguna ventana nuestra. Prueba UI Automation y, si no basta, usa el portapapeles con restauración. Las pulsaciones mientras hay una captura se ignoran, y también durante 600 ms después (`CAPTURE_COOLDOWN`), para que una segunda pulsación no capture nuestra propia ventana.

**Estado del worker.** `ac-workerhost::WorkerHandle` arranca el worker de forma perezosa, lo mete en un Job Object (muere con la bandeja) y lo supervisa. Si acumula fallos en una ventana de tiempo, el circuito se abre (`WorkerStatus::Disabled` con `DisabledReason::{ExeMissing, TooManyCrashes}`) y solo se rearma por acción explícita del usuario (`translator_worker_reset`). El estado se envía a la UI como evento. Al salir de la aplicación se pide `shutdown` al worker con un límite de 3 s (`translator.rs`); el worker espera 2 s antes de matarlo y, si la bandeja muere antes, el Job Object lo termina igualmente.

**Protocolo `mt`** (además de `ping`, que devuelve `mt_models` con `installed` y `loaded` por par):

```json
{"id":2,"cmd":"mt_load","src":"es","tgt":"en"}
{"id":3,"cmd":"translate_batch","src":"es","tgt":"en","segments":["..."]}
```

## Convertidor (fase 4)

**Flujo de una conversión** (`apps/desktop/src-tauri/src/converter.rs` → `ac-convert`):

1. La ventana del Convertidor (persistente: cerrarla u `Esc` la oculta y conserva la cola) envía `converter_start` con rutas absolutas y opciones (`recursive`, `overwrite`, carpeta de salida, `naming`). `resolve_plan` valida las rutas, `expand` recorre carpetas sin seguir enlaces simbólicos ni junctions (subcarpetas solo con `recursive`) y se comprueba la carpeta de salida (`check_output_dir`: existe o se crea, y se puede escribir). La respuesta es el id del trabajo, al instante.
2. La cola corre en un hilo de bloqueo. Por archivo: se comprueba que siga siendo archivo regular (`convert_one` re-verifica enlaces y ausencias justo antes de convertir), se elige el nombre de salida (`output_name`) bajo un mutex de sesión que reserva rutas, se convierte y se escribe con `fsx::write_atomic`. Sin `overwrite` nunca se reemplaza un archivo existente.
3. Eventos: `converter-progress` por archivo (`queued|running|done|failed|skipped`, con código de error o motivo), `converter-job-notice` si se omitieron archivos o entradas por límite, y `converter-job-done` al final.
4. Cancelación (`converter_cancel`): se comprueba entre archivos y, dentro de `convert_file`, entre unidades de trabajo (hojas, diapositivas, páginas, entradas ZIP). La extracción de texto de un PDF en el worker se cancela mediante un `CancellationToken` por trabajo (`request_until`) y, como respaldo, tiene un tope de 120 s (`request_with_timeout`).
5. Reintento (`converter_retry`): crea un trabajo nuevo con las opciones del trabajo original; la fila fallida queda visible.

**Aviso y confirmación (0.3.1).** `converter_start` es asíncrono y devuelve `StartOutcome`: `started` con el trabajo, o `needsConfirmation` con `pending`, `token`, la lista `files` de archivos mayores de `RISK_FILE_BYTES` (70 MiB, en MiB para la UI) y `overwriteFiles` con las salidas que se reemplazarían. Los pendientes se guardan en memoria, como mucho `MAX_PENDING_STARTS` (16), y se consumen una sola vez con su token. `converter_start_confirmed(pending, token, remove[])` arranca la cola quitando las rutas indicadas, y `converter_discard_pending` descarta el inicio. ODS y XLS quedan exentos del aviso de tamaño (`exempt_from_size_warning`).

**Atajo global** (`Ctrl+Alt+C`, `HotkeyAction::Converter`): `lib.rs` llama a `windows::show(app, WindowKind::Converter)`, el mismo camino que el elemento de la bandeja. Se registra con el mismo mecanismo que el resto de atajos (rollback si hay conflicto).

**Escritura de salidas.** Sin `overwrite`, cada salida se publica con `fsx::write_new` (enlace duro que falla si el destino existe; respaldo con `create_new`), así que no puede reemplazarse entre la comprobación y la escritura. Con `overwrite` se usa `fsx::write_atomic`.

**Fuente de PDF** (`WorkerPdfSource`): implementa `ac_convert::PdfTextSource`. Pide `pdf_text` al worker `ocr` una vez por archivo (todas las páginas) y lo cachea. Si el worker no está disponible o falla, ese archivo falla con `Io("pdf-worker: …")`, que la UI muestra como «motor de PDF no disponible». Solo hay texto nativo: las páginas sin texto se informan (`pagesWithoutText`) y no se rasterizan todavía (OCR en la fase 5).

**Seguridad y límites de la app.** 5 000 archivos por trabajo, 100 000 entradas de directorio, profundidad 32, 10 000 rutas por petición, 2 000 filas de omitidos (con recuento), salida de vista previa de 256 KiB. `converter_read_output` y `converter_open_output_dir` solo sirven rutas de salidas producidas en la sesión. Detalle en ADR-015.

**Configuración.** `settings.converter` (`ConverterSettings`): `outputDir`, `recursive`, `overwrite`, `naming` (`stemThenFullName` por defecto). `ocrEnabled` y `ocrEmbeddedImages` existen pero están en `false` y deshabilitados en la UI hasta la fase 5.

**Worker.** `ac-worker convert <rutas…> -o <dir>` es la misma conversión desde línea de comandos, sin la cola de la app.
