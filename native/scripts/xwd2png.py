#!/usr/bin/env python3
"""Convert 24-bit or 32-bit TrueColor XWD screens (from `xwd -root`) to PNG. Needs Pillow.

Usage: native/scripts/xwd2png.py <file.xwd> [<file.xwd> ...]
"""

import struct
import sys

from PIL import Image

for path in sys.argv[1:]:
    data = open(path, "rb").read()
    head = struct.unpack(">25I", data[:100])
    header_size, width, height, bytes_per_line, ncolors = head[0], head[4], head[5], head[12], head[19]
    start = header_size + ncolors * 12
    pixels = data[start:start + bytes_per_line * height]
    image = Image.frombuffer("RGBX", (width, height), pixels, "raw", "BGRX", bytes_per_line, 1)
    out = path[:-4] + ".png"
    image.convert("RGB").save(out)
    print(out)
