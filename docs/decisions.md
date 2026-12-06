# Registro de decisiones (ADR)

Formato corto: contexto → decisión → consecuencias. Estado: *Aceptada* salvo que se indique otra cosa. Fecha de verificación del stack: 2026-12-03.

---

## ADR-001 — Tauri 2 en lugar de Slint

**Contexto.** Se necesita una app de bandeja con varias ventanas (launcher sin marco, popup, convertidor con drag & drop, configuración, overlay de captura), UI bilingüe y plugins de sistema (single-instance, atajos globales, autoarranque, portapapeles, diálogos). Los tres proyectos originales ya tenían UI web.

**Decisión.** Tauri 2 con frontend TypeScript + Vite + Svelte 5 y plugins oficiales (`single-instance` registrado primero, `global-shortcut`, `autostart`, `clipboard-manager`, `dialog`, `store`, `positioner`).

**Consecuencias.**
- (+) Plugins maduros para todo lo de sistema; bundler MSI integrado; se reaprovecha HTML/CSS de los originales.
- (+) Svelte compila a JS pequeño; ventanas precreadas ocultas para que aparezcan al instante.
- (−) Depende de WebView2 (ver ADR-007) y su RAM; se mitiga destruyendo las ventanas poco usadas. Presupuesto en reposo < 150 MB.
- Slint se descarta: binario más ligero, pero sin equivalentes a los plugins de sistema, drag & drop de carpetas y overlays multimonitor exigirían mucho código Win32 propio.

---

## ADR-002 — OCR: PaddleOCR PP-OCRv6 Small vía `oar-ocr` (en lugar de Tesseract o Windows OCR)

**Contexto.** MarkItDown-UI usaba Tesseract *fast* en Windows y EasyOCR en Linux: resultados inconsistentes y malos con documentos marítimos (BL, SOF, faxes con sellos). Se requiere OCR local, offline, español + inglés.

**Decisión.** `oar-ocr` =0.11.2 sobre `ort` =2.0.0-rc.15 (feature `load-dynamic`, solo CPU, hilos fijos), construyendo **la cadena explícita** con **PP-OCRv6 Small** det + rec (`ppocrv6_dict.txt`, 50 idiomas, es+en en un solo modelo, ~30 MB) más los modelos de orientación de página y de línea. Windows.Media.Ocr queda como **respaldo** (capturas rápidas o si ORT no carga). Antes de congelar modelos (fase 5) se hace un benchmark de CER con 30–50 páginas reales: v6 Small vs v6 Medium vs Windows OCR.

**Trampa del preset Tiny.** **No** usar el preset `pp_structurev3()` (ni presets equivalentes): trae el reconocedor **Tiny**, con un 63,8 % de precisión en alfabeto latino. Los modelos se eligen siempre por ruta explícita y `selftest` comprueba que se cargan los Small.

**Consecuencias.**
- (+) Mismo motor y mismos modelos en todas las máquinas; mucho mejor en escaneos con ruido.
- (−) `ort` es RC y la API de `oar-ocr` cambia: versiones fijadas con `=` y todo detrás del trait `OcrEngine`.
- (−) Tesseract se descarta por precisión y por empaquetar `tessdata`; Windows OCR solo como respaldo porque en LTSC suele haber solo el paquete en-US.

---

## ADR-003 — Carga explícita de DLL nativas

**Contexto.** Hay equipos (incluida la máquina de desarrollo) con un `onnxruntime.dll` v1.0 en `C:\Windows\System32`.

**Decisión.** `onnxruntime.dll` y `pdfium.dll` se cargan siempre por **ruta absoluta** desde el directorio de recursos del worker (`ort::init_from`, `Pdfium::bind_to_library`). Nunca por orden de búsqueda.

**Consecuencias.** El directorio de recursos se resuelve por `--resources` o por el directorio del exe; `selftest` verifica las versiones cargadas.

---

## ADR-004 — PDF con pdfium (`pdfium-render`) en lugar de MuPDF

**Contexto.** Hace falta texto con posiciones, detección de páginas sin capa de texto, rasterizado a 300 DPI y extracción de imágenes embebidas.

**Decisión.** `pdfium-render` 0.9.6 con `pdfium.dll` de bblanchon/pdfium-binaries (BSD-3-Clause + componentes con licencias permisivas).

