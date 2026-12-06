# Estrategia de pruebas

Cuatro niveles: pruebas unitarias (CI), corpus dorado de conversión (CI + tolerancia fuera de CI), matrices manuales (captura de selección, multimonitor) y checklist del MSI en VM limpia.

## 1. Unitarias e integración — `cargo test --workspace`

Corren en CI (`windows-latest`) en cada push y PR, junto con `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` y `cargo deny check`.

| Área | Qué se prueba |
|---|---|
| `ac-core` | Rutas bajo raíces temporales (`AppPaths::with_roots`); settings: valores por defecto, `#[serde(default)]` con campos desconocidos/ausentes, **migraciones con backup** entre `schema_version`; `fsx::write_atomic` (tmp + rename, no deja archivos a medias); importación de la config de ClipNotes (`path`, `strip`, `shortcut-key`); i18n: toda `Key` tiene texto en es y en. |
| Atajos | Parser/validador de atajos (`Ctrl+Alt+N`, combinaciones inválidas, choques con atajos de navegador/Explorer). |
| ClipNotes | **Confinamiento a la raíz** (`canonicalize`, `..`, enlaces simbólicos/junctions, rutas UNC); listado por nivel solo con metadatos y un archivo bloqueado **no** corta la lista; "Volver" no sale de la raíz; búsqueda con límites de tamaño/tiempo; CRUD a la papelera. |
| Traductor | `EngineChain` con motores *mock*: timeout → caída a offline; respuesta obsoleta descartada por *generation id*; errores clasificados (sin conexión, timeout, 429/cuota, parseo); segmentación por oraciones conservando saltos de línea; términos protegidos (IMO, B/L, UN/LOCODE, ETA/ETB/NOR/SOF). |
| Convertidor (`ac-convert`, 28 unitarias y 38 de integración en `tests/convert.rs`) | Normalizador determinista y escape de Markdown; tablas con cabecera, pipes y barras invertidas; un test por formato con archivos generados en memoria (DOCX, PPTX, XLSX con fechas y errores, ODS, CSV con delimitador detectado, JSON con orden y números originales, XML, HTML con profundidad y estilos, EML, MSG con HTML o solo RTF); PDF con `PdfTextSource` falso (páginas sin texto); límites (tamaño, ZIP, bytes descomprimidos, XML, hoja con área enorme, 100 000 filas vacías, sin medir tiempo); nombres de salida sin colisión y nombres reservados de Windows (`nul.docx`). |
| Convertidor (app, `converter.rs`) | Validación de rutas y expansión (enlaces y junctions no seguidos, límites de archivos y de entradas, omitidos acotados); preflight de la carpeta de salida sin dejar restos; reserva de nombres de salida; reintento; `parse_pages` del worker `pdf_text`. |
| Worker | Protocolo JSONL: `ping` → `{"ok":true,"pong":true,"version":..}`; línea inválida → `ok:false` sin terminar; respuestas concurrentes no se entrelazan (un único escritor); EOF → salida limpia. |

Las pruebas que necesitan DLL/modelos (`vendor/`) se marcan `#[ignore]` o se activan solo si existe el directorio de recursos, para que `cargo test` funcione en un checkout sin `cargo xtask fetch`. En CI se ejecuta `cargo xtask fetch` antes, así que también pueden correr allí con `--include-ignored` cuando estén listas.

## 2. Corpus dorado (regresión de conversión)

> Estado: la carpeta `tests/corpus` todavía no está en el repositorio. Esta sección describe el procedimiento previsto; la verificación manual actual está en la sección 6.

```
tests/corpus/<caso>.<ext>      documento de entrada
tests/corpus/<caso>.<ext>.md   salida esperada (LF, UTF-8)
```

Ejecución:

```powershell
cargo xtask build-worker --release
ac-worker convert tests/corpus -o out
# diff out/ contra tests/corpus/*.md
```

Casos mínimos:

- PDF mixto (páginas con texto + páginas escaneadas) → OCR **solo** en las páginas sin texto.
- PDF escaneado con sello.
- DOCX con capturas pegadas (imágenes embebidas → OCR).
- PPTX con imágenes.
- XLSX con imagen.
- TIFF multipágina; además BMP y WEBP (fallaban en MarkItDown-UI).
- `.msg` (cuerpo + lista de adjuntos) y `.eml`.
- Nombres de archivo duplicados en carpetas distintas → sin colisión de salida.

**Criterio de comparación:**

- **En CI**: igualdad **exacta de bytes**. El runner es siempre el mismo tipo de máquina y los modelos e hilos están fijados.
- **Fuera de CI** (otras CPU): el texto que proviene de OCR se compara con **tolerancia de CER** (*Character Error Rate*) porque AVX2 y AVX-512 producen diferencias numéricas mínimas en ORT. Umbral inicial: CER ≤ 1 % por página respecto al dorado; el texto nativo (no OCR) sigue exigiendo igualdad exacta. El informe por archivo (`páginas OCR`, `imágenes OCR`, `warnings`, `vacío`) debe coincidir exactamente.
- Actualizar dorados es un cambio explícito y revisado (nunca automático en CI).

**Benchmark de modelos (fase 5):** 30–50 páginas reales (BL, facturas, SOF, faxes con sellos) con transcripción manual; comparar CER de PP-OCRv6 Small, PP-OCRv6 Medium y Windows OCR antes de congelar modelos. Este conjunto puede contener datos sensibles y **no** se versiona.

## 3. Matriz manual — captura del texto seleccionado (`Ctrl+Alt+T`)

Flujo esperado: espera a que se suelten los modificadores → UI Automation `TextPattern.GetSelection` (≤ 300 ms) → si falla, guardar portapapeles + Ctrl+C + esperar `GetClipboardSequenceNumber` + restaurar (excluido del historial Win+V).

