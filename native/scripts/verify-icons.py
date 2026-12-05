#!/usr/bin/env python3
"""Verify the PNG dimensions required for native app packaging."""
from pathlib import Path
from struct import unpack

assets = Path(__file__).resolve().parents[1] / "crates/ac-ui/assets"


def check_png(path, size):
    with path.open("rb") as png:
        header = png.read(24)
    assert header[:16] == b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR", path
    assert unpack(">II", header[16:24]) == (size, size), path


for size in (32, 256, 512):
    check_png(assets / f"icon-{size}.png", size)

iconset = assets / "AgentConsole.iconset"
for size in (16, 32, 128, 256, 512):
    check_png(iconset / f"icon_{size}x{size}.png", size)
    check_png(iconset / f"icon_{size}x{size}@2x.png", size * 2)

print("Verified three app icons and ten macOS iconset entries.")
