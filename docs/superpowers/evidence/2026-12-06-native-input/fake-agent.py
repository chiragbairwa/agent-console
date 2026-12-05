#!/usr/bin/python3
"""Capture bytes received by the fake agent's terminal."""
import os
from pathlib import Path
import select
import tty

root = Path(os.environ["PARITY_LAB"])
tty.setraw(0)
mode = None
with (root / "terminal.bin").open("ab", buffering=0) as capture:
    while True:
        requested_mode = (root / "paste-mode").read_bytes()
        if requested_mode != mode:
            mode = requested_mode
            os.write(1, b"\x1b[?2004" + mode + b"\r\nRaw capture ready (paste " + mode + b")\r\n")
            (root / "terminal-mode").write_bytes(mode)
        if select.select([0], [], [], 0.05)[0]:
            chunk = os.read(0, 4096)
            if not chunk:
                break
            capture.write(chunk)
