# AgentCompanion

Suite de utilidades para Windows, residente en la bandeja del sistema (al estilo PowerToys), pensada para el trabajo diario de un **agente marítimo**. Une en una sola aplicación Rust tres herramientas que antes iban por separado y les añade OCR local y traducción offline.

> **English summary.** AgentCompanion is a Windows tray suite written in Rust (Tauri 2 + Svelte) for a maritime shipping agent. It bundles four modules: a **ClipNotes** snippet launcher, a **document → Markdown converter** with fully local OCR (PaddleOCR PP-OCRv6 via ONNX Runtime, pdfium for PDF), a **hybrid translator** (offline OPUS-MT/CTranslate2 by default, DeepL/Azure optionally) and a **screen-region OCR** extractor. It ships as a per-machine **MSI that works offline**, with a Spanish/English UI. Heavy native code (ONNX Runtime, pdfium, CTranslate2) runs in separate `ac-worker` processes so the tray app stays small and crash-isolated. Build: `cargo xtask fetch` → `cargo xtask build-worker --release` → `cd apps/desktop/ui && npm ci` → `npm run tauri build`. License: MIT; all dependencies are permissive (see `docs/model-licenses.md`).

## Módulos

| Módulo | Qué hace | Atajo por defecto |
|---|---|---|
| **ClipNotes** | Lanzador de snippets: carpeta de notas `.txt`, búsqueda instantánea, clic = copiar al portapapeles, crear/editar/renombrar/eliminar. | `Ctrl+Alt+N` |
| **Traductor** | Español ↔ inglés. Offline por defecto (OPUS-MT sobre CTranslate2), online opcional (DeepL / Azure Translator) con caída automática al motor offline. Traduce también el texto seleccionado en cualquier app. | `Ctrl+Alt+T` (selección), `Ctrl+Alt+Shift+T` (ventana) |
| **Convertidor a Markdown** | PDF, DOCX, PPTX, XLSX/ODS, HTML, CSV, TXT, JSON, XML, EML, MSG e imágenes → Markdown. OCR local **por página** y de imágenes embebidas. | — |
| **Extractor de pantalla** | Selección de una región de pantalla → OCR → portapapeles (opción "traducir"). | `Ctrl+Alt+O` |

Todo funciona **sin internet** salvo los motores de traducción online, que son opcionales. La interfaz está en **español e inglés**.

## Estado y hoja de ruta

Cada fase termina con un MSI instalable.

| Fase | Contenido | Versión | Estado |
|---|---|---|---|
| 1 | Fundación: workspace, `ac-core`, app Tauri con bandeja, single-instance, autoarranque, Configuración y Acerca de, i18n es/en, `xtask fetch` / `build-worker`, CI con MSI esqueleto. **Spike nativo:** worker con ort + oar-ocr + ct2rs + pdfium funcionando instalado desde el MSI en una VM limpia sin internet. | 0.0.x | En curso |
| 2 | ClipNotes con paridad completa + correcciones, búsqueda y CRUD, migración de la config antigua. | 0.1 | Pendiente |
| 3 | Traductor: motores online con cadena, timeout y *generation id*; Ct2Engine offline; términos protegidos; historial; captura de selección. | 0.2 | Pendiente |
| 4 | Convertidor con texto nativo (PDF con capa de texto, Office, HTML, correo…), normalizador, cola, corpus dorado. | 0.3 | Pendiente |
| 5 | OCR: PaddleEngine, páginas escaneadas/mixtas, imágenes embebidas, imágenes sueltas; benchmark de CER antes de congelar modelos. | 0.4 | Pendiente |
| 6 | Extractor de pantalla (overlay por monitor) y firma de código. | 1.0 | Pendiente |
| 7 | Layout/tablas en escaneados, EPUB, DOC/PPT antiguos, adjuntos MSG recursivos, `gtx` opt-in, aviso de actualizaciones. | 1.1 | Pendiente |

## Estructura del repositorio

```
crates/ac-core/          rutas, settings, logging, i18n, importación de la config de ClipNotes
apps/desktop/src-tauri/  app de bandeja (Tauri 2)  — paquete `agentcompanion`
apps/desktop/ui/         frontend TypeScript + Vite + Svelte 5
apps/worker/             ac-worker.exe: roles `ocr` y `mt`, CLI `selftest` y `convert`
xtask/                   cargo xtask fetch | build-worker | selftest | notices
docs/                    arquitectura, decisiones (ADR), pruebas, licencias, bugs heredados
licenses/                avisos estáticos que se instalan con el MSI
vendor/                  (gitignored) DLL nativas y modelos descargados por `cargo xtask fetch`
```

Más detalle en [docs/architecture.md](docs/architecture.md).

## Entorno de desarrollo

Requisitos (Windows 10/11 x64):

- **Rust 1.99.1** (MSVC). La versión está fijada en `rust-toolchain.toml`; `rustup` la instala sola.
- **Visual Studio Build Tools** (2022 o posterior) con la carga "Desarrollo para el escritorio con C++" (MSVC + Windows SDK).
- **CMake**: lo necesita la compilación de CTranslate2 (`ct2rs`). Viene con Build Tools pero **no** se añade al `PATH`. Si `cmake` no se encuentra, apunte a él antes de compilar:
  ```powershell
  $env:CMAKE = "C:\Program Files (x86)\Microsoft Visual Studio\<versión>\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe"
  # o bien añada esa carpeta bin al PATH
  ```
  Compile desde una "Developer PowerShell for VS" si el enlazador no encuentra las bibliotecas del SDK.
