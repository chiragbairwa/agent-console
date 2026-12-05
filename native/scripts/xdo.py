#!/usr/bin/env python3
"""Drive an X display with XTest, for GUI checks on an isolated Xvfb display.

Usage: native/scripts/xdo.py --display :95 <command> [<command> ...]

Commands (run in order):
  move X Y            move the pointer
  click X Y [B]       click button B (1 left, 3 right; default 1)
  dclick X Y          double-click
  mclick X Y MODS     click with modifiers held, for example shift or ctrl+shift
  drag X1 Y1 X2 Y2    press at the first point, move in steps, release at the second point
  wheel X Y N [MODS]  scroll N steps (N < 0 scrolls up); MODS like ctrl or shift
  key COMBO           one key, for example Return, Escape, ctrl+a, shift+Escape, slash
  type TEXT           type the text (US layout)
  sleep S             wait S seconds
  shot FILE [X Y W H] save the screen, or a part of it, as PNG (needs Pillow)
"""

import argparse
import ctypes
import ctypes.util
import sys
import time

x11 = ctypes.CDLL(ctypes.util.find_library("X11") or "libX11.so.6")
xtst = ctypes.CDLL(ctypes.util.find_library("Xtst") or "libXtst.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XDefaultRootWindow.restype = ctypes.c_ulong
x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
x11.XDefaultScreen.argtypes = [ctypes.c_void_p]
x11.XDisplayWidth.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XDisplayHeight.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XStringToKeysym.restype = ctypes.c_ulong
x11.XStringToKeysym.argtypes = [ctypes.c_char_p]
x11.XKeysymToKeycode.restype = ctypes.c_ubyte
x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
x11.XKeycodeToKeysym.restype = ctypes.c_ulong
x11.XKeycodeToKeysym.argtypes = [ctypes.c_void_p, ctypes.c_ubyte, ctypes.c_int]
xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]


class XImage(ctypes.Structure):
    _fields_ = [
        ("width", ctypes.c_int), ("height", ctypes.c_int), ("xoffset", ctypes.c_int),
        ("format", ctypes.c_int), ("data", ctypes.c_void_p), ("byte_order", ctypes.c_int),
        ("bitmap_unit", ctypes.c_int), ("bitmap_bit_order", ctypes.c_int), ("bitmap_pad", ctypes.c_int),
        ("depth", ctypes.c_int), ("bytes_per_line", ctypes.c_int), ("bits_per_pixel", ctypes.c_int),
        ("red_mask", ctypes.c_ulong), ("green_mask", ctypes.c_ulong), ("blue_mask", ctypes.c_ulong),
        ("obdata", ctypes.c_void_p),
        ("destroy_image", ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p)),
        ("funcs", ctypes.c_void_p * 5),
    ]


x11.XGetImage.restype = ctypes.POINTER(XImage)
x11.XGetImage.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
                          ctypes.c_uint, ctypes.c_uint, ctypes.c_ulong, ctypes.c_int]

MODS = {"ctrl": "Control_L", "shift": "Shift_L", "alt": "Alt_L", "super": "Super_L"}
NAMES = {" ": "space", "/": "slash", "@": "at", ".": "period", ",": "comma", "-": "minus",
         "_": "underscore", ":": "colon", ";": "semicolon", "'": "apostrophe", '"': "quotedbl",
         "!": "exclam", "?": "question", "\n": "Return", "(": "parenleft", ")": "parenright",
         "=": "equal", "+": "plus", "#": "numbersign", "~": "asciitilde", "*": "asterisk"}


