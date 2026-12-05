#!/usr/bin/env python3
"""Measure key-to-pixel latency on an X display (use an isolated Xvfb display).

Usage: native/scripts/key-latency.py --display :99 [--samples 20] [--timeout 1.0]

The script moves the pointer to the screen centre and gives the window there the input focus.
For each sample it waits until the screen is still, sends one key with XTest, and reads the
screen until a pixel changes. The keys alternate between "x" and BackSpace, so the line does
not grow. It prints one JSON object with the samples in milliseconds and a summary.
"""

import argparse
import ctypes
import ctypes.util
import json
import statistics
import sys
import time

x11 = ctypes.CDLL(ctypes.util.find_library("X11") or "libX11.so.6")
xtst = ctypes.CDLL(ctypes.util.find_library("Xtst") or "libXtst.so.6")


class XImage(ctypes.Structure):
    _fields_ = [
        ("width", ctypes.c_int),
        ("height", ctypes.c_int),
        ("xoffset", ctypes.c_int),
        ("format", ctypes.c_int),
        ("data", ctypes.c_void_p),
        ("byte_order", ctypes.c_int),
        ("bitmap_unit", ctypes.c_int),
        ("bitmap_bit_order", ctypes.c_int),
        ("bitmap_pad", ctypes.c_int),
        ("depth", ctypes.c_int),
        ("bytes_per_line", ctypes.c_int),
        ("bits_per_pixel", ctypes.c_int),
        ("red_mask", ctypes.c_ulong),
        ("green_mask", ctypes.c_ulong),
        ("blue_mask", ctypes.c_ulong),
        ("obdata", ctypes.c_void_p),
        ("destroy_image", ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p)),
        ("funcs", ctypes.c_void_p * 5),
    ]


x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XDefaultRootWindow.restype = ctypes.c_ulong
x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
x11.XDefaultScreen.argtypes = [ctypes.c_void_p]
x11.XDisplayWidth.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XDisplayHeight.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XGetImage.restype = ctypes.POINTER(XImage)
x11.XGetImage.argtypes = [
    ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
    ctypes.c_uint, ctypes.c_uint, ctypes.c_ulong, ctypes.c_int,
]
x11.XFlush.argtypes = [ctypes.c_void_p]
x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XStringToKeysym.restype = ctypes.c_ulong
x11.XStringToKeysym.argtypes = [ctypes.c_char_p]
x11.XKeysymToKeycode.restype = ctypes.c_ubyte
x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
x11.XQueryPointer.argtypes = [
    ctypes.c_void_p, ctypes.c_ulong,
    ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_ulong),
    ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int),
    ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int),
    ctypes.POINTER(ctypes.c_uint),
]
x11.XSetInputFocus.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeMotionEvent.argtypes = [
    ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong,
]

ALL_PLANES = ctypes.c_ulong(-1).value
Z_PIXMAP = 2
REVERT_TO_PARENT = 2


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--display", required=True)
    ap.add_argument("--samples", type=int, default=20)
    ap.add_argument("--timeout", type=float, default=1.0)
    ap.add_argument("--still", type=float, default=0.15, help="seconds with no change before a key")
    a = ap.parse_args()

    dpy = x11.XOpenDisplay(a.display.encode())
    if not dpy:
        sys.exit(f"cannot open display {a.display}")
    root = x11.XDefaultRootWindow(dpy)
    scr = x11.XDefaultScreen(dpy)
    w, h = x11.XDisplayWidth(dpy, scr), x11.XDisplayHeight(dpy, scr)

    def grab():
        img = x11.XGetImage(dpy, root, 0, 0, w, h, ALL_PLANES, Z_PIXMAP)
        if not img:
            sys.exit("XGetImage failed")
        im = img.contents
        data = ctypes.string_at(im.data, im.bytes_per_line * im.height)
        im.destroy_image(ctypes.cast(img, ctypes.c_void_p))
        return data

    xtst.XTestFakeMotionEvent(dpy, -1, w // 2, h // 2, 0)
    x11.XSync(dpy, 0)
    rr, child = ctypes.c_ulong(), ctypes.c_ulong()
    i = [ctypes.c_int() for _ in range(4)]
    mask = ctypes.c_uint()
    x11.XQueryPointer(dpy, root, ctypes.byref(rr), ctypes.byref(child), *map(ctypes.byref, i), ctypes.byref(mask))
    if child.value:
        x11.XSetInputFocus(dpy, child.value, REVERT_TO_PARENT, 0)
    x11.XSync(dpy, 0)
    time.sleep(0.5)

    keys = [x11.XKeysymToKeycode(dpy, x11.XStringToKeysym(k)) for k in (b"x", b"BackSpace")]
    samples, unstable, timeouts = [], 0, 0
    for n in range(a.samples):
        end = time.monotonic() + 3.0
        base = grab()
        while True:
            time.sleep(a.still)
            now = grab()
            if now == base:
                break
            base = now
            if time.monotonic() > end:
                unstable += 1
                break
        code = keys[n % 2]
        t0 = time.perf_counter()
        xtst.XTestFakeKeyEvent(dpy, code, 1, 0)
        xtst.XTestFakeKeyEvent(dpy, code, 0, 0)
        x11.XFlush(dpy)
        while True:
            if grab() != base:
                samples.append(round((time.perf_counter() - t0) * 1000, 1))
                break
            if time.perf_counter() - t0 > a.timeout:
                timeouts += 1
                break
        time.sleep(0.2)

    t1 = time.perf_counter()
    grab_ms = None
    for _ in range(5):
        grab()
    grab_ms = round((time.perf_counter() - t1) / 5 * 1000, 1)
    out = {
        "display": a.display,
        "screen": [w, h],
        "samples_ms": samples,
        "timeouts": timeouts,
        "unstable": unstable,
        "grab_ms": grab_ms,
    }
    if samples:
        s = sorted(samples)
        out.update(
            min_ms=s[0],
            median_ms=statistics.median(s),
            p95_ms=s[min(len(s) - 1, int(round(0.95 * (len(s) - 1))))],
            max_ms=s[-1],
        )
    print(json.dumps(out))
    sys.exit(0 if samples and not timeouts else 1)


if __name__ == "__main__":
    main()
