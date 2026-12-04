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

**Decisión.** Motor offline por defecto: `ct2rs` 0.11.4 (CTranslate2) con OPUS-MT es→en y en→es cuantizados int8 (~150 MB). Online opcional: DeepL API / Azure Translator F0 (claves en Credential Manager), timeout ~4 s y caída siempre al offline. **Plan B:** exportar los mismos modelos Marian a ONNX y ejecutarlos sobre `ort` en el worker. Se decide en el spike de la fase 1: si CTranslate2 no compila o no carga con MSVC, el plan B pasa a ser el A.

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
