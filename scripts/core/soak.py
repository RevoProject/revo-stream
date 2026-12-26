#!/usr/bin/env python3
"""Runs the real engine for a long time and watches for leaks.

  soak.py ENGINE ROOT [--minutes 480] [--workdir DIR] [--record]

ROOT is an OBS root as passed in REVO_ROOT. The engine runs in --workdir (a new
temporary directory by default) and keeps secrets in a file there, so neither
the user's data nor their password store is touched. Preview frames are pulled
and scenes are edited all the time; --record also records and rotates files.

Fails when the engine dies, when a request takes over 5 s, or when memory or
open files keep growing after the warm-up. Linux only.
"""
import argparse
import json
import os
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# Read from the source so it never goes stale.
PROTOCOL = int(
    re.search(
        r"PROTOCOL_VERSION: u32 = (\d+);",
        (Path(__file__).resolve().parents[2] / "crates/revo-core/src/wire.rs").read_text(),
    ).group(1)
)


class Engine:
    def __init__(self, binary, root, workdir):
        ours, theirs = socket.socketpair()
        env = {**os.environ, "REVO_ROOT": str(root), "REVO_SECRET_STORE": "file",
               "REVO_DATA_DIR": str(workdir)}
        self.log = open(workdir / "engine.log", "w")
        self.process = subprocess.Popen([binary, "--inherited"], stdin=theirs, stdout=self.log,
                                        stderr=self.log, env=env, cwd=workdir)
        theirs.close()
        self.socket, self.ids, self.frames, self.slowest = ours, 0, 0, 0.0
        ours.settimeout(60)
        self.send({"version": PROTOCOL, "token": None})
        self.receive()

    def send(self, message):
        data = json.dumps(message).encode()
        self.socket.sendall(struct.pack("<I", len(data)) + data)

    def exactly(self, count):
        data = bytearray()
        while len(data) < count:
            part = self.socket.recv(min(count - len(data), 1 << 20))
            if not part:
                raise EOFError("the engine closed the connection")
            data += part
        return bytes(data)

    def receive(self):
        head = self.exactly(4)
        if head == b"RVPF":
            rest = self.exactly(20)
            request, width, height, length = struct.unpack("<QIII", rest)
            self.exactly(length)
            self.frames += 1
            return {"Picture": {"request_id": request, "size": (width, height)}}
        return json.loads(self.exactly(struct.unpack("<I", head)[0]))

    def request(self, build):
        self.ids += 1
        wanted, started = self.ids, time.monotonic()
        self.send(build(wanted))
        while True:
            for body in self.receive().values():
                if isinstance(body, dict) and body.get("request_id") == wanted:
                    self.slowest = max(self.slowest, time.monotonic() - started)
                    return body

    def command(self, command):
        body = self.request(lambda i: {"Command": {"request_id": i, "command": command}})
        if "Err" in body.get("result", {}):
            raise RuntimeError(f"{command}: {body['result']['Err']}")

    def usage(self):
        proc = Path(f"/proc/{self.process.pid}")
        resident = int((proc / "statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE")
        return resident / 2**20, len(list((proc / "fd").iterdir()))


def grew(values, ratio, slack):
    """Whether the last third is clearly above the second third."""
    third = len(values) // 3
    if third < 3:
        return False
    middle, last = values[third:2 * third], values[2 * third:]
    return sum(last) / len(last) > sum(middle) / len(middle) * ratio + slack


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("engine")
    parser.add_argument("root")
    parser.add_argument("--minutes", type=float, default=480)
    parser.add_argument("--workdir")
    parser.add_argument("--record", action="store_true")
    options = parser.parse_args()
    workdir = Path(options.workdir or tempfile.mkdtemp(prefix="revo-soak-"))
    engine = Engine(os.path.abspath(options.engine), os.path.abspath(options.root), workdir)
    # Recordings belong here too, not in the user's video folder.
    state = engine.request(lambda i: {"RequestSnapshot": {"request_id": i}})
    settings = state["snapshot"]["settings"]
    settings["record_path"] = str(workdir / "soak.mkv")
    engine.command({"SaveSettings": {"settings": settings}})
    engine.command("StartObs")
    engine.slowest = 0.0
    engine.send({"SetPreviewSize": {"width": 1280, "height": 720, "interval_ms": 66}})
    memory, files, rounds = [], [], 0
    deadline = time.monotonic() + options.minutes * 60
    interval = max(options.minutes * 60 / 120, 1)
    report = time.monotonic()
    try:
        while time.monotonic() < deadline:
            rounds += 1
            if options.record and rounds % 50 == 1:
                engine.command("StartRecording")
            engine.command({"AddSource": {"name": "soak", "source_type": "color_source_v3"}})
            for percent in (20, 80):
                engine.command({"SetSourceVolume": {"id": "soak", "percent": percent}})
            engine.command({"AddScene": "soak scene"})
            time.sleep(0.1)
            engine.request(lambda i: {"RequestSnapshot": {"request_id": i}})
            engine.command({"RemoveScene": "soak scene"})
            engine.command({"RemoveSource": "soak"})
            if options.record and rounds % 50 == 0:
                engine.command("StopRecording")
                for old in sorted(workdir.rglob("*.m[kp][v4]"))[:-2]:
                    old.unlink()
            if time.monotonic() >= report:
                report += interval
                used, descriptors = engine.usage()
                memory.append(used)
                files.append(descriptors)
                print(f"{rounds} rounds, {engine.frames} frames, {used:.0f} MiB, "
                      f"{descriptors} files, slowest {engine.slowest:.2f} s", flush=True)
    except (EOFError, OSError, RuntimeError) as error:
        print(f"FAILED: {error!r}; exit status {engine.process.poll()}; see {workdir}")
        engine.process.kill()
        return 1
    engine.request(lambda i: {"Shutdown": {"request_id": i}})
    problems = []
    if engine.process.wait(60) != 0:
        problems.append("the engine did not exit cleanly")
    if grew(memory, 1.05, 4):
        problems.append("memory keeps growing")
    if grew(files, 1.0, 2):
        problems.append("open files keep growing")
    if engine.slowest > 5:
        problems.append("a request took too long")
    print("FAILED: " + ", ".join(problems) if problems else "OK", f"({workdir})")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
