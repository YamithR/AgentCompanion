# AgentCompanion

<p align="center">
  <img src="apps/desktop/ui/public/brand/agentcompanion-banner.png" alt="AgentCompanion" width="900" />
</p>

<p align="center">
  <a href="https://github.com/YamithR/AgentCompanion/releases"><img alt="Versión" src="https://img.shields.io/github/v/release/YamithR/AgentCompanion?include_prereleases&label=versi%C3%B3n" /></a>
  <img alt="Windows 10/11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-2024-B7410E?logo=rust" />
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri" />
  <img alt="Svelte 5" src="https://img.shields.io/badge/Svelte-5-FF3E00?logo=svelte" />
  <img alt="Licencia MIT" src="https://img.shields.io/badge/licencia-MIT-green" />
</p>

<p align="center">
  <img src="docs/media/heel.png" alt="Escora por manómetro" width="49%" />
  <img src="docs/media/converter.png" alt="Convertidor a Markdown" width="49%" />
</p>

Suite de utilidades para Windows, residente en la bandeja del sistema (al estilo PowerToys), pensada para el trabajo diario de un **agente marítimo**. Une en una sola aplicación Rust tres herramientas que antes iban por separado y les añade OCR local y traducción offline.

> **English summary.** AgentCompanion is a Windows tray suite written in Rust (Tauri 2 + Svelte 5) for a maritime shipping agent. It bundles six tools: a **ClipNotes** snippet launcher, a **hybrid translator** (online Google with no keys, offline OPUS-MT/CTranslate2 fallback), a **document → Markdown converter** (native readers plus local PaddleOCR via ONNX Runtime and pdfium, with optional [MarkItDown](https://github.com/microsoft/markitdown) as the primary engine), a **screen-region OCR** extractor, a **U-tube manometer heel calculator** and a **loading ETC calculator**. It ships as a per-machine **MSI that works offline**; the installer lets you pick which tools to install and can set up a local MarkItDown service. Spanish/English UI. Heavy native code runs in separate `ac-worker` processes so the tray app stays small and crash-isolated. Build: `cargo xtask fetch` → `cargo xtask build-worker --release` → `cd apps/desktop/ui && npm ci` → `npm run tauri build`. License: MIT; all dependencies are permissive (see `docs/model-licenses.md`).

## Módulos

| Módulo | Qué hace | Atajo por defecto |
|---|---|---|
| **ClipNotes** | Lanzador de snippets: carpeta de notas (`.txt`, `.md` y las extensiones que configure), búsqueda instantánea por nombre y contenido, clic = copiar al portapapeles, crear/editar/renombrar/eliminar (a la Papelera). | `Ctrl+Alt+N` |
| **Traductor** | Español ↔ inglés. Online por defecto con Google (sin claves ni configuración), con caída automática al motor offline (OPUS-MT sobre CTranslate2). Traduce también el texto seleccionado en cualquier app. | `Ctrl+Alt+T` (selección), `Ctrl+Alt+Shift+T` (ventana) |
| **Convertidor a Markdown** | PDF con capa de texto, DOCX, PPTX, XLSX/XLS/ODS, HTML, CSV, TXT, JSON, XML, EML y MSG → Markdown, en cola y sin red, con OCR local para PDF escaneados e imágenes. Usa [MarkItDown](https://github.com/microsoft/markitdown) como motor principal si está disponible. | `Ctrl+Alt+C` |
| **Extractor de pantalla** | Selección de una región de pantalla → OCR → portapapeles (opción "traducir"). | `Ctrl+Alt+O` |
| **Escora por manómetro** | Escora (inclinación transversal) a partir de las lecturas de babor y estribor de un manómetro de tubo en U. Dibujo animado del buque, transportador, grados, tangente y radianes. Expresiones en los campos (`40000+10000`). | `Ctrl+Alt+H` |
| **Calculadora ETC** | Tiempo estimado de finalización de carga, con intermedio, desatraque e inspección subacuática. Todas las constantes del cálculo son configurables (duración del paso, tiempo muerto base, pasos descontados hasta el intermedio, horas de desatraque e inspección) y pueden guardarse como predeterminados. | `Ctrl+Alt+E` |

El cálculo de ambas herramientas vive en el crate `ac-marine` (puro, con pruebas), y la interfaz solo lo muestra.

Todo funciona **sin internet**; el Traductor usa Google en línea cuando hay conexión y el motor offline como respaldo (ver *Uso del Traductor*). La interfaz está en **español e inglés**.

## Capturas

Todas las ventanas usan el tema oscuro de Windows 11. ClipNotes, el Traductor, la Escora y la ETC son ventanas emergentes sin marco que aparecen con su atajo y se ocultan al perder el foco (salvo que se fijen con la chincheta).

<table>
  <tr>
    <td width="50%"><img src="docs/media/heel.png" alt="Escora: vista del buque" /><br /><sub><b>Escora por manómetro</b>: dibujo del buque escorado, transportador y resultado en grados, minutos y tangente.</sub></td>
    <td width="50%"><img src="docs/media/heel-gauge.png" alt="Escora: vista del manómetro" /><br /><sub><b>Vista del manómetro</b>: niveles de babor y estribor en el tubo en U, con la distancia entre tubos.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/media/etc.png" alt="Calculadora ETC" /><br /><sub><b>Calculadora ETC</b>: hora estimada de fin de carga y cronología de intermedio, desatraque e inspección subacuática.</sub></td>
    <td><img src="docs/media/converter.png" alt="Convertidor a Markdown" /><br /><sub><b>Convertidor a Markdown</b>: cola de archivos con el motor usado en cada uno (MarkItDown u offline) y el OCR aplicado.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/media/translator.png" alt="Traductor" /><br /><sub><b>Traductor</b>: detección del idioma, motor en línea con respaldo offline.</sub></td>
    <td><img src="docs/media/clipnotes.png" alt="ClipNotes" width="60%" /><br /><sub><b>ClipNotes</b>: búsqueda por nombre y contenido, sin distinguir tildes.</sub></td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/media/settings.png" alt="Configuración, pestaña Herramientas" /><br /><sub><b>Configuración</b>: cada herramienta se activa o desactiva y tiene su propia pestaña de ajustes.</sub></td>
  </tr>
</table>

<sub>Capturas generadas con datos de ejemplo.</sub>

## Cómo funciona

```mermaid
flowchart LR
    subgraph App["agentcompanion.exe · bandeja (Tauri 2 + WebView2)"]
        UI["Ventanas Svelte 5<br/>ClipNotes · Traductor · Convertidor<br/>Escora · ETC · Configuración"]
        Core["Rust: atajos, bandeja,<br/>ajustes, ac-marine, ac-convert"]
        UI <--> Core
    end
    Core -- "JSONL stdin/stdout" --> OCR["ac-worker --role ocr<br/>pdfium + ONNX Runtime<br/>PaddleOCR PP-OCRv6"]
    Core -- "JSONL stdin/stdout" --> MT["ac-worker --role mt<br/>CTranslate2 · OPUS-MT"]
    Core -- "HTTP 127.0.0.1" --> MD["Servicio MarkItDown local<br/>Python 3.12 (opcional)"]
    Core -. "HTTPS, opcional" .-> G["Google Translate"]
```

- El proceso de bandeja no carga código nativo pesado: el OCR, el PDF y la traducción offline corren en procesos `ac-worker` aparte, que se arrancan al usarlos y se cierran solos tras un rato sin uso. Si uno falla, la app sigue funcionando.
- El servicio MarkItDown local solo se arranca cuando el Convertidor lo necesita, escucha únicamente en `127.0.0.1` y se cierra con la app. Si no está o no responde, el convertidor usa su motor offline.
- Los cálculos de Escora y ETC viven en el crate `ac-marine`, sin interfaz y con pruebas.

## Instalación

1. Descargue `AgentCompanion_<versión>_x64_es-ES.msi` (o `en-US`) desde [Releases](https://github.com/YamithR/AgentCompanion/releases/latest) y ejecútelo.
2. En **Personalizar**, elija las herramientas que quiere instalar. La opción **Servicio MarkItDown** (dentro de Convertidor) descarga Python 3.12 y MarkItDown durante la instalación, así que necesita internet; sin conexión la instalación termina igual y el convertidor usa su motor offline. Si falla, el motivo queda en `%ProgramData%\AgentCompanion\markitdown\setup.log`.
3. AgentCompanion queda en la bandeja del sistema. El arranque con Windows se activa en *Configuración → General*. Las herramientas se pueden activar o desactivar después en *Configuración → Herramientas*.

El MSI no está firmado todavía, así que Windows SmartScreen puede pedir confirmación (*Más información → Ejecutar de todas formas*).

## Estado y hoja de ruta

Cada fase termina con un MSI instalable.

| Fase | Contenido | Versión | Estado |
|---|---|---|---|
| 1 | Fundación: workspace, `ac-core`, app Tauri con bandeja, single-instance, autoarranque, Configuración y Acerca de, i18n es/en, `xtask fetch` / `build-worker`, CI con MSI esqueleto. **Spike nativo:** worker con ort + oar-ocr + ct2rs + pdfium funcionando instalado desde el MSI en una VM limpia sin internet. | 0.1.0 | Hecha |
| 2 | ClipNotes con paridad completa + correcciones, búsqueda y CRUD, migración de la config antigua; diagnóstico y logs (ORT silenciado). | 0.1.1 | Hecha (pendiente de prueba manual sobre la instalación) |
| 3 | Traductor: motores online con cadena, timeout y *generation id*; motor offline en worker (CTranslate2); términos protegidos; historial; captura de selección. | 0.2.0 | Hecha (gates y pruebas en vivo; falta prueba manual de la matriz de apps y de la actualización 0.1.1 → 0.2.0) |
| 4 | Convertidor con texto nativo (PDF con capa de texto, Office, HTML, correo…), normalizador, cola, límites de seguridad. | 0.3.0 / 0.3.1 | Hecha en código y verificada en la app debug; falta prueba manual del MSI y el corpus dorado. 0.3.1 añade el atajo `Ctrl+Alt+C`, el aviso de archivos de más de 70 MiB y la confirmación al sobrescribir |
| 5 | OCR: PaddleEngine, páginas escaneadas/mixtas, imágenes embebidas, imágenes sueltas. | 0.4.0 | Hecha |
| 6 | Extractor de pantalla (overlay por monitor). Firma de código pendiente. | 0.5.0 / 0.5.1 | Hecha (falta la firma de código) |
| 6b | Escora por manómetro y Calculadora ETC como ventanas emergentes; MarkItDown como motor principal del convertidor, con servicio local opcional; herramientas a elegir en el instalador y en *Configuración*. | 0.6.0 | Hecha |
| 7 | Layout/tablas en escaneados, EPUB, DOC/PPT antiguos, adjuntos MSG recursivos, aviso de actualizaciones. | 1.1 | Pendiente |

## Uso de ClipNotes

1. La primera vez, la ventana pide **elegir la carpeta de notas** (o se toma la de ClipNotes-Windows si se importó su configuración). Se puede cambiar en *Configuración → ClipNotes*, junto con las extensiones visibles, "ocultar extensiones" y "siempre al frente".
2. Clic o `Enter` sobre una nota = copia su texto (sin espacios al principio/final) al portapapeles; se muestra "Copiado" y la ventana se oculta. `Enter` sobre una carpeta entra en ella.
3. Escribir en la caja de búsqueda filtra por nombre y por contenido en toda la biblioteca, sin distinguir mayúsculas ni tildes (`cafe` encuentra `café`). Los nombres que coinciden salen primero; las coincidencias de contenido muestran un fragmento.
4. Clic derecho: Copiar, Editar, Renombrar, Mostrar en el Explorador, Eliminar. El botón `+` crea nota o carpeta; el engranaje abre la configuración de ClipNotes.

Atajos dentro de la ventana:

| Tecla | Acción |
|---|---|
| `↑` `↓` / `RePág` `AvPág` | Mover la selección |
| `Enter` | Copiar la nota / entrar en la carpeta |
| `Esc` | Borrar la búsqueda; con la búsqueda vacía, ocultar la ventana |
| `Retroceso` (búsqueda vacía) / `Alt+←` | Subir a la carpeta padre (deshabilitado en la raíz) |
| `Ctrl+F` | Ir a la búsqueda |
| `Ctrl+N` / `Ctrl+Shift+N` | Nueva nota / nueva carpeta |
| `Ctrl+E` | Editar la nota seleccionada (en el editor: `Ctrl+S` guarda, `Esc` cierra) |
| `F2` | Renombrar |
| `Supr` (búsqueda vacía) | Eliminar (a la Papelera, con confirmación) |

Reglas de datos:

- **Nunca se borra de forma permanente**: eliminar envía el archivo o la carpeta a la Papelera de reciclaje.
- La navegación y todas las operaciones están **confinadas a la carpeta raíz** (incluidos `..`, junctions y enlaces simbólicos que apunten fuera).
- **Codificación:** se leen UTF-8 (con o sin BOM), UTF-16 LE/BE con BOM y, si el UTF-8 no es válido, Windows-1252. Al guardar se conserva la codificación y el salto de línea dominante (CRLF/LF) del archivo; si el texto no cabe en Windows-1252 se guarda como UTF-8 con BOM. Las notas nuevas se crean en UTF-8 con extensión `.txt` si el nombre no trae una extensión permitida.
- **Renombrar sobre un nombre existente:** nunca reemplaza nada en silencio. La app nombra el archivo que se perdería y solo reemplaza tras confirmarlo. Las carpetas no se reemplazan.
- Un archivo que no se puede decodificar sin pérdida se abre **solo lectura** (no se reescribe). Si la nota cambió en disco mientras se editaba, al guardar se avisa y se ofrece *Recargar* o *Sobrescribir*.
- Los archivos ocultos/de sistema, los que empiezan por `.` o `~$` y las extensiones no permitidas no se listan. Las notas de más de 2 MiB no se abren.
- El tamaño de la ventana se recuerda (se guarda una sola vez al ocultarla, no en cada redimensionado).

## Uso del Traductor

- **Motor en línea por defecto (Google):** la traducción usa el servicio de Google Translate (mismo endpoint que la versión original de NeoTraductor). **No necesita claves ni configuración.** El texto se envía a Google, así que **no es privado**; no lo use para datos que no pueda compartir con un tercero.
- **Respaldo offline:** si Google no responde a tiempo (6 s en total), devuelve un error, limita las peticiones o responde algo inválido, la traducción cae al motor offline (OPUS-MT sobre CTranslate2, en el proceso `ac-worker`), que traduce en el equipo, y se muestra un aviso. Tras un límite de peticiones (429) o un bloqueo (403) el Traductor no vuelve a usar Google durante 60 s.
- **Solo offline:** en *Configuración → Traductor*, el interruptor *Usar solo offline* impide cualquier envío a Google. Al actualizar desde 0.1.x la app muestra un aviso único para que lo revise.
- **Sin claves:** la versión 0.3.0 no usa ni pide claves de DeepL o Azure. Las que guardaba una versión anterior se borran al arrancar del Administrador de credenciales de Windows.
- **Servicio no oficial:** el endpoint de Google no es una API pública con contrato; puede cambiar, limitar o dejar de funcionar sin aviso. En ese caso el Traductor sigue funcionando offline.
- **Términos protegidos:** siglas como IMO, B/L, UN/LOCODE, ETA/ETB/NOR/SOF y los términos que añada usted se sustituyen por marcadores `<n>` antes de enviar el texto al motor, y se restauran después. Si el motor pierde un marcador, se reinserta por posición y se avisa.
- **Estructura:** saltos de línea, sangrías y viñetas se conservan; el texto se traduce por oraciones.
- **Historial:** cada traducción se guarda localmente en `%LOCALAPPDATA%\AgentCompanion\history\` (tamaño configurable). Un elemento restaurado que se truncó al guardarlo aparece marcado como *recortado*.
- **Traducir la selección** (`Ctrl+Alt+T`): captura el texto seleccionado de la app activa (UI Automation y, si no basta, el portapapeles, que se restaura después) y abre el Traductor junto al cursor. La captura se hace antes de mostrar ninguna ventana nuestra; una segunda pulsación en 600 ms se ignora.
- **Ventana** (`Ctrl+Alt+Shift+T`): muestra u oculta el Traductor. El tamaño de la ventana se recuerda.
- Si el motor offline no está disponible (modelos ausentes o worker desactivado tras fallos repetidos), la ventana lo indica y ofrece *Reiniciar motor offline*.

## Uso del Convertidor

Abra **Convertidor a Markdown** desde el menú de la bandeja y arrastre archivos o carpetas a la ventana (o use *Elegir archivos* / *Elegir carpeta*). Cada archivo genera un `.md` con el texto del documento; la cola muestra el estado de cada uno.

- **Formatos con texto nativo:** TXT, CSV, JSON, XML, HTML/HTM, DOCX, PPTX, XLSX, XLS, ODS, EML, MSG y PDF **con capa de texto**. Lo que no está en esta lista (por ejemplo, imágenes o `.exe`) se omite con el motivo «Formato no soportado».
- **OCR local (desde 0.4.0):** los PDF escaneados, las páginas sin capa de texto y las imágenes sueltas se reconocen en el equipo con PaddleOCR. El OCR de imágenes incrustadas en documentos de Office se activa aparte en la ventana. El informe de cada archivo indica qué páginas salieron de OCR.
- **Dónde se guarda:** junto al original, o en la carpeta que elija en *Configuración → Convertidor*. Los originales nunca se modifican.
- **MarkItDown (opcional, servicio propio).** Si en *Configuración → Convertidor* indica la dirección de un servicio con [MarkItDown](https://github.com/microsoft/markitdown) (ver `tools/markitdown-service/`), el convertidor lo usa como motor principal mientras responda. Sin conexión, o si falla con un archivo, usa el motor offline de siempre y lo indica en el informe. El interruptor de *Configuración* y el de la ventana del convertidor lo desactivan. Sin dirección configurada usa el servicio local que instala el MSI (opción «Servicio MarkItDown»: Python 3.12 + MarkItDown en `%ProgramData%\AgentCompanion\markitdown`, preparado con uv durante la instalación); si no está instalado, no se conecta con nada.
- **Herramientas a elegir.** El instalador muestra un árbol de características: ClipNotes, Traductor, Convertidor (con el servicio MarkItDown opcional), OCR de pantalla, Escora y ETC. Lo elegido se puede cambiar después en *Configuración → Herramientas*; cada herramienta tiene además su pestaña de ajustes. Una herramienta desactivada desaparece de la bandeja y libera su atajo.
- **Atajo:** `Ctrl+Alt+C` abre la ventana (igual que el elemento del menú de la bandeja). El atajo se cambia en *Configuración → Atajos*.
- **Nombres:** `notas.txt` → `notas.md`. Si ya existe, se usa `notas.txt.md` y después `notas.txt-2.md`. Con *Sobrescribir* activado se reemplaza el archivo existente; por defecto no se sustituye nada.
- **Sobrescribir con confirmación:** si un trabajo reemplazaría archivos existentes, antes de empezar la app los lista y pide confirmación.
- **Archivos grandes:** a partir de **70 MiB** (73 400 320 bytes) la app muestra antes de empezar la lista de archivos en riesgo, con su tamaño. Puede **continuar con todos**, **quitar** los de la lista (quedan como «Quitado de la cola») o **cancelar**. Los archivos ODS y XLS no tienen este aviso; el límite de 200 MiB sigue aplicando a todos los formatos.
- **Carpetas:** al soltar una carpeta se convierten sus archivos de primer nivel. Las subcarpetas solo se recorren con *Incluir subcarpetas*. Los enlaces simbólicos y los junctions no se siguen.
- **Errores por archivo:** cada fila fallida muestra el motivo (por ejemplo, documento dañado o protegido con contraseña, o «Supera un límite de seguridad»). *Reintentar* crea una fila nueva para ese archivo; la fila fallida queda visible.
- **Cancelar** detiene la cola: los archivos pendientes quedan «Omitido · Cancelado» y pueden reintentarse.
- **La ventana es persistente:** cerrarla o pulsar `Esc` la oculta y conserva la cola.

Límites de seguridad (todo documento se trata como no confiable):

| Concepto | Límite |
|---|---|
| Tamaño de cada archivo | 200 MiB |
| Archivos por trabajo | 5 000 |
| Entradas de un ZIP (DOCX, PPTX, XLSX, ODS) | 10 000 |
| Bytes descomprimidos de un ZIP | 512 MiB |
| XML o HTML anidado | 256 niveles |
| Hojas de cálculo | 10 millones de celdas de área |

Los DTD de XML (entidades externas) se rechazan y no hay acceso a red. Los documentos de Office se han probado con muestras generadas a mano; los documentos reales pueden tener estructuras que el convertidor aún no interpreta (se avisa en el informe del archivo cuando ocurre).

## Estructura del repositorio

```
crates/ac-core/          rutas, settings, logging, i18n, importación de la config de ClipNotes
crates/ac-clipnotes/     biblioteca de notas: listado, lectura/escritura con codificación, búsqueda, CRUD confinado
crates/ac-convert/       convertidor sin red a Markdown: lectores por formato, modelo Doc, normalizador, límites
crates/ac-marine/        cálculos de Escora por manómetro y ETC (puros, con pruebas)
apps/desktop/src-tauri/  app de bandeja (Tauri 2)  — paquete `agentcompanion`
apps/desktop/ui/         frontend TypeScript + Vite + Svelte 5
apps/worker/             ac-worker.exe: roles `ocr` y `mt`, CLI `selftest` y `convert`
crates/ac-markitdown/     cliente HTTP del servicio MarkItDown (conversión principal cuando hay conexión)
tools/markitdown-service/ servicio Python propio que envuelve MarkItDown (opcional)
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
cargo deny check licenses bans sources   # cargo install cargo-deny --locked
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
| Claves antiguas de DeepL / Azure (versiones anteriores; se borran al arrancar) | Administrador de credenciales de Windows |
| Programa, DLL y modelos | `C:\Program Files\AgentCompanion\` (solo lectura; la app nunca escribe aquí) |

- Las notas de ClipNotes viven en la carpeta que elija el usuario; la app solo guarda su ruta en `settings.json`.
- Logs: por defecto `info` con ONNX Runtime en `warn`; la variable `AC_LOG` (sintaxis `tracing`, p. ej. `AC_LOG=debug`) lo cambia. *Acerca de → Copiar diagnóstico* copia las últimas 200 líneas de escritorio y 40 de workers.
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
