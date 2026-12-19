"""Pruebas del servicio sin instalar MarkItDown: se sustituye por un módulo falso.

    python -m unittest test_server -v
"""

from __future__ import annotations

import http.client
import json
import os
import subprocess
import sys
import threading
import types
import unittest
from http.server import ThreadingHTTPServer
from unittest import mock

import server


class _Result:
    def __init__(self, markdown: str) -> None:
        self.markdown = markdown


class _FakeMarkItDown:
    def __init__(self, enable_plugins: bool = False) -> None:
        self.enable_plugins = enable_plugins

    def convert_stream(self, stream, stream_info=None):
        data = stream.read()
        if data == b"BAD":
            raise ValueError("no se puede convertir")
        ext = getattr(stream_info, "extension", None)
        return _Result(f"# ok\next={ext}\nbytes={len(data)}")


class _FakeStreamInfo:
    def __init__(self, extension: str | None = None) -> None:
        self.extension = extension


def _fake_module(*, modern: bool = True, version: str = "0.1.7") -> types.ModuleType:
    mod = types.ModuleType("markitdown")
    mod.__version__ = version
    mod.MarkItDown = _FakeMarkItDown
    if modern:
        mod.StreamInfo = _FakeStreamInfo
    return mod


class LoadTests(unittest.TestCase):
    def test_old_markitdown_is_reported_with_its_version(self) -> None:
        with mock.patch.dict(sys.modules, {"markitdown": _fake_module(modern=False, version="0.0.2")}):
            with self.assertRaises(SystemExit) as cm:
                server._load_markitdown()
        self.assertIn("0.0.2", str(cm.exception))
        self.assertIn("demasiado antigua", str(cm.exception))

    def test_missing_markitdown_asks_to_install(self) -> None:
        with mock.patch.dict(sys.modules, {"markitdown": None}):
            with self.assertRaises(SystemExit) as cm:
                server._load_markitdown()
        self.assertIn("pip install -r requirements.txt", str(cm.exception))


class HttpTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with mock.patch.dict(sys.modules, {"markitdown": _fake_module()}):
            server._load_markitdown()
        cls.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        cls.port = cls.httpd.server_address[1]
        cls.thread = threading.Thread(target=cls.httpd.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.httpd.shutdown()
        cls.httpd.server_close()

    def _request(self, method: str, path: str, body: bytes | None = None, headers: dict | None = None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            resp = conn.getresponse()
            return resp.status, json.loads(resp.read().decode("utf-8"))
        finally:
            conn.close()

    def test_health(self) -> None:
        self.assertEqual(self._request("GET", "/health"), (200, {"status": "ok", "engine": "markitdown"}))

    def test_convert_passes_extension(self) -> None:
        status, body = self._request("POST", "/convert", b"%PDF-1.7", {"X-Extension": "PDF"})
        self.assertEqual(status, 200)
        self.assertIn("ext=.pdf", body["markdown"])
        self.assertIn("bytes=8", body["markdown"])

    def test_unsafe_extension_is_ignored(self) -> None:
        status, body = self._request("POST", "/convert", b"abc", {"X-Extension": "../../x"})
        self.assertEqual(status, 200)
        self.assertIn("ext=None", body["markdown"])

    def test_conversion_failure_is_422_without_details(self) -> None:
        status, body = self._request("POST", "/convert", b"BAD", {"X-Extension": "docx"})
        self.assertEqual((status, body), (422, {"error": "ValueError"}))

    def test_unknown_paths_are_404(self) -> None:
        self.assertEqual(self._request("GET", "/nope")[0], 404)
        self.assertEqual(self._request("POST", "/nope", b"x")[0], 404)

    def test_too_large_is_413(self) -> None:
        with mock.patch.object(server, "MAX_UPLOAD_BYTES", 4):
            status, _ = self._request("POST", "/convert", b"12345", {"X-Extension": "txt"})
        self.assertEqual(status, 413)


class ParentWatchTests(unittest.TestCase):
    def test_process_alive(self) -> None:
        self.assertTrue(server._process_alive(os.getpid()))
        child = subprocess.Popen([sys.executable, "-c", "pass"])
        child.wait()
        self.assertFalse(server._process_alive(child.pid))

    def test_service_exits_when_parent_dies(self) -> None:
        # Un «padre» efímero; el servicio (con un markitdown falso) debe terminar solo tras su muerte.
        parent = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(1)"])
        code = (
            "import sys, types, server\n"
            "m = types.ModuleType('markitdown'); m.__version__ = 't'\n"
            "class M:\n"
            "    def __init__(self, enable_plugins=False): pass\n"
            "m.MarkItDown = M; m.StreamInfo = object\n"
            "sys.modules['markitdown'] = m\n"
            "server._watch_parent.__defaults__ = (0.2,)\n"
            f"server.main(['--port', '0', '--parent-pid', '{parent.pid}'])\n"
        )
        svc = subprocess.Popen([sys.executable, "-c", code], cwd=os.path.dirname(os.path.abspath(server.__file__)))
        try:
            self.assertEqual(svc.wait(timeout=20), 0)
        finally:
            parent.kill()
            svc.kill()


if __name__ == "__main__":
    unittest.main()