**Consecuencias.**
- (+) Licencia compatible con distribución cerrada o abierta; mismo motor que Chrome.
- (−) pdfium no es thread-safe: un archivo a la vez por worker.
- MuPDF se descarta por ser **AGPL-3.0** (obligaría a liberar bajo AGPL o comprar licencia comercial). `deny.toml` prohíbe las crates `mupdf*`.

---

## ADR-005 — Traducción offline con `ct2rs` + OPUS-MT; plan B Marian ONNX

**Contexto.** El traductor original usaba el endpoint no oficial `gtx` por GET (429, captcha, URL demasiado larga) y fallaba sin red. Se pidió traducción **híbrida**.

**Decisión.** Motor offline por defecto: `ct2rs` 0.11.4 (CTranslate2) con OPUS-MT es→en y en→es cuantizados int8 (~150 MB). Online opcional (superado en 0.2.1 por ADR-013: gtx por defecto; DeepL/Azure ya no forman parte del flujo): timeout y caída siempre al offline. **Plan B:** exportar los mismos modelos Marian a ONNX y ejecutarlos sobre `ort` en el worker. Se decide en el spike de la fase 1: si CTranslate2 no compila o no carga con MSVC, el plan B pasa a ser el A.

**Consecuencias.**
- (+) Funciona sin internet; OPUS-MT es CC BY 4.0 (uso comercial con atribución).
- (−) Compilar CTranslate2 requiere CMake y MSVC; riesgo de choque de OpenMP con ORT → procesos worker separados (ADR-009).
- NLLB se descarta por **CC-BY-NC**.

---

## ADR-006 — MSI con el bundler WiX 3 de Tauri; nota sobre WiX v6+ y la cuota OSMF

**Contexto.** Se pide un MSI por máquina que funcione offline.

**Decisión.** Bundler WiX de Tauri (WiX Toolset **3.14**): instalación por máquina en Program Files, `upgradeCode` fijo, `MajorUpgrade`, `bundle.resources` en forma de mapa para DLL y modelos, `externalBin` para el worker.

**Consecuencias.**
- (+) Integrado en `tauri build`; sin herramientas extra en CI.
- (−) WiX 3 está **fuera de soporte**. Las versiones **WiX v6 y posteriores** se distribuyen bajo la *Open Source Maintenance Fee* (OSMF): desde WiX v6.0 (abril de 2025) las organizaciones con más de 10 000 USD de ingresos anuales deben patrocinar la organización `wixtoolset` en GitHub para cumplir la licencia de uso (EULA), y WiX v7 exige además aceptar la EULA explícitamente en el proyecto (`<AcceptEula>wix7</AcceptEula>`). Fuente: https://docs.firegiant.com/wix/osmf/. Cuando haga falta migrar (p. ej. si Tauri pasa a WiX v6+/v7), hay que evaluar esa cuota o alternativas (MSIX, NSIS).
- Tamaño estimado del MSI ~400 MB (WebView2 offline ≈130, MT ≈150, OCR ≈40, runtimes ≈30), aceptado por el requisito offline. Los modelos MT podrían ir en una *feature* WiX opcional.

---

## ADR-007 — CRT dinámico

**Contexto.** `onnxruntime.dll` (NuGet oficial) se compila con `/MD` y necesita `MSVCP140`, `MSVCP140_1`, `VCRUNTIME140` y `VCRUNTIME140_1`. `ct2rs-sys` compila CTranslate2 **siempre** con `/MT` y enlaza con `/FORCE:MULTIPLE`.

