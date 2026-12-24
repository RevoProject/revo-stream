#!/usr/bin/env python3
"""Opens a web page and its developer tools in a packaged engine.

  test-browser.py STAGE

STAGE is the portable tree, with the engine and revo-root. The engine must know
the browser of OBS, run a script of the page, open the developer tools, and quit
by itself afterwards. Needs a desktop session, since the tools are a window.
"""
import ctypes
import functools
import http.server
import json
import os
import re
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from soak import PROTOCOL, Engine

MARK = "revo browser test"
PAGE = f"<!doctype html><title>test</title><script>throw new Error('{MARK}')</script>"


class PackagedEngine(Engine):
    """An engine reached over the endpoint it reports, as on Windows."""

    def __init__(self, stage, workdir):
        root, token = stage / "revo-root", secrets.token_hex(32)
        library = str(root / "core" / "lib")
        search = "PATH" if os.name == "nt" else "LD_LIBRARY_PATH"
        env = {**os.environ, "REVO_ROOT": str(root), "REVO_SECRET_STORE": "file",
               "REVO_DATA_DIR": str(workdir), "REVO_ENGINE_TOKEN": token,
               search: os.pathsep.join(filter(None, [library, os.environ.get(search)]))}
        endpoint = workdir / "endpoint"
        self.log = open(workdir / "engine.log", "w", encoding="utf-8")
        binary = stage / ("revo-engine.exe" if os.name == "nt" else "revo-engine")
        self.process = subprocess.Popen([str(binary), "--endpoint-file", str(endpoint)],
                                        stdout=self.log, stderr=self.log, env=env, cwd=stage)
        self.ids, self.frames, self.slowest = 0, 0, 0.0
        if not until(lambda: endpoint.exists() and endpoint.read_text().strip(), 30):
            raise SystemExit("the engine reported no endpoint")
        kind, address = endpoint.read_text().strip().split(":", 1)
        if kind == "tcp":
            host, port = address.rsplit(":", 1)
            self.socket = socket.create_connection((host, int(port)))
        else:
            self.socket = socket.socket(socket.AF_UNIX)
            self.socket.connect(address)
        self.socket.settimeout(60)
        self.send({"version": PROTOCOL, "token": token})
        welcome = self.receive()
        if "Accepted" not in json.dumps(welcome):
            raise SystemExit(f"the engine refused the handshake: {welcome}")

    def snapshot(self):
        return self.request(lambda i: {"RequestSnapshot": {"request_id": i}})["snapshot"]


def until(check, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if check():
            return True
        time.sleep(0.2)
    return False


def tools_window():
    """Whether a window of the developer tools is on the screen."""
    if os.name != "nt":
        found = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "DevTools"],
                               capture_output=True, text=True)
        return bool(found.stdout.strip())
    user, titles = ctypes.windll.user32, []

    @ctypes.WINFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)
    def visit(window, _):
        text = ctypes.create_unicode_buffer(200)
        user.GetWindowTextW(ctypes.c_void_p(window), text, 200)
        if user.IsWindowVisible(ctypes.c_void_p(window)):
            titles.append(text.value)
        return 1

    user.EnumWindows(visit, None)
    return any("DevTools" in title for title in titles)


def serve():
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(PAGE.encode())

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}/"


def check(engine, log):
    engine.command("StartObs")
    kinds = {kind["id"]: kind.get("plugin") for kind in engine.snapshot()["available_source_types"]}
    if kinds.get("browser_source") != "obs-browser":
        raise SystemExit(f"browser sources come from {kinds.get('browser_source')}")
    print("  the browser of OBS is loaded")

    engine.command({"AddSource": {"name": "page", "source_type": "browser_source"}})
    source = next(item["id"] for item in engine.snapshot()["source_items"] if item["name"] == "page")
    params = {"url": serve(), "width": "640", "height": "360"}
    engine.command({"UpdateSource": {"update": {
        "id": source, "name": "", "source_type": "", "params": params}}})
    if not until(lambda: MARK in log(), 40):
        raise SystemExit("the script of the page did not run")
    print("  a page is shown and its script ran")

    engine.command({"OpenDevTools": source})
    if not until(tools_window, 20):
        raise SystemExit("the developer tools did not open")
    print("  the developer tools are open")

    engine.command({"RemoveSource": source})
    if not until(lambda: not tools_window(), 10):
        raise SystemExit("the developer tools stayed open without their source")
    print("  they closed with their source")

    engine.socket.close()
    code = engine.process.wait(20)
    if code:
        raise SystemExit(f"the engine ended with {code}")
    print("  the engine quit by itself")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    workdir = Path(tempfile.mkdtemp(prefix="revo-browser-"))
    engine = PackagedEngine(Path(sys.argv[1]).resolve(), workdir)
    log = functools.partial((workdir / "engine.log").read_text, encoding="utf-8", errors="replace")
    try:
        check(engine, log)
    except BaseException:
        lines = [line for line in log().splitlines() if not re.search("token", line, re.I)]
        print("\n".join(lines[-60:]), file=sys.stderr)
        raise
    finally:
        if engine.process.poll() is None:
            engine.process.kill()
    print("Browser test passed")


if __name__ == "__main__":
    main()
