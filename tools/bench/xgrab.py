#!/usr/bin/env python3
# Sends one real input event to an X display (XTEST) and then reads a rectangle of the
# composed screen as fast as it can, for surface-latency.mjs. Input and frames are
# timestamped with CLOCK_MONOTONIC, the clock of Chromium's trace events on Linux, so
# both can be put on one time line.
#
# Usage: python3 -I xgrab.py '<json>' with
#   display      X display name (":95")
#   region       [x, y, width, height] in screen pixels: the opened panel's whole box
#   inner        [x, y, width, height] in screen pixels within the region, compared with
#                the baseline (the panel without its rounded corners and edge)
#   exclude      list of [x, y, width, height] rectangles left out of both (what the
#                input itself changes, such as the row it lights up)
#   ground       [r, g, b]: the window background colour, which the surface shows
#                where it has nothing to draw
#   input        {"button": n, "x": x, "y": y} or {"key": "<keysym>"}; the pointer is
#                moved to (x, y) first when they are given
#   baseline_ms  how long the screen rests before the baseline is taken
#   duration_ms  how long the screen is read after the input
#
# Prints one JSON object: the input's time (t0 before it is sent, t1 after the flush),
# the baseline's time and, for every read, its time, the mean absolute difference from
# the baseline over the inner pixels (0-255), a CRC32 of the region's pixels and the
# fraction of the region's pixels that show the ground colour although they show
# another colour both before the input and in the last read (a flash of the plain
# surface). No pixels are written anywhere.

import ctypes
import json
import sys
import time
import zlib

import numpy as np

cfg = json.loads(sys.argv[1])

x11 = ctypes.CDLL("libX11.so.6")
xtst = ctypes.CDLL("libXtst.so.6")


class XImage(ctypes.Structure):
    # The leading fields of Xlib's XImage (X11/Xlib.h); the rest is not read.
    _fields_ = [
        ("width", ctypes.c_int),
        ("height", ctypes.c_int),
        ("xoffset", ctypes.c_int),
        ("format", ctypes.c_int),
        ("data", ctypes.POINTER(ctypes.c_ubyte)),
        ("byte_order", ctypes.c_int),
        ("bitmap_unit", ctypes.c_int),
        ("bitmap_bit_order", ctypes.c_int),
        ("bitmap_pad", ctypes.c_int),
        ("depth", ctypes.c_int),
        ("bytes_per_line", ctypes.c_int),
        ("bits_per_pixel", ctypes.c_int),
    ]


x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XDefaultRootWindow.restype = ctypes.c_ulong
x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
x11.XGetImage.restype = ctypes.POINTER(XImage)
x11.XGetImage.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
                          ctypes.c_uint, ctypes.c_uint, ctypes.c_ulong, ctypes.c_int]
x11.XDestroyImage.argtypes = [ctypes.POINTER(XImage)]
x11.XFlush.argtypes = [ctypes.c_void_p]
x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XStringToKeysym.restype = ctypes.c_ulong
x11.XStringToKeysym.argtypes = [ctypes.c_char_p]
x11.XKeysymToKeycode.restype = ctypes.c_ubyte
x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]

ALL_PLANES = 0xFFFFFFFF
Z_PIXMAP = 2

dpy = x11.XOpenDisplay(cfg["display"].encode())
if not dpy:
    sys.exit(f"cannot open display {cfg['display']}")
root = x11.XDefaultRootWindow(dpy)
rx, ry, rw, rh = cfg["region"]

keep = np.ones((rh, rw), dtype=bool)
for ex, ey, ew, eh in cfg.get("exclude", []):
    x0, y0 = max(ex - rx, 0), max(ey - ry, 0)
    x1, y1 = min(ex + ew - rx, rw), min(ey + eh - ry, rh)
    if x1 > x0 and y1 > y0:
        keep[y0:y1, x0:x1] = False
ix, iy, iw, ih = cfg["inner"]
mask = np.zeros((rh, rw), dtype=bool)
mask[max(iy - ry, 0):max(iy + ih - ry, 0), max(ix - rx, 0):max(ix + iw - rx, 0)] = True
mask &= keep
compared = int(mask.sum())
if compared == 0:
    sys.exit("every pixel of the inner region is excluded")
# X images are BGRX; the ground colour is given as RGB.
ground = np.array(cfg["ground"][::-1], dtype=np.int16)


def on_ground(px):
    return (np.abs(px.astype(np.int16) - ground).max(axis=2) <= 3) & keep


def now_us():
    return time.monotonic_ns() // 1000


def grab():
    img = x11.XGetImage(dpy, root, rx, ry, rw, rh, ALL_PLANES, Z_PIXMAP)
    if not img:
        sys.exit("XGetImage failed")
    i = img.contents
    if i.bits_per_pixel != 32:
        sys.exit(f"{i.bits_per_pixel} bits per pixel; only 32 is read")
    raw = ctypes.string_at(i.data, i.bytes_per_line * i.height)
    x11.XDestroyImage(img)
    rows = np.frombuffer(raw, dtype=np.uint8).reshape(rh, i.bytes_per_line // 4, 4)
    return rows[:, :rw, :3]


inp = cfg["input"]
if "x" in inp:
    xtst.XTestFakeMotionEvent(dpy, -1, int(inp["x"]), int(inp["y"]), 0)
    x11.XSync(dpy, 0)
time.sleep(cfg.get("baseline_ms", 300) / 1000)
base_px = grab()
base = base_px.astype(np.int16)
base_ground = on_ground(base_px)
t_base = now_us()

if "button" in inp:
    t0 = now_us()
    xtst.XTestFakeButtonEvent(dpy, int(inp["button"]), 1, 0)
    xtst.XTestFakeButtonEvent(dpy, int(inp["button"]), 0, 0)
else:
    code = x11.XKeysymToKeycode(dpy, x11.XStringToKeysym(inp["key"].encode()))
    if code == 0:
        sys.exit(f"no key code for {inp['key']}")
    t0 = now_us()
    xtst.XTestFakeKeyEvent(dpy, code, 1, 0)
    xtst.XTestFakeKeyEvent(dpy, code, 0, 0)
x11.XFlush(dpy)
t1 = now_us()

frames = []
grounds = []
end = t1 + int(cfg["duration_ms"]) * 1000
while True:
    t = now_us()
    if t > end:
        break
    px = grab()
    diff = np.abs(px.astype(np.int16) - base).max(axis=2)
    mean = float(diff[mask].mean())
    frames.append([t, round(mean, 3), zlib.crc32(np.ascontiguousarray(px).tobytes())])
    grounds.append(on_ground(px))

kept = int(keep.sum())
if grounds:
    plain = ~base_ground & ~grounds[-1]
    for frame, g in zip(frames, grounds):
        frame.append(round(float((g & plain).sum()) / kept, 4))

print(json.dumps({"t0": t0, "t1": t1, "baseline": t_base, "compared": compared, "frames": frames}))