**Decisión (revisada en la fase 1).**
- App de bandeja y resto del workspace: CRT dinámico (sin `crt-static` en `rust-toolchain.toml` ni en `.cargo/config.toml`).
- `ac-worker`: **`+crt-static`**, solo para esa compilación (`cargo xtask build-worker` fija `RUSTFLAGS` y usa su propio `target\worker`). CTranslate2 y sentencepiece quedan enlazados estáticamente; no hay DLL de CTranslate2.
- ORT y pdfium se cargan por ruta absoluta y solo se usan a través de sus API C, así que la mezcla de CRT no cruza objetos C++ entre módulos.
- Las 4 DLL del VC++ runtime se copian (no se descargan) desde `VC\Redist\MSVC\<ver>\x64\Microsoft.VC*.CRT` de la instalación de Visual Studio que encuentra `vswhere` (`cargo xtask fetch`) a `vendor\bin\`, y el MSI las instala junto al exe (layout app-local).

**Consecuencias.** `ac-worker.exe` no depende de DLL del VC++ runtime (verificado con `dumpbin`); `onnxruntime.dll` sí, y las encuentra junto al exe. Si `fetch` no encuentra VC\Redist imprime un aviso y `tauri build` fallará por recursos ausentes.

---

## ADR-008 — WebView2 con `offlineInstaller`

**Contexto.** El objetivo incluye Windows 10 LTSC sin Edge/WebView2 y sin internet.

**Decisión.** `bundle.windows.webviewInstallMode = offlineInstaller`: el MSI incluye el instalador standalone de WebView2 Runtime (~130 MB) y lo ejecuta solo si falta.

**Consecuencias.** MSI más grande, pero instalación garantizada sin red. Redistribución permitida por los términos de WebView2 (ver [model-licenses.md](model-licenses.md)).

---

## ADR-009 — Procesos worker separados

**Contexto.** El código nativo (ORT, pdfium, CTranslate2) puede colgarse, abortar o consumir mucha RAM; pdfium no es thread-safe; ORT y CTranslate2 pueden chocar con sus pools de hilos / OpenMP.

**Decisión.** La bandeja no carga código ML nativo. `ac-worker.exe` (sidecar de Tauri) con roles `ocr` y `mt` en procesos distintos, protocolo JSONL con un único escritor, Job Object `KILL_ON_JOB_CLOSE`, timeout por archivo, cancelar = matar y relanzar, reinicio con backoff y cierre por inactividad.

**Consecuencias.**
- (+) Un fallo nativo no tumba la bandeja; la RAM de los modelos se libera al cerrar el worker.
- (+) `ac-worker convert` sirve como CLI de regresión sin UI.
- (−) Latencia de arranque del worker en el primer uso (precarga opcional).

---

## ADR-010 — Marcadores de términos protegidos `<n>`

**Contexto.** Los términos que no deben traducirse (IMO, B/L, UN/LOCODE, ETA/ETB/NOR/SOF y los del usuario) se sustituyen por marcadores antes de llamar al motor y se restauran después. Con OPUS-MT (CTranslate2 int8) un marcador puede perderse, duplicarse o cambiar de posición.

**Decisión.** Marcador `<n>` (p. ej. `<0>`, `<1>`). Se eligió midiendo el modelo real (worker `mt`) con 48 frases marítimas es→en y en→es, de 1 a 5 marcadores por frase, índices ≥ 10 y marcadores al inicio y al final. Resultados, según el comentario de `crates/ac-translate/src/protect.rs`: `<n>` 48/48 y `[n]` 48/48 sobreviven intactos; `{n}` 47/48; `ZZnZ` 47/48; `[[n]]` 22/24; `__Tn__` 22/24; `#n#` 23/24; `§n` 20/24; `XTn` 24/24 pero reordena el término como adjetivo; `⟦n⟧` 0/24 (fuera del vocabulario SentencePiece, se traduce a `⁇`). Se prefirió `<n>` a `[n]` porque `[1]` es habitual en textos (referencias) y `<n>` mantuvo mejor la posición del término.

**Tratamiento de los restos.** Si el texto original ya contiene algo con forma de marcador (`<3>`), se protege también. Los marcadores perdidos se reinsertan por posición y se avisa (`placeholderLost:<N>`); los duplicados y los desconocidos se descartan.

**Consecuencias.**
- (+) Sobrevive a la traducción en las pruebas medidas y no lo confunde con texto del usuario.
- (−) La medición es de 48 frases y de un solo modelo CTranslate2; los números de `[[n]]`, `__Tn__`, `#n#` y `§n` salen de 24 casos. Repetir la medición si cambia el modelo.
- (−) Los online (DeepL, Azure) reciben `<n>` como texto normal; no se ha medido su comportamiento con marcadores en pruebas en vivo (solo con servidores simulados).

---

