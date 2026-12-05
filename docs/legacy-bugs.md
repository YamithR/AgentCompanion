# Fallos de los proyectos originales que el port NO debe reintroducir

Los tres proyectos de origen están clonados en la raíz del repositorio (ignorados por git) solo como referencia de comportamiento. Esta lista sale del análisis del plan; las referencias de línea son de las copias locales en el momento del análisis. Cada fallo indica la regla que debe cumplir AgentCompanion y dónde se prueba (ver [testing.md](testing.md)).

## ClipNotes-Windows (Electron) — estado: funciona

| # | Fallo | Referencia | Regla en AgentCompanion | Prueba | Estado (0.1.1) |
|---|---|---|---|---|---|
| CN-1 | Al listar, lee el **contenido** de todos los archivos (`readFileSync`) dentro de un único `try`; un archivo bloqueado o ilegible lanza y **corta la lista entera** (el `catch {}` vacío oculta el error). | `ClipNotes-Windows/main.js:180-199` (`getFiles`) | Listado por nivel **solo con metadatos**; el contenido se lee al copiar/buscar. Un error por archivo se registra y se omite ese archivo, nunca la lista. | Unitaria (`ac-clipnotes`): archivo bloqueado en la carpeta. | **Corregido.** `Library::list` usa solo `read_dir` + metadatos; verificado en vivo con un archivo bloqueado en exclusiva (se lista; al copiar/editar da "bloqueado"). |
| CN-2 | "Volver" puede **salir de la carpeta raíz** configurada. | `ClipNotes-Windows/renderer/app.js:128-133` | Navegación confinada a la raíz con `canonicalize` (cubre `..`, junctions, enlaces simbólicos). En la raíz, "Volver" está deshabilitado. | Unitaria: confinamiento. | **Corregido.** Rutas con `..`, absolutas, UNC o junctions hacia fuera → `outsideRoot` (pruebas de `ac-clipnotes`); "Volver"/`Retroceso` deshabilitados en la raíz (verificado en vivo). |
| CN-3 | "Siempre al frente" no se aplica hasta reiniciar. | — | Los cambios de configuración de ventana se aplican en caliente. | Manual. | **Corregido en código** (`save_settings` → `apply_clipnotes_always_on_top`); falta verificación manual en la app instalada. |
| CN-4 | Si falla el registro del atajo global, el atajo **se pierde** (ni el nuevo ni el anterior quedan activos). | — | Registrar el nuevo **antes** de soltar el anterior; si falla, revertir y mostrar el conflicto. | Unitaria (parser) + manual. | **Corregido** (fase 1, `hotkeys.rs` con rollback y pruebas). El atajo importado de la config antigua se valida y, si no es válido, se usa `Ctrl+Alt+N`. Falta verificación manual de conflicto real. |
| CN-5 | Escribe la configuración en disco **en cada evento de resize**. | — | Escritura atómica (`fsx::write_atomic`) con **debounce**. | Unitaria (`ac-core`). | **Corregido.** El tamaño solo se observa al ocultar/cerrar y se escribe una vez (debounce 600 ms) si cambió; verificado en vivo (redimensionar no escribe; ocultar escribe una vez). Pruebas en `apps/desktop/src-tauri/src/clipnotes.rs`. |

## MarkItDown-UI (Electron + Python) — estado: inconsistente

