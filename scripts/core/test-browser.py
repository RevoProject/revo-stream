#!/usr/bin/env python3
"""Opens a web page and its developer tools in a packaged engine.

  test-browser.py [--only-load] STAGE

STAGE is the portable tree, with the engine and revo-root. The engine must know
the browser of OBS, run a script of the page, pass clicks and keys to it, apply
CSS, block addresses, tell the shape of the pointer, go back and forward, open the developer
tools, and quit by itself afterwards. Needs a desktop session, since the
tools are a window. With --only-load it stops once the browser is loaded.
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
CLICKED, TYPED = "revo page clicked", "revo page typed a.b"
STYLED = "revo page styled"
AGENT = "revo page agent iPhone"
PAGE = f"""<!doctype html><title>test</title><style>body {{ margin: 0; background: #fff }}
button {{ position: absolute; left: 40px; top: 40px; width: 80px; height: 40px }}
input {{ position: absolute; left: 40px; top: 120px; width: 200px }}
a {{ position: absolute; left: 40px; top: 200px; width: 80px; height: 40px; background: #ccc }}</style>
<button></button><input><a href="/other"></a><script>
const report = text => setTimeout(() => {{ throw new Error(text) }});
document.querySelector("button").onclick = () => report("{CLICKED}");
document.querySelector("input").onkeydown = event => {{
  if (event.key == "Enter") report("revo page typed " + event.target.value) }};
report("{MARK}");
if (navigator.userAgent.includes("iPhone")) report("{AGENT}");
const styled = setInterval(() => {{
  if (getComputedStyle(document.body).outlineWidth != "7px") return;
  clearInterval(styled); report("{STYLED}") }}, 200)</script>"""


# What the server was told, and asked for.
AGENTS, PATHS = [], []
# Pages besides PAGE, by their path.
PAGES = {}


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
            AGENTS.append(self.headers.get("User-Agent", ""))
            PATHS.append(self.headers.get("Host", "").split(":")[0] + self.path)
            if self.path == "/moved":
                self.send_response(302)
                self.send_header("Location", f"http://b.localhost:{server.server_port}/blocked-moved")
                self.end_headers()
                return
            if self.path == "/other":
                time.sleep(1.5)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(PAGES.get(self.path, PAGE).encode())

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}/"


def interact(engine, source, log):
    """Works in the page as the interaction window does."""
    def ask(request, **values):
        reply = engine.request(
            lambda i: {request: {"request_id": i, "source_id": source, **values}})
        return reply.get("state") or reply.get("size")

    def click(x, y):
        for kind, buttons in (("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)):
            ask("InteractMouse", kind=kind, x=x, y=y, button="left", buttons=buttons,
                click_count=1, delta_x=0, delta_y=0)

    ask("InteractOpen")
    if not until(lambda: ask("InteractFrame") == (640, 360), 10):
        raise SystemExit("the page sends no pictures to the interaction window")
    # Chromium ignores clicks until a new page has settled.
    if not until(lambda: click(80, 60) or CLICKED in log(), 10):
        raise SystemExit("the page did not get the click")
    click(100, 130)
    for key in ("a", ".", "b", "enter"):
        text = key if len(key) == 1 else ""
        for kind in ("char" if text else "keyDown", "keyUp"):
            ask("InteractKey", kind=kind, key=key, code="", key_code=0,
                text=text if kind == "char" else "")
    if not until(lambda: TYPED in log(), 10):
        raise SystemExit("the page did not get the typed text")
    print("  the page can be clicked and typed into")

    def points(y, shape):
        ask("InteractMouse", kind="mouseMoved", x=80, y=y, button="left", buttons=0,
            click_count=0, delta_x=0, delta_y=0)
        return ask("InteractState")["cursor"] == shape

    for y, shape, place in ((130, 3, "text"), (220, 2, "a link"), (320, 0, "nothing")):
        if not until(lambda: points(y, shape), 5):
            raise SystemExit(f"the pointer has the wrong shape over {place}")
    print("  the pointer has the shape the page wants")

    def history():
        state = ask("InteractState")
        return state["can_go_back"], state["can_go_forward"]

    if history() != (False, False):
        raise SystemExit("the page has a history from the start")
    click(80, 220)
    if not until(lambda: ask("InteractState")["loading"], 1.4):
        raise SystemExit("a slow page does not say that it is loading")
    if not until(lambda: history() == (True, False), 10):
        raise SystemExit("a followed link is not in the history")
    if not until(lambda: not ask("InteractState")["loading"], 10):
        raise SystemExit("a loaded page says that it is loading")
    ask("InteractNavigate", forward=False)
    if not until(lambda: history() == (False, True), 10):
        raise SystemExit("the page did not go back")
    ask("InteractNavigate", forward=True)
    if not until(lambda: history() == (True, False), 10):
        raise SystemExit("the page did not go forward")
    engine.send({"InteractClose": {"source_id": source}})
    print("  it goes back and forward")


def block(engine, source, address, workdir):
    """Loads a page whose requests are partly blocked, by the list and a file."""
    port = address.rsplit(":", 1)[1].strip("/")
    wanted = ["localhost/open", "a.localhost/open", "c.localhost/open", "localhost/part/open"]
    refused = ["b.localhost/listed", "x.d.localhost/below", "e.localhost/from-file",
               "f.localhost/from-hosts", "g.localhost/from-url", "localhost/part/ads/1"]
    urls = [f"http://{item.replace('/', f':{port}/', 1)}" for item in [*refused, *wanted]]
    script = "".join(f"<img src='{url}'>" for url in [*urls, f"http://localhost:{port}/moved"])
    script += f"""<script>fetch("http://b.localhost:{port}/blocked-fetch", {{mode: "no-cors"}}).catch(() => 0);
setTimeout(() => fetch("http://localhost:{port}/done", {{mode: "no-cors"}}), 1500)</script>"""
    PAGES["/blocks"], names = script, workdir / "names.txt"
    PAGES["/list"] = "# a list\ng.localhost\n"
    names.write_text("# names\r\ne.localhost\r\n0.0.0.0 localhost f.localhost # one\r\n", encoding="utf-8")
    params = {"revo_blocked": "b.localhost\n*.d.localhost\nhttp://localhost/part/ads\n",
              "revo_blocked_file": str(names),
              "revo_blocked_url": address + "list", "url": address + "blocks"}
    PATHS.clear()
    engine.command({"UpdateSource": {"update": {
        "id": source, "name": "", "source_type": "", "params": params}}})
    if not until(lambda: "localhost/done" in PATHS, 20):
        raise SystemExit("the page with blocked addresses did not load")
    missing = [item for item in [*wanted, "localhost/moved"] if item not in PATHS]
    loaded = [item for item in PATHS if item in refused or "/blocked-" in item]
    if missing or loaded:
        raise SystemExit(f"blocked by mistake: {missing}; loaded though blocked: {loaded}")
    print("  blocked addresses are not loaded, others are")

    # The server answers with a page, which is no list.
    PATHS.clear()
    engine.command({"UpdateSource": {"update": {"id": source, "name": "", "source_type": "",
                                                "params": {"revo_blocked_url": address + "no-list"}}}})
    if not until(lambda: "localhost/done" in PATHS, 20):
        raise SystemExit("a list that cannot be loaded keeps the page away")
    print("  the page is shown without a list that cannot be loaded")


def check(engine, log, workdir, only_load):
    engine.command("StartObs")
    kinds = {kind["id"]: kind.get("plugin") for kind in engine.snapshot()["available_source_types"]}
    if kinds.get("browser_source") != "obs-browser":
        raise SystemExit(f"browser sources come from {kinds.get('browser_source')}")
    print("  the browser of OBS is loaded")
    if only_load:
        return

    engine.command({"AddSource": {"name": "page", "source_type": "browser_source"}})
    source = next(item["id"] for item in engine.snapshot()["source_items"] if item["name"] == "page")
    address = serve()
    params = {"url": address, "width": "640", "height": "360"}
    engine.command({"UpdateSource": {"update": {
        "id": source, "name": "", "source_type": "", "params": params}}})
    if not until(lambda: MARK in log(), 40):
        raise SystemExit("the script of the page did not run")
    print("  a page is shown and its script ran")

    interact(engine, source, log)

    css = "body {\n  outline: 7px solid red;\n}"
    engine.command({"UpdateSource": {"update": {
        "id": source, "name": "", "source_type": "", "params": {"css": css}}}})
    if not until(lambda: STYLED in log(), 20):
        raise SystemExit("the page does not use the CSS of its source")
    print("  the page uses the CSS of its source")

    engine.command({"UpdateSource": {"update": {"id": source, "name": "", "source_type": "",
                                                "params": {"revo_user_agent": "iphone"}}}})
    if not until(lambda: AGENT in log() and any("iPhone" in agent for agent in AGENTS), 20):
        raise SystemExit("the page does not see the chosen user agent")
    ask = lambda kind: engine.request(lambda i: {kind: {"request_id": i, "source_id": source}})
    ask("InteractOpen")
    if not until(lambda: not ask("InteractState")["state"]["can_go_back"], 5):
        raise SystemExit("the empty page before the first one is in the history")
    engine.send({"InteractClose": {"source_id": source}})
    print("  the page sees the chosen user agent")

    engine.command({"OpenDevTools": source})
    if not until(tools_window, 20):
        raise SystemExit("the developer tools did not open")
    print("  the developer tools are open")

    block(engine, source, address, workdir)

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
    arguments = [argument for argument in sys.argv[1:] if argument != "--only-load"]
    if len(arguments) != 1:
        raise SystemExit(__doc__)
    workdir = Path(tempfile.mkdtemp(prefix="revo-browser-"))
    engine = PackagedEngine(Path(arguments[0]).resolve(), workdir)
    log = functools.partial((workdir / "engine.log").read_text, encoding="utf-8", errors="replace")
    try:
        check(engine, log, workdir, "--only-load" in sys.argv)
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
