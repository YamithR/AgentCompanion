## Novedades

### Nuevas herramientas marítimas
- **Escora por manómetro** (`Ctrl+Alt+H`): calcula la escora del buque a partir de las lecturas de babor y estribor de un manómetro de tubo en U. Muestra el buque escorado o el manómetro, y da el resultado en grados, grados y minutos, tangente y desnivel. Los campos aceptan operaciones (`40000+10000`).
- **Calculadora ETC** (`Ctrl+Alt+E`): hora estimada de fin de carga, con la cronología de intermedio, desatraque e inspección subacuática. Todas las constantes del cálculo se pueden configurar y guardar como predeterminadas, y cada una muestra su valor original.
- Las dos son **ventanas emergentes flotantes**, como ClipNotes: aparecen con su atajo, se ocultan al perder el foco y se pueden fijar con la chincheta.

### Convertidor: MarkItDown como motor principal
- El convertidor usa [MarkItDown](https://github.com/microsoft/markitdown) cuando está disponible. Si no responde o falla con un archivo, usa el motor offline de siempre, y el informe indica qué motor convirtió cada archivo.
- El instalador puede montar un **servicio MarkItDown local** (Python 3.12 + MarkItDown, en `%ProgramData%\AgentCompanion\markitdown`). Solo se arranca cuando hace falta, escucha únicamente en `127.0.0.1` y se cierra con la app.
- MarkItDown se puede desactivar en *Configuración → Convertidor* o desde la propia ventana del convertidor.

### Instalación a medida
- El MSI muestra un **árbol de herramientas**: ClipNotes, Traductor, Convertidor (con el servicio MarkItDown opcional), OCR de pantalla, Escora y ETC. Instale solo lo que use.
- *Configuración* tiene una **pestaña por herramienta** y una pestaña **Herramientas** para activarlas o desactivarlas. Una herramienta desactivada desaparece de la bandeja y libera su atajo.

## Instalación

1. Descargue `AgentCompanion_0.6.0_x64_es-ES.msi` (español) o `AgentCompanion_0.6.0_x64_en-US.msi` (inglés).
2. En **Personalizar**, elija las herramientas.
3. **Servicio MarkItDown:** descarga Python y MarkItDown durante la instalación (unos 150 MB), así que necesita internet. Sin conexión, la instalación termina igual y el convertidor usa su motor offline. Si algo falla, el motivo queda en `%ProgramData%\AgentCompanion\markitdown\setup.log`.

Si actualiza desde 0.5.x, el instalador sustituye la versión anterior y conserva su configuración y sus notas.

> El MSI no está firmado. Windows SmartScreen puede pedir confirmación: *Más información → Ejecutar de todas formas*.

## Requisitos
- Windows 10 u 11 de 64 bits.
- Internet solo para el Traductor en línea y para instalar el servicio MarkItDown. Todo lo demás funciona sin conexión.

---

### English

**New:** two maritime tools, available as floating popups: a **U-tube manometer heel calculator** (`Ctrl+Alt+H`) and a **loading ETC calculator** (`Ctrl+Alt+E`, every constant configurable). **MarkItDown** is now the converter's primary engine, with automatic fallback to the offline converter. The installer can set up a **local MarkItDown service**, which needs internet during setup. The MSI now lets you **choose which tools to install**, and *Settings* has one tab per tool plus a Tools tab to switch them on or off. The MSI is unsigned, so SmartScreen may ask for confirmation.