## ADR-011 — Segmentación que conserva la estructura byte a byte

**Contexto.** Los documentos marítimos tienen líneas, sangrías, viñetas, columnas de datos y saltos de línea que deben sobrevivir a la traducción. Un motor que recibe un bloque y lo reescribe pierde esa forma.

**Decisión.** `ac-translate::segment` parte el texto en `Segment { pre, body, post, translate }`. La concatenación de `pre + body + post` reproduce el texto original byte a byte. Solo `body` se traduce; `pre` (sangría y viñeta, solo en la primera oración de cada línea) y `post` (espacios entre oraciones y, al final de línea, el salto `\r\n`/`\n`) se copian tal cual. Cuerpos vacíos, solo números o puntuación, URL y correos no se traducen. Los trozos que van a un motor se agrupan por lotes: DeepL usa 50 elementos y 30 000 caracteres por petición; el worker acepta hasta 4096 segmentos por `translate_batch`; la app envía trozos de 512 segmentos.

**Consecuencias.**
- (+) La estructura se conserva por construcción; hay una prueba de propiedades (proptest, 512 casos) sobre la reconstrucción.
- (+) El número de peticiones online es predecible (`request_count`), lo que alimenta el presupuesto de tiempo.
- (−) Las oraciones se separan con heurísticas; una abreviatura mal detectada parte una frase. Aceptado: el reensamblado no depende de ello.

---

## ADR-012 — rustls con el proveedor `ring` y verificador del sistema

**Contexto.** Las llamadas a DeepL y Azure necesitan TLS sin OpenSSL. `aws-lc-rs` obliga a una cadena de compilación C/CMake adicional en el equipo de desarrollo (ya se usa CMake para CTranslate2).

**Decisión.** `reqwest` con `rustls-no-provider` y `rustls` 0.23 con la feature `ring` (`rustls::crypto::ring::default_provider()`). El verificador de certificados es `rustls-platform-verifier` (almacén de Windows, incluida la confianza de empresa). Sin redirecciones, sin proxy para `localhost`/`127.0.0.1`, timeouts de conexión 4 s y de petición 15 s, y URL base en `https` salvo `localhost` (pruebas). El compilador marca `ring` como obsoleto en esta versión (`#[allow(deprecated)]`, con comentario).

**Consecuencias.**
- (+) Sin C/CMake adicional para TLS; el almacén de certificados del sistema respeta proxies de empresa con CA propia.
- (−) `ring` no ofrece intercambio de claves poscuántico; TLS 1.3 con X25519 sigue siendo seguro para este uso. Revisar si `ring` deja de mantenerse.
- (−) El `#[allow(deprecated)]` debe retirarse si se migra de proveedor.

## ADR-013 — gtx de Google como motor en línea por defecto (versión 0.2.1)

**Contexto.** El NeoTraductor original traducía con el endpoint no oficial `translate.googleapis.com/translate_a/single` (`client=gtx`), sin claves ni configuración. El ADR-005 había dejado DeepL/Azure como opción con claves, lo que obligaba al usuario a configurar algo antes de que el traductor online funcionara. El usuario pidió online por defecto, sin claves ni ajustes extra.

**Decisión.** `GtxEngine` es el motor online por defecto: `POST` con los parámetros en el cuerpo (no GET, para evitar límites de URL), `client=gtx`, `dt=t`, `ie`/`oe=UTF-8`, `sl` (`auto` si el usuario elige auto), `tl`, `q`. Timeout total de 6 s que cubre conexión, cabeceras y cuerpo (NT-2); trozos de ≤1500 caracteres unidos por salto de línea, con respuesta que debe tener exactamente tantas líneas como segmentos; parseo estricto del array anidado; cuerpo limitado a 1 MiB; sin cookies ni redirecciones; User-Agent que identifica la app sin datos del usuario. 429 → `RateLimited`, 403 → `Blocked`, 5xx → `Unavailable`, cualquier otra cosa inválida → `BadResponse`; todo cae al offline (OPUS-MT) con aviso y, tras 429/403, enfriamiento de 60 s. DeepL y Azure quedan compilados pero fuera del flujo principal.