| Aplicación | Selección simple | Multilínea | Sin selección | Portapapeles previo intacto | Método usado (UIA / Ctrl+C) | Notas |
|---|---|---|---|---|---|---|
| Bloc de notas (Notepad) | | | | | | |
| Microsoft Word | | | | | | |
| Microsoft Edge | | | | | | |
| Google Chrome | | | | | | |
| App Electron (p. ej. VS Code, Teams) | | | | | | |
| Ventana **elevada** (p. ej. Notepad como administrador) | — | — | — | | | Debe mostrar un mensaje claro: no se puede leer una ventana elevada desde un proceso sin elevar. |

Verificar también: el portapapeles restaurado conserva texto, HTML, RTF e imagen; no aparece la copia en el historial Win+V; pulsar el atajo rápidamente dos veces no produce carreras (respuesta obsoleta descartada).

## 4. Manual con `npm run tauri dev`

- Atajos y popups; conflicto de atajo → se mantiene el anterior y se muestra el error.
- ClipNotes: búsqueda, edición inline, "Siempre al frente" se aplica sin reiniciar.
- Captura multimonitor con escalas de DPI distintas (100 % + 150 %), región que cruza monitores.
- Desconectar la red: el traductor sigue funcionando offline y nunca queda colgado en "Traduciendo…".
- Segunda instancia → enfoca la existente.
- RAM en reposo < 150 MB (Administrador de tareas, workers cerrados).

## 5. Checklist del MSI en VM limpia

VM: Windows 10 IoT/Enterprise **LTSC 21H2**, **sin WebView2, sin Office, sin internet** (adaptador desconectado), sin VC++ redistribuible, con un `onnxruntime.dll` antiguo copiado en `System32` para reproducir el conflicto.

- [ ] El MSI instala por máquina en `C:\Program Files\AgentCompanion\` sin pedir red (WebView2 offline incluido).
- [ ] La carpeta contiene `agentcompanion.exe`, `ac-worker.exe`, `pdfium.dll`, `onnxruntime.dll`, DLL del VC++ runtime, `models\ocr\`, `models\mt\{es-en,en-es}\`, `licenses\` (`THIRD-PARTY-NOTICES.txt`, `MODELS-NOTICE.txt`).
- [ ] `"C:\Program Files\AgentCompanion\ac-worker.exe" selftest` (sin `--resources`) termina con código 0 y reporta la versión de ORT **del paquete**, no la de `System32`.
- [ ] La app arranca, aparece en la bandeja; menú, Configuración y Acerca de (muestra licencias y atribución OPUS-MT).
- [ ] OCR offline: convertir un PDF escaneado y una imagen.
- [ ] Traducción offline es→en y en→es.
- [ ] Autoarranque on/off (la clave `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` aparece/desaparece).
- [ ] No se escribe nada en la carpeta de instalación (comprobar fechas/permisos tras usar todos los módulos).
- [ ] **Actualizar** instalando la versión siguiente encima (`MajorUpgrade`): una sola entrada en "Programas", settings conservados.
- [ ] **Desinstalar**: no quedan archivos en Program Files ni accesos directos; solo quedan los datos documentados en `%APPDATA%\AgentCompanion` y `%LOCALAPPDATA%\AgentCompanion`.
- [ ] Defender/SmartScreen: anotar avisos (hasta que se firme el código en la fase 6).

## 6. Corpus de muestras del Convertidor (manual, fuera del repositorio)

El repositorio **no** incluye documentos reales: pueden contener datos de clientes o de buques. Las pruebas automáticas usan archivos generados en memoria (`crates/ac-convert/tests/common`). Para la prueba manual, cree una carpeta temporal fuera del repositorio (por ejemplo, `%TEMP%\ac-muestras`) con:

| Archivo | Qué comprobar |
|---|---|
| `notas.txt` (UTF-8 con BOM y otro en Windows-1252) | Codificación y salto de línea; `_`, `*` y `<` salen escapados. |
| `datos.csv` (separador `;` con decimales con coma, celdas con saltos de línea entre comillas) | Delimitador detectado; tabla GFM con pipes escapados. |
| `datos.json` y `api.xml` | Orden de claves original; número escrito igual; bloque de código. |
| `informe.docx` (encabezados, negrita, tabla, lista con estilo de lista) | Encabezados, tabla con cabecera, listas. |
| `diapositivas.pptx` (3 diapositivas) | Orden según `presentation.xml`, no según el nombre del archivo. |
| `hoja.xlsx` (fechas, una fórmula, un error `#DIV/0!`) | Fechas ISO, error como texto, fórmula con el valor calculado. |
| `pagina.html` y `correo.eml` (HTML con `<style>` y `<script>`) | Sin CSS ni JavaScript en la salida. |
| `escaneado.pdf` (sin capa de texto) y `con-texto.pdf` | Chip «Páginas sin texto»; texto del PDF con capa. |
| `zip-bomba.docx` (entrada declarada de más de 512 MiB) | Fila en error «Supera un límite de seguridad». |
| Un enlace o junction dentro de la carpeta | «Enlace o acceso directo (no se sigue)». |
| `ejecutable.exe` | «Formato no soportado» (omitido sin error). |

Procedimiento: convertir la carpeta con la app (Convertidor), con y sin *Sobrescribir*, y repetir la conversión para ver los nombres con sufijo (`notas.txt.md`, `notas.txt-2.md`). Alternativa sin interfaz: `ac-worker convert <archivos…> -o <salida>` (CLI de lotes; el PDF necesita el motor de PDF del worker, disponible en el build del MSI y en `cargo xtask build-worker`). Anote versión, fecha y resultados; no suba las salidas al repositorio.
