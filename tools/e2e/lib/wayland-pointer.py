#!/usr/bin/env python3
"""Pointer and keyboard input for a headless mutter (tools/e2e/wayland-drag.mjs).

Input goes through mutter's RemoteDesktop D-Bus interface on the private session bus
whose address is argv[1], so it reaches only that compositor's virtual seat, never the
desktop's. A RemoteDesktop session ends when its D-Bus client goes, so this process
stays up and reads one command per line from stdin, answering "ok" or "error <text>":

  move X Y        pointer to X, Y on the virtual monitor
  down / up       left button
  keydown SYM     X keysym (e.g. 0xffe3 for Control_L)
  keyup SYM

Positions are reached with relative motions from the top left corner, where a large
negative motion first parks the pointer: absolute motion needs a screen cast stream,
and with it a PipeWire node on the user's PipeWire.
"""
import sys
import time

from gi.repository import Gio, GLib

BTN_LEFT = 0x110
SERVICE = "org.gnome.Mutter.RemoteDesktop"
SESSION = "org.gnome.Mutter.RemoteDesktop.Session"

bus = Gio.DBusConnection.new_for_address_sync(
    sys.argv[1],
    Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
    None,
    None,
)


def call(path, iface, method, args=None, reply=None):
    return bus.call_sync(SERVICE, path, iface, method, args,
                         GLib.VariantType(reply) if reply else None,
                         Gio.DBusCallFlags.NONE, 5000, None)


# mutter's Wayland socket appears before it owns its D-Bus names.
for attempt in range(100):
    try:
        session = call("/org/gnome/Mutter/RemoteDesktop", SERVICE, "CreateSession", None, "(o)").unpack()[0]
        break
    except GLib.Error:
        if attempt == 99:
            raise
        time.sleep(0.1)
call(session, SESSION, "Start")


def relative(dx, dy):
    call(session, SESSION, "NotifyPointerMotionRelative", GLib.Variant("(dd)", (dx, dy)))


relative(-100000.0, -100000.0)
at = [0.0, 0.0]
print("ready", flush=True)
for line in sys.stdin:
    words = line.split()
    if not words:
        continue
    try:
        if words[0] == "move":
            x, y = float(words[1]), float(words[2])
            relative(x - at[0], y - at[1])
            at = [x, y]
        elif words[0] in ("down", "up"):
            call(session, SESSION, "NotifyPointerButton", GLib.Variant("(ib)", (BTN_LEFT, words[0] == "down")))
        elif words[0] in ("keydown", "keyup"):
            call(session, SESSION, "NotifyKeyboardKeysym", GLib.Variant("(ub)", (int(words[1], 0), words[0] == "keydown")))
        else:
            raise ValueError(f"unknown command {words[0]}")
        print("ok", flush=True)
    except (GLib.Error, ValueError, IndexError) as e:
        print(f"error {e}", flush=True)
call(session, SESSION, "Stop")