**Riesgos y mitigaciones.**
- (−) El endpoint **no es una API pública**: puede cambiar de forma, bloquear o limitar sin aviso, y los términos de Google no lo permiten explícitamente para uso en aplicaciones. Mitigación: el offline siempre está disponible, el parser es estricto (forma inesperada = fallo controlado), la app no reintenta en bucle y el usuario tiene *Usar solo offline*.
- (−) **Privacidad:** el texto se envía a Google. Mitigación: aviso en el README y en la UI, interruptor *Usar solo offline*, migración que muestra un aviso único (la elección migrada de 0.1.x no se restaura; ver notas de la versión).
- (−) Google puede recortar espacios de los trozos; se añade un espacio defensivamente. No verificado contra el servicio real más allá de la prueba de humo manual.
- Pruebas automáticas con servidor loopback: nunca se envían datos a Google (`tests/gtx_mock.rs`); la prueba real está en `tests/gtx_smoke.rs` (`#[ignore]`, manual).

**Consecuencias.**
- (+) Traducción online que funciona al instalar, igual que la versión original.
- (−) Dependencia de un servicio no oficial; hay que vigilar el fallo de gtx en cada release (la app degrada a offline).

---

## ADR-014 — Modelo intermedio `Doc` y normalizador determinista (versión 0.3.0)

**Contexto.** MarkItDown mezclaba lectura de formato y escritura de Markdown: cada lector escribía directamente su salida, así que las mismas reglas de escape, tablas y listas se repetían (y se rompían) por formato. El Convertidor debe producir el mismo Markdown para el mismo archivo, sin depender del orden de las bibliotecas de terceros ni de su salida.