- **Node.js 22 o posterior** (CI usa 26) con npm.
- WebView2 Runtime (ya viene con Windows 11 y con Edge actualizado; el MSI lo incluye para equipos sin él).

> **Atención:** algunas máquinas tienen un `onnxruntime.dll` antiguo en `C:\Windows\System32`. El proyecto **nunca** depende del orden de búsqueda de DLL: el worker carga `onnxruntime.dll` y `pdfium.dll` por ruta absoluta.

## Compilación

Orden de compilación (desde la raíz del repositorio):

```powershell
# 1. Descarga runtimes nativos y modelos (verificados con SHA-256) a vendor/
cargo xtask fetch

# 2. Compila el worker y lo copia como sidecar de Tauri
#    -> apps/desktop/src-tauri/binaries/ac-worker-x86_64-pc-windows-msvc.exe
cargo xtask build-worker --release

# 3. Avisos de terceros -> vendor/licenses/{THIRD-PARTY-NOTICES,MODELS-NOTICE}.txt
#    (requiere: cargo install cargo-about --locked --features cli)
cargo xtask notices

# 4. Dependencias del frontend (cerrar antes cualquier `npm run dev`/vite abierto:
#    npm ci falla con EPERM si un proceso tiene cargado el binding nativo de rolldown)
cd apps/desktop/ui
npm ci

# 5. MSI (uno por idioma: es-ES y en-US, ~460 MiB cada uno con WebView2 offline + modelos)
npm run tauri build -- --bundles msi
#    -> target/release/bundle/msi/AgentCompanion_<versión>_x64_<idioma>.msi
```

Desarrollo diario:

```powershell
cargo xtask fetch                 # una vez
cargo xtask build-worker          # tras cambiar el worker
cd apps/desktop/ui; npm run tauri dev
```

Comprobaciones (las mismas que CI, ver `.github/workflows/ci.yml`):

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check licenses        # cargo install cargo-deny --locked
```

Avisos de terceros: `cargo install cargo-about --locked --features cli` y luego `cargo xtask notices` (ejecuta `cargo about generate about.hbs --locked --fail` y deja `THIRD-PARTY-NOTICES.txt` y `MODELS-NOTICE.txt` en `vendor/licenses/`, que el MSI instala en `licenses\`).

Prueba del worker instalado o en desarrollo:

```powershell
cargo xtask selftest --release                 # build-worker + selftest contra vendor/
ac-worker selftest --resources vendor          # carga pdfium + ORT + modelos OCR y MT
ac-worker selftest                             # instalado: recursos = carpeta del exe
ac-worker convert informe.pdf -o out\           # CLI de lotes / regresión
```

## Dónde guarda los datos

| Qué | Ruta |
|---|---|
| Configuración | `%APPDATA%\AgentCompanion\settings.json` |
| Logs (con rotación) | `%LOCALAPPDATA%\AgentCompanion\logs\` |
| Historial de traducción | `%LOCALAPPDATA%\AgentCompanion\history\` |
| Caché y temporales | `%LOCALAPPDATA%\AgentCompanion\cache\`, `...\tmp\` |
| Claves de DeepL / Azure | Administrador de credenciales de Windows |
| Programa, DLL y modelos | `C:\Program Files\AgentCompanion\` (solo lectura; la app nunca escribe aquí) |

- En el primer arranque se importa `%APPDATA%\clipnotes-windows\config.json` (ruta de notas, `strip`, atajo) si existe.
- **Desinstalar conserva los datos del usuario.** Para borrarlos del todo, elimine las dos carpetas `AgentCompanion` de `%APPDATA%` y `%LOCALAPPDATA%`.
- Al desactivar el autoarranque se elimina la entrada de `HKCU\...\Run`.

## Licencias

- AgentCompanion: **MIT**.
- Dependencias Rust: solo licencias permisivas (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, MPL-2.0…). `cargo deny check licenses` lo verifica en CI y bloquea GPL/LGPL/AGPL. Se generan en `THIRD-PARTY-NOTICES.txt` con `cargo-about`.
- Modelos y binarios nativos (detalle en [docs/model-licenses.md](docs/model-licenses.md) y [licenses/MODELS-NOTICE.txt](licenses/MODELS-NOTICE.txt)):
  - PaddleOCR PP-OCRv6 — Apache-2.0
  - OPUS-MT (Helsinki-NLP) — CC BY 4.0, **requiere atribución** (se muestra en "Acerca de")
  - PDFium — BSD-3-Clause + componentes incluidos
  - ONNX Runtime — MIT · CTranslate2 — MIT
  - Microsoft Edge WebView2 Runtime y VC++ Runtime — redistribuibles de Microsoft
- Descartados por licencia: MuPDF (AGPL), `html2md` (GPL), NLLB (CC-BY-NC).

El MSI instala los avisos en `C:\Program Files\AgentCompanion\licenses\`.

## Créditos

AgentCompanion es el port a Rust, unificado, de tres proyectos de **YamithR**, que se conservan como referencia de comportamiento:

- **ClipNotes-Windows** (Electron) — lanzador de snippets.
- **MarkItDown-UI** (Electron + Python) — conversor de documentos a Markdown con OCR.
- **NeoTraductorGenomeShell** (extensión GNOME y port Electron) — traductor emergente.

Los fallos encontrados en ellos, que el port no debe reintroducir, están en [docs/legacy-bugs.md](docs/legacy-bugs.md).

Gracias también a los proyectos PaddleOCR, OPUS-MT / Helsinki-NLP, CTranslate2, ONNX Runtime, PDFium, `oar-ocr`, `ort`, `pdfium-render`, `ct2rs` y Tauri.