class X:
    def __init__(self, display):
        self.d = x11.XOpenDisplay(display.encode())
        if not self.d:
            sys.exit(f"cannot open display {display}")
        self.root = x11.XDefaultRootWindow(self.d)
        s = x11.XDefaultScreen(self.d)
        self.w, self.h = x11.XDisplayWidth(self.d, s), x11.XDisplayHeight(self.d, s)

    def sync(self, pause=0.03):
        x11.XSync(self.d, 0)
        time.sleep(pause)

    def move(self, x, y):
        xtst.XTestFakeMotionEvent(self.d, -1, int(x), int(y), 0)
        self.sync()

    def button(self, b, down):
        xtst.XTestFakeButtonEvent(self.d, b, 1 if down else 0, 0)
        self.sync()

    def click(self, x, y, b=1):
        self.move(x, y)
        self.button(b, True)
        self.button(b, False)

    def dclick(self, x, y):
        self.move(x, y)
        for _ in range(2):
            xtst.XTestFakeButtonEvent(self.d, 1, 1, 0)
            xtst.XTestFakeButtonEvent(self.d, 1, 0, 0)
            x11.XSync(self.d, 0)
            time.sleep(0.05)

    def mclick(self, x, y, mods):
        held = [self.code(MODS[m])[0] for m in mods.split("+") if m]
        for m in held:
            xtst.XTestFakeKeyEvent(self.d, m, 1, 0)
        self.sync()
        self.click(x, y)
        for m in reversed(held):
            xtst.XTestFakeKeyEvent(self.d, m, 0, 0)
        self.sync()

    def drag(self, x1, y1, x2, y2, steps=12):
        self.move(x1, y1)
        self.button(1, True)
        for i in range(1, steps + 1):
            self.move(x1 + (x2 - x1) * i / steps, y1 + (y2 - y1) * i / steps)
        self.button(1, False)

    def code(self, name):
        sym = x11.XStringToKeysym(name.encode())
        c = x11.XKeysymToKeycode(self.d, sym)
        if not c:
            sys.exit(f"no key for {name}")
        # A symbol on the second level needs Shift.
        shift = x11.XKeycodeToKeysym(self.d, c, 0) != sym and x11.XKeycodeToKeysym(self.d, c, 1) == sym
        return c, shift

    def key(self, combo):
        parts = combo.split("+") if combo != "+" else ["plus"]
        mods = [MODS[p.lower()] for p in parts[:-1]]
        c, shift = self.code(parts[-1])
        if shift and "Shift_L" not in mods:
            mods.append("Shift_L")
        held = [self.code(m)[0] for m in mods]
        for m in held:
            xtst.XTestFakeKeyEvent(self.d, m, 1, 0)
        xtst.XTestFakeKeyEvent(self.d, c, 1, 0)
        xtst.XTestFakeKeyEvent(self.d, c, 0, 0)
        for m in reversed(held):
            xtst.XTestFakeKeyEvent(self.d, m, 0, 0)
        self.sync(0.02)

    def type(self, text):
        for ch in text:
            self.key(NAMES.get(ch, ch))

    def wheel(self, x, y, n, mods=""):
        self.move(x, y)
        held = [self.code(MODS[m])[0] for m in mods.split("+") if m]
        for m in held:
            xtst.XTestFakeKeyEvent(self.d, m, 1, 0)
        b = 4 if n < 0 else 5
        for _ in range(abs(n)):
            xtst.XTestFakeButtonEvent(self.d, b, 1, 0)
            xtst.XTestFakeButtonEvent(self.d, b, 0, 0)
            self.sync(0.02)
        for m in held:
            xtst.XTestFakeKeyEvent(self.d, m, 0, 0)
        self.sync()

    def shot(self, path, x=0, y=0, w=None, h=None):
        from PIL import Image
        w, h = w or self.w, h or self.h
        img = x11.XGetImage(self.d, self.root, x, y, w, h, ctypes.c_ulong(-1).value, 2)
        im = img.contents
        data = ctypes.string_at(im.data, im.bytes_per_line * im.height)
        Image.frombuffer("RGBX", (w, h), data, "raw", "BGRX", im.bytes_per_line, 1).convert("RGB").save(path)
        im.destroy_image(ctypes.cast(img, ctypes.c_void_p))


def main():
    ap = argparse.ArgumentParser(usage=__doc__)
    ap.add_argument("--display", required=True)
    ap.add_argument("cmd", nargs=argparse.REMAINDER)
    a = ap.parse_args()
    x = X(a.display)
    arity = {"move": 2, "click": None, "dclick": 2, "mclick": 3, "drag": 4, "wheel": None, "key": 1,
             "type": 1, "sleep": 1, "shot": None}
    args = a.cmd
    i = 0
    while i < len(args):
        verb = args[i]
        if verb not in arity:
            sys.exit(f"unknown command {verb}")
        if verb == "click":
            n = 3 if i + 3 < len(args) and args[i + 3].isdigit() else 2
        elif verb == "wheel":
            n = 4 if i + 4 < len(args) and args[i + 4] not in arity else 3
        elif verb == "shot":
            n = 5 if i + 5 < len(args) and args[i + 2].lstrip("-").isdigit() else 1
        else:
            n = arity[verb]
        p = args[i + 1:i + 1 + n]
        i += 1 + n
        if verb == "move":
            x.move(*map(float, p))
        elif verb == "click":
            x.click(float(p[0]), float(p[1]), int(p[2]) if len(p) > 2 else 1)
        elif verb == "dclick":
            x.dclick(*map(float, p))
        elif verb == "mclick":
            x.mclick(float(p[0]), float(p[1]), p[2])
        elif verb == "drag":
            x.drag(*map(float, p))
        elif verb == "wheel":
            x.wheel(float(p[0]), float(p[1]), int(p[2]), p[3] if len(p) > 3 else "")
        elif verb == "key":
            x.key(p[0])
        elif verb == "type":
            x.type(p[0])
        elif verb == "sleep":
            time.sleep(float(p[0]))
        elif verb == "shot":
            x.shot(p[0], *map(int, p[1:]))


if __name__ == "__main__":
    main()