**Decisión.** Cada formato tiene un lector (`FormatReader`) que produce un `Doc` con bloques (`Heading`, `Para`, `Markdown`, `List`, `Table`, `Code`, `Image`, `PageBreak`). `render_markdown` es la única función que escribe Markdown:
- El texto literal (`Para`, `Heading`, elementos de lista y celdas) se escapa al escribirse (`_`, `*`, `<`, `[`, `]`, `\`, marcadores de bloque al inicio de línea). Los bloques `Markdown` (salida de htmd) se emiten tal cual para no escapar dos veces.
- Las tablas usan la primera fila como cabecera GFM; los pipes y las barras invertidas de las celdas se escapan (primero la barra, luego el pipe).
- Las listas consecutivas se agrupan en un solo bloque; los niveles anidados se aplanan.
- Los PDF no dependen de pdfium en el crate: el llamante implementa `PdfTextSource` (en la app, el worker `ocr` extrae texto página a página). Una página sin texto se informa en `pagesWithoutText` como candidata a OCR (fase 5).
- Las imágenes se registran como `Image { alt }`; el OCR llegará en la fase 5 sin cambiar el modelo.

**Riesgos y mitigaciones.**
- (−) El escape cambia la salida de los TXT y de los párrafos de DOCX/PPTX (un `*` literal ya no se convierte en énfasis accidental, pero sí se escapa). Mitigación: comportamiento documentado; pruebas `plain_text_is_escaped_but_markdown_blocks_are_not` y `list_items_and_entities_are_escaped`.
- (−) El modelo es más pobre que un DOM: no hay `start` en listas ni estilos por celda. Se acepta: el objetivo es Markdown legible para documentos de oficina, no una conversión fiel de maquetación.
- (+) Determinismo comprobable (misma entrada → mismos bytes), un solo punto de escape y tests de integración por formato (`tests/convert.rs`).

**Consecuencias.** Añadir un formato exige solo un lector nuevo y su entrada en `reader_for`. El normalizador no conoce formatos.

## ADR-015 — Límites para entrada no confiable (versión 0.3.0)

**Contexto.** Los documentos del Convertidor llegan de correos y carpetas compartidas: son entrada hostil. Riesgos: zip bombs (ZIP pequeño que se descomprime a gigabytes), XML con entidades externas o anidamiento profundo, HTML que agota la pila, hojas de cálculo con un área declarada enorme y carpetas con millones de entradas.

**Decisión.** Límites por defecto en `ac_convert::Limits`, aplicados antes de asignar memoria:

| Límite | Valor | Aplicación |
|---|---|---|
| Tamaño de entrada | 200 MiB | antes de leer el archivo |
| Entradas de ZIP | 10 000 | DOCX, PPTX, XLSX, ODS |
| Bytes descomprimidos (suma de tamaños declarados y leídos) | 512 MiB | guarda contra zip bombs |
| XML descomprimido o de entrada | 64 MiB | lectores XML y ZIP |
| Profundidad XML / HTML | 256 | `xmldom` y comprobación previa a htmd |
| Nodos XML | 4 000 000 | |
| Texto estructurado (JSON/XML) | 4 MiB | truncado con aviso |
| Páginas PDF | 5 000 | |
| Área de hoja (celdas) | 10 000 000 | `sheetArea`: se rechaza antes de reservar |

Reglas transversales: cualquier DTD se rechaza (sin expansión de entidades externas ni internas); no hay red; el HTML se convierte en un hilo con pila de 64 MiB; un pánico de un lector se convierte en `Corrupt`. En la app, además: como máximo 5 000 archivos por trabajo, 100 000 entradas de directorio, profundidad 32, 10 000 rutas por petición, enlaces simbólicos y junctions no se siguen, y las filas de omitidos se acotan (2 000) con su recuento. Las cancelaciones se comprueban entre unidades de trabajo.

**Riesgos y mitigaciones.**
- (−) Los límites no cubren aún todos los formatos: ODS y XLS se analizan con calamine, que no permite comprobar el área antes de parsear. Pendiente.
- (−) El PDF de la app no tenía tope de páginas ni de líneas en el worker. Resuelto en la 0.3.1: `pdf_text` rechaza con `limit_pages` más de 2 000 páginas sin `page` y con `limit_lines` más de 200 000 líneas de texto (constantes en `apps/worker/src/pdf.rs`).
- (−) Un enlace simbólico puede cambiarse entre la expansión de la carpeta y la lectura. Se reduce la ventana (comprobación justo antes de convertir), pero no se cierra; cerrarla requiere apertura sin seguir enlaces en `ac-convert`.
- (+) Las pruebas de límites son automáticas (`tests/convert.rs`, pruebas de `html.rs`, `xlsx_sparse_huge_area_is_refused_before_allocation`) y la zip bomb se comprobó en la app debug.

**Consecuencias.** Un documento que supera un límite falla solo su fila, con un código (`Limit("uncompressedBytes")`, etc.); el resto de la cola continúa.

## ADR-016 — Aviso antes de convertir archivos grandes (versión 0.3.1)

**Contexto.** Un PDF o DOCX de cientos de megabytes puede tardar minutos y ocupar mucha memoria en la conversión. Con la cola, el usuario no ve el coste hasta que el archivo ya está en proceso. El límite duro de `ac_convert` (200 MiB) no es un aviso: un archivo de 150 MiB se convierte sin que nadie lo sepa.

**Decisión.** Antes de que un trabajo arranque, la app comprueba el tamaño de cada archivo de la cola. Los archivos que superan **70 MiB** (`RISK_FILE_BYTES`, constante única en `converter.rs`) forman una lista de riesgo. Si la lista no está vacía, `converter_start` no arranca la cola: devuelve `needsConfirmation` con la lista y un `pending` + `token`. La UI muestra el aviso con los archivos y el tamaño de cada uno, y el usuario elige:
- **Continuar con todos**: `converter_start_confirmed(pending, token, [])`.
- **Quitar**: `converter_start_confirmed(pending, token, rutas)`. Los archivos quitados quedan en la cola como «Quitado de la cola» (omitidos, sin convertir).
- **Cancelar**: `converter_discard_pending(pending, token)`. No se convierte nada.

Los archivos **ODS y XLS no tienen aviso**: son hojas de cálculo que se convierten completas a tablas Markdown, y el usuario pidió que no tengan límite. El límite duro de 200 MiB de `ac_convert` sigue vigente para todos los formatos como protección de memoria, no como decisión de producto.

**Riesgos y mitigaciones.**
- (−) El tamaño se comprueba al empezar; un archivo que crece después no se vuelve a evaluar. Se acepta: la conversión vuelve a leer el archivo y sus límites internos lo rechazan si es excesivo.
- (−) Un inicio pendiente que no se confirma ni se descarta queda en memoria hasta cerrar la app. Son pocos bytes por inicio y el token evita confirmar un id reutilizado.
- (+) Una comprobación de metadatos por archivo; no se lee ningún contenido antes de la confirmación.

**Consecuencias.** `converter_start` pasa a devolver `{status: "started" | "needsConfirmation", ...}` en lugar de un número. Las pruebas están en `converter.rs` (`risk_list_flags_only_files_over_the_threshold`, `ods_and_xls_have_no_size_warning`, `start_outcome_serializes_for_the_ui`).

## ADR-017 — Sobrescribir con confirmación explícita (versión 0.3.1)

**Contexto.** ClipNotes nunca reemplazaba un archivo al renombrar, y el Convertidor solo sobrescribe con la opción `overwrite`. Sin embargo, un usuario que renombra «borrador» a un nombre que ya existe necesita poder hacerlo, y la única alternativa segura era cancelar. Reemplazar sin avisar pierde contenido.

**Decisión.**
- `Library::rename` sigue sin reemplazar nunca: si el destino existe devuelve `ClipError::AlreadyExists(<ruta del destino>)`.
- `Library::rename_overwrite` reemplaza un **archivo** en una sola operación de `MoveFileExW` con `MOVEFILE_REPLACE_EXISTING` (atómica en el mismo volumen). Nunca reemplaza una carpeta.
- La UI recibe `alreadyExists` con la ruta, muestra la confirmación con el archivo que se perderá, y solo entonces llama a `clipnotes_rename` con `overwrite: true`. Sin el flag, el backend nunca sobrescribe.
- Las escrituras atómicas (`ac_core::fsx::write_atomic`) usan un nombre temporal único por llamada (`.<nombre>.<pid>.<contador>.<aleatorio>.tmp`) creado con `create_new`, de modo que dos escritores nunca comparten el temporal. Si la escritura o el renombrado fallan, el temporal se borra.

**Riesgos y mitigaciones.**
- (−) La sobrescritura borra el contenido anterior del destino. Mitigación: confirmación explícita que nombra el archivo; no hay copia de seguridad automática.
- (+) El reemplazo es una sola llamada del sistema, sin ventana en la que el destino no exista ni se copie a medias.

**Consecuencias.** Cambia el formato de error de `alreadyExists`: ahora lleva `detail` con la ruta relativa. Las pruebas están en `crates/ac-clipnotes/tests/library.rs` (`rename_without_flag_reports_the_existing_target`, `rename_overwrite_replaces_the_file_atomically`, `rename_overwrite_never_replaces_a_folder`) y en `crates/ac-core/src/fsx.rs` (`temp_names_are_unique_per_call`, `concurrent_writers_never_leave_partial_or_temp_files`).

**Ampliación de la revisión (0.3.1).** Un destino de carpeta o un renombrado de carpeta sobre un archivo devuelve `cannotReplace` incluso con confirmación (`ClipError::CannotReplace`). En el Convertidor, `converter_start` también pide confirmación cuando un trabajo reemplazaría salidas existentes (`overwriteFiles`); el ajuste persistido de sobrescritura ya no basta por sí solo. Sin `overwrite`, las salidas se publican con `fsx::write_new` (enlace duro que falla si el destino existe). El clipnotes_rename del backend sigue confiando en `overwrite=true`: la UI solo lo envía desde la confirmación, y queda como endurecimiento pendiente.

## ADR-018 — Atajo `Ctrl+Alt+C` para el Convertidor (versión 0.3.1)

**Contexto.** El Convertidor solo se abría desde el menú de la bandeja, sin atajo, y era fácil no encontrarlo.

**Decisión.** `Ctrl+Alt+C` abre la ventana del Convertidor por el mismo camino que la bandeja (`windows::show(WindowKind::Converter)`). Es configurable en *Configuración → Atajos* y se guarda en `settings.hotkeys.converter` (valor por defecto con `#[serde(default)]`, sin subir `SCHEMA_VERSION`). Un conflicto revierte el cambio, como con el resto de atajos.

**Limitación.** No se pudo comprobar contra los atajos globales de otras aplicaciones instaladas ni contra la lista oficial de reservas de Windows. La prueba en vivo con el exe extraído del MSI 0.3.1 confirmó que la pulsación abre la ventana.

## ADR-019 — OCR del Convertidor: decisión por página y motor único (versión 0.4.0)

**Contexto.** MarkItDown-UI decidía el OCR sobre el PDF entero (MD-1), nunca leía las imágenes embebidas (MD-2), cambiaba de motor según la plataforma dentro de un mismo lote (MD-4) y no admitía BMP, TIFF ni WEBP (MD-3).

**Decisión.**
- **PDF**: cada página se clasifica con `ac_ocr::classify_page` (texto nativo, OCR o mixta) usando el texto nativo, el área de la página y el área cubierta por imágenes que da pdfium. Una página mixta usa el texto OCR solo si tiene al menos tantos caracteres como el nativo; si no, el nativo. Registro en el informe (`ocrPages`, `ocrPageFallback`).
- **Imágenes embebidas** (DOCX, PPTX, XLSX/ODS): pasan por la política de `ac_ocr::should_ocr_image` dentro del worker. Las que no la superan se cuentan como `imagesSkipped`.
- **Imágenes sueltas** (JPG, PNG, BMP, TIFF multipágina, WEBP, GIF): siempre se reconocen, sin política de tamaño.
- **Motor**: PP-OCRv6 Small con PaddleEngine para todo el lote. Windows.Media.Ocr solo como respaldo, se marca `engine: "windows"` en la respuesta y no cambia a mitad de lote sin registrarlo.
- El OCR vive en el worker `ocr` (proceso aislado). La app inyecta el motor mediante el trait `ac_convert::OcrSource`, así el crate de conversión sigue sin dependencias nativas y se prueba con un falso.

**Riesgos y mitigaciones.**
- (−) Página escaneada con capa de texto oculta y densa: se clasifica `Mixed` y puede duplicar contenido. Mitigación: si el OCR no supera al nativo, se conserva el nativo, nunca ambos.
- (−) El OCR es lento en equipos sin AVX: el worker tiene timeouts (60 s por imagen, 120 s por página) y el trabajo se cancela matando el worker.
- (+) Un único motor por lote: los resultados son reproducibles entre archivos.

**Consecuencias.** El informe por archivo gana tres contadores (`ocrPages`, `ocrImages`, `imagesSkipped`). Los avisos nuevos son `ocrPageError:<n>`, `ocrImageError:<n>`, `ocrPageFallback:<n>` e `imagesSkipped:<n>`. Pendiente: medir CER con 30–50 páginas reales antes de congelar el modelo (docs/benchmark.md).

## ADR-020 — OCR activado por defecto en el Convertidor (ajustes schema 3)

**Contexto.** En 0.3.0 y 0.3.1 el OCR estaba desactivado porque no existía. Los ajustes guardados tienen `ocr_enabled: false`, valor que se escribió sin que el usuario lo eligiera.

**Decisión.** Los valores por defecto pasan a `ocr_enabled: true` y `ocr_embedded_images: true`. `SCHEMA_VERSION` sube a 3 con una migración única que activa los dos ajustes y guarda una copia en `settings.v2.bak`. El modelo no se carga hasta el primer archivo que lo necesite (worker perezoso), así que el coste en reposo es cero.

**Consecuencias.** El interruptor de OCR solo se activa si `ocrAvailable` es verdadero (ejecutable del worker y modelos presentes); si no, la interfaz explica el motivo.

## ADR-021 — Extractor de pantalla: crate de captura separado (fase 6)

**Contexto.** La captura por monitor con DPI distinto y la geometría de la selección se pueden probar sin ventanas, pero el overlay necesita código de interfaz. Mezclarlos impediría probar la geometría sin la app.

**Decisión.** `crates/ac-screen` contiene la captura por monitor (BitBlt en píxeles físicos, DPI por monitor v2) y funciones puras de geometría (unión de monitores, normalización de la selección, recorte, monitor bajo el cursor). El overlay y el atajo `Ctrl+Alt+O` viven en la app y consumen ese crate. El OCR del extractor usa el mismo worker `ocr` que el convertidor (modo rápido con Windows.Media.Ocr, preciso con PaddleOCR).

**Consecuencias.** Las pruebas de geometría cubren escalas 125 %, 150 % y 200 % y monitores con coordenadas negativas sin necesidad de pantalla.
