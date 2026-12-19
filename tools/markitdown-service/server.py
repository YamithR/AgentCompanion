#!/usr/bin/env python3
"""Servicio HTTP mínimo que envuelve MarkItDown para AgentCompanion.

Protocolo (el mismo que habla `crates/ac-markitdown`):

  GET  /health   -> 200 {"status": "ok", "engine": "markitdown"}
  POST /convert  -> cuerpo = bytes crudos del archivo
                    cabecera X-Extension = extensión sin punto (pdf, docx, ...)
                    200 {"markdown": "..."}  |  4xx/5xx {"error": "..."}

Se escucha solo en 127.0.0.1 por defecto. Si lo expones en la red, ponlo detrás de un
proxy con autenticación: el servicio no tiene login. Los plugins de MarkItDown
(OCR por IA, etc.) quedan desactivados: solo convierte con los conversores locales.

Uso:
  python server.py                    # 127.0.0.1:8765
  python server.py --port 9000
  python server.py --parent-pid 1234  # termina cuando termina ese proceso (lo usa la app)
"""

from __future__ import annotations

import argparse
import io
import json
import re
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MAX_UPLOAD_BYTES = 50 * 1024 * 1024
EXTENSION_RE = re.compile(r"^[a-z0-9]{1,8}$")

# Un único conversor compartido. MarkItDown no se garantiza seguro entre hilos: serializamos.
_LOCK = threading.Lock()
_CONVERTER = None
_STREAM_INFO = None


def _load_markitdown() -> None:
    global _CONVERTER, _STREAM_INFO
    try:
        import markitdown
    except ImportError:
        sys.exit("Falta la librería markitdown: pip install -r requirements.txt")
    try:
        from markitdown import MarkItDown, StreamInfo
    except ImportError:
        version = getattr(markitdown, "__version__", "desconocida")
        sys.exit(
            f"markitdown {version} es demasiado antigua (hace falta 0.1 o superior). "
            f"Con Python {sys.version_info.major}.{sys.version_info.minor} pip no encuentra la versión actual: "
            "cree el entorno con Python 3.10-3.13 (p. ej. py -3.12 -m venv .venv) y reinstale requirements.txt."
        )
    _CONVERTER = MarkItDown(enable_plugins=False)
    _STREAM_INFO = StreamInfo


class Handler(BaseHTTPRequestHandler):
    server_version = "AgentCompanionMarkItDown/1"

    def _send(self, status: int, payload: dict) -> None:
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:  # noqa: N802 (nombre fijado por http.server)
        if self.path == "/health":
            self._send(200, {"status": "ok", "engine": "markitdown"})
        else:
            self._send(404, {"error": "no encontrado"})

    def do_POST(self) -> None:  # noqa: N802
        if self.path != "/convert":
            self._send(404, {"error": "no encontrado"})
            return
        try:
            length = int(self.headers.get("Content-Length", "-1"))
        except ValueError:
            length = -1
        if length < 0:
            self._send(411, {"error": "Content-Length requerido"})
            return
        if length > MAX_UPLOAD_BYTES:
            self._send(413, {"error": "archivo demasiado grande"})
            return

        data = self.rfile.read(length)
        if len(data) != length:
            self._send(400, {"error": "cuerpo incompleto"})
            return

        ext = (self.headers.get("X-Extension") or "").strip().lower().lstrip(".")
        stream_info = _STREAM_INFO(extension=f".{ext}") if EXTENSION_RE.match(ext) else None
        try:
            with _LOCK:
                result = _CONVERTER.convert_stream(io.BytesIO(data), stream_info=stream_info)
        except Exception as exc:  # noqa: BLE001 - cualquier fallo de conversión se devuelve como 422
            self._send(422, {"error": type(exc).__name__})
            return
        markdown = getattr(result, "markdown", None)
        if markdown is None:
            markdown = getattr(result, "text_content", "") or ""
        self._send(200, {"markdown": markdown})

    def log_message(self, format: str, *args) -> None:  # noqa: A002
        # Sin registro de peticiones: no queremos nombres de archivo ni contenidos en los logs.
        return


def _process_alive(pid: int) -> bool:
    """¿Sigue vivo el proceso `pid`? (Windows: OpenProcess + GetExitCodeProcess; otros: kill 0)."""
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes

        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel32.OpenProcess.restype = wintypes.HANDLE
        PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
        STILL_ACTIVE = 259
        handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            return False
        try:
            code = wintypes.DWORD()
            if not kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
                return False
            return code.value == STILL_ACTIVE
        finally:
            kernel32.CloseHandle(handle)
    import os

    try:
        os.kill(pid, 0)
    except OSError:
        return False
    return True


def _watch_parent(pid: int, interval: float = 2.0) -> None:
    """Hilo vigilante: si la app que lanzó el servicio termina (incluso de golpe), el servicio también."""
    import os
    import time

    while _process_alive(pid):
        time.sleep(interval)
    os._exit(0)


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description="Servicio MarkItDown para AgentCompanion")
    parser.add_argument("--host", default="127.0.0.1", help="interfaz de escucha (por defecto solo este equipo)")
    parser.add_argument("--port", type=int, default=8765, help="puerto (por defecto 8765)")
    parser.add_argument("--parent-pid", type=int, default=None, help="terminar cuando termine este proceso")
    args = parser.parse_args(argv)

    if args.parent_pid is not None:
        threading.Thread(target=_watch_parent, args=(args.parent_pid,), daemon=True).start()

    _load_markitdown()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"MarkItDown escuchando en http://{args.host}:{args.port}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
