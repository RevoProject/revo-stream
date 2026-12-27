#!/usr/bin/env python3
"""Saves a replay with a packaged engine.

  test-replay.py STAGE

STAGE is the portable tree, with the engine and revo-root. OBS writes replays
with a program of its own, which it looks for beside the engine.
"""
import importlib
import re
import sys
import tempfile
import time
from pathlib import Path

package = importlib.import_module("test-browser")


def check(engine, workdir):
    folder = workdir / "replays"
    folder.mkdir()
    settings = engine.snapshot()["settings"]
    settings["record_path"] = str(folder / "record.mp4")
    engine.command({"SaveSettings": {"settings": settings}})
    engine.command("StartObs")
    engine.command("StartReplay")
    time.sleep(4)
    engine.command("SaveReplay")

    def saved():
        engine.snapshot()
        return [file for file in folder.iterdir() if file.stat().st_size > 10_000]

    if not package.until(saved, 20):
        raise SystemExit(f"no replay was written: {[file.name for file in folder.iterdir()]}")
    engine.command("StopReplay")
    file = saved()[0]
    if b"ftyp" not in file.read_bytes()[:16]:
        raise SystemExit(f"{file.name} is not an MP4 file")
    print(f"  saved {file.name}, {file.stat().st_size} bytes")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    stage = Path(sys.argv[1]).resolve()
    if not any((stage / name).exists() for name in ("obs-ffmpeg-mux", "obs-ffmpeg-mux.exe")):
        raise SystemExit("obs-ffmpeg-mux is not beside the engine")
    workdir = Path(tempfile.mkdtemp(prefix="revo-replay-"))
    engine = package.PackagedEngine(stage, workdir)
    try:
        check(engine, workdir)
    except BaseException:
        lines = (workdir / "engine.log").read_text(encoding="utf-8", errors="replace").splitlines()
        print("\n".join([line for line in lines if not re.search("token", line, re.I)][-60:]),
              file=sys.stderr)
        raise
    finally:
        if engine.process.poll() is None:
            engine.process.kill()
    print("Replay test passed")


if __name__ == "__main__":
    main()