| # | Fallo | Referencia | Regla en AgentCompanion | Prueba |
|---|---|---|---|---|
| MD-1 | Solo hace OCR si el PDF **entero** tiene ≤ 100 caracteres de texto: un PDF mixto (páginas nativas + escaneadas) **no se OCRiza**. | `MarkItDown-UI/backend/markitdown_ui/server.py:202-204` | Clasificación **por página**: OCR cuando la cobertura de texto de esa página está bajo el umbral. | Corpus: "PDF mixto". |
| MD-2 | Nunca OCRiza las **imágenes embebidas** en PDF/DOCX/PPTX. | `server.py` | Toda imagen embebida ≥ tamaño mínimo pasa por OCR, en todos los formatos (PDF, `word/media`, `ppt/media`, `xl/media`). | Corpus: DOCX con capturas, PPTX, XLSX con imagen. |
| MD-3 | BMP, TIFF y WEBP fallan antes de llegar al OCR. | `server.py` | Imágenes sueltas: JPG, PNG, BMP, TIFF **multipágina**, WEBP, GIF. | Corpus: TIFF multipágina, BMP, WEBP. |
| MD-4 | El motor de OCR **cambia según la plataforma** (Tesseract *fast* en Windows, EasyOCR en Linux) e incluso **en medio de un lote**. | `server.py` | Un único motor configurado (PaddleEngine con PP-OCRv6 Small) para todo el lote; el respaldo Windows OCR solo se usa de forma explícita y queda reflejado en el informe. | Unitaria + informe por archivo. |
| MD-5 | Escribe en stdout **sin lock** desde varios hilos y **corrompe el protocolo JSONL**. | `server.py` (`_emit_log` y respuestas) | **Un único escritor** de stdout en el worker (canal → hilo escritor); logs a stderr/archivo. | Unitaria del protocolo: respuestas concurrentes no se entrelazan. |
| MD-6 | Los nombres de salida **chocan** entre sí (p. ej. `informe.pdf` e `informe.docx` → `informe.md`, o mismos nombres en subcarpetas). | `server.py` | Nombres sin colisión (`informe.pdf.md` si hace falta); sobrescribir solo de forma explícita. | Corpus: "nombres duplicados". |
| MD-7 | Escribe **temporales junto al PDF original**. | `server.py` | Temporales solo en `%LOCALAPPDATA%\AgentCompanion\tmp`; nunca se escribe junto al original salvo la salida pedida. | Unitaria. |
| MD-8 | (Licencia) Usa PyMuPDF (`fitz`), que es **AGPL-3.0**. | `server.py:200` | pdfium (BSD); `deny.toml` prohíbe `mupdf*`. | `cargo deny check`. |

## NeoTraductorGenomeShell (GNOME + port Electron en `windows/`) — estado: falla intermitente

| # | Fallo | Referencia | Regla en AgentCompanion | Prueba |
|---|---|---|---|---|
| NT-1 | La **respuesta** HTTP (`res`) no tiene manejador `'error'`: un corte durante el cuerpo lanza una excepción **no capturada** en el proceso principal. | `NeoTraductorGenomeShell/windows/utils/translator.js:15-25` | Todo error de red/cuerpo se convierte en un error clasificado (sin conexión, timeout, 429/cuota, parseo); nunca un panic/excepción sin capturar. | Unitaria (`EngineChain` con mocks). |
| NT-2 | El **timeout se cancela al llegar los headers** (`clearTimeout` en el callback de respuesta): si el cuerpo no llega, la app queda colgada en "Traduciendo…". | `translator.js:20` | Timeout de **extremo a extremo** (petición + cuerpo completo), ~4 s por petición online (los textos largos son varios lotes: el presupuesto escala con ellos, con tope de 20 s); al expirar, caída al motor offline. | Unitaria: motor mock que envía headers y no cuerpo. |
| NT-3 | **Carrera** con Ctrl+Enter: varias traducciones en vuelo y una respuesta vieja pisa a la nueva. | — | *Generation id*: cada petición lleva un número; las respuestas obsoletas se descartan. | Unitaria: respuesta obsoleta descartada. |
| NT-4 | No impide abrir una **segunda instancia**. | — | `tauri-plugin-single-instance` registrado **primero**; la segunda instancia enfoca la existente. | Manual. |
| NT-5 | Usa por **GET** el endpoint **no oficial `gtx`** de Google: errores 429, captcha y "URL demasiado larga" con textos grandes. | `translator.js` | Motores online oficiales (DeepL / Azure Translator) con claves en Credential Manager; offline por defecto. `gtx` solo en v1.1, opt-in, por POST y con backoff. | — |

## Plan (repositorio)

| # | Fallo | Regla |
|---|---|---|
| RP-1 | La línea `*.gitignore` en `.gitignore` ignoraba el propio archivo. | Corregido en la fase 1; `.gitignore` versionado. |
