# Servicio MarkItDown para AgentCompanion

Pequeño servidor HTTP que ejecuta [MarkItDown](https://github.com/microsoft/markitdown) (MIT) en tu equipo
o en un servidor propio. AgentCompanion lo usa como **motor principal** del convertidor cuando responde.
Si no hay conexión con el servicio, o falla con un archivo, el convertidor usa el motor **offline** de siempre.

## Cómo funciona en AgentCompanion

1. Al empezar un trabajo, AgentCompanion comprueba `GET /health` (3 s como máximo).
2. Si responde, cada archivo se envía a `POST /convert` y su Markdown se guarda como siempre.
3. Si no responde, el trabajo entero usa el convertidor offline, con el aviso «MarkItDown no responde».
4. Si una conversión concreta falla, ese archivo pasa al convertidor offline, con el aviso «MarkItDown falló».
5. Puedes desactivarlo en **Ajustes > Convertidor** (interruptor «MarkItDown como servicio principal») o solo para
   un trabajo desde la ventana del convertidor.

Sin dirección configurada, AgentCompanion usa el servicio local del instalador si está (ver abajo); si no, funciona
solo offline y no intenta conectar con nada.

## Con el instalador (recomendado)

El MSI tiene la opción **Herramientas › Convertidor a Markdown › Servicio MarkItDown**. Si está marcada, durante la
instalación:

1. Copia `server.py`, `requirements.txt`, `uv.exe` y `markitdown-setup.ps1` en `C:\Program Files\AgentCompanion\markitdown\`.
2. Con [uv](https://github.com/astral-sh/uv) descarga Python 3.12 y crea el entorno en
   `%ProgramData%\AgentCompanion\markitdown\` (Python, `.venv`, `ready.json` y `setup.log`).
3. Si algo falla (por ejemplo, sin Internet), la instalación termina igual y el convertidor usa el motor offline.
   El detalle queda en `%ProgramData%\AgentCompanion\markitdown\setup.log`; para reintentar, repare o reinstale.

Con la **dirección del servicio vacía** en Ajustes, AgentCompanion arranca ese servicio (oculto, en `127.0.0.1` y un
puerto libre) en el primer trabajo y lo detiene al salir. Sus errores van a `markitdown-service.log`, en la carpeta
de logs de la app. Desmarcar la opción o desinstalar borra la carpeta de `%ProgramData%`.

## Instalar y arrancar a mano

Requiere **Python 3.10 a 3.13**. Con Python 3.14 o superior `pip` no encuentra `onnxruntime` (dependencia de
MarkItDown 0.1) y acaba instalando MarkItDown 0.0.2, que no sirve: `server.py` lo detecta y avisa con la versión.
Con el lanzador de Python: `py -3.12 -m venv .venv`.

```powershell
cd tools\markitdown-service
python -m venv .venv
.\.venv\Scripts\Activate.ps1
pip install -r requirements.txt
python server.py
```

Por defecto escucha en `http://127.0.0.1:8765`. Para otro puerto: `python server.py --port 9000`.

En AgentCompanion: **Ajustes > Convertidor > Dirección del servicio** → `http://127.0.0.1:8765`, y pulsa
**Probar conexión**. Luego **Guardar**.

## Seguridad

- El servicio **no tiene autenticación**. Por defecto solo acepta conexiones de este equipo; no lo abras a la red
  sin un proxy con autenticación delante.
- Solo se usan los conversores locales de MarkItDown. Los plugins (OCR por IA u otros) están desactivados
  (`enable_plugins=False`), así que el contenido de los archivos no sale del equipo.
- Los archivos se procesan en memoria y no se guardan. El servicio no registra nombres de archivo ni contenido.
- Límite de envío: 50 MB por archivo.

## Protocolo

| Método | Ruta | Cuerpo / cabeceras | Respuesta |
|---|---|---|---|
| GET | `/health` | — | `200 {"status":"ok","engine":"markitdown"}` |
| POST | `/convert` | bytes crudos; `X-Extension: pdf` | `200 {"markdown":"..."}` o `4xx/5xx {"error":"..."}` |

## Pruebas

```powershell
python -m unittest test_server -v   # no necesita MarkItDown: usa un módulo falso
```

## Probar a mano

```powershell
curl.exe -s http://127.0.0.1:8765/health
curl.exe -s -H "X-Extension: docx" --data-binary "@C:\ruta\informe.docx" http://127.0.0.1:8765/convert
```
