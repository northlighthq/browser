"""A stand-in for the XDG desktop portal's file chooser, for the end-to-end test.

Usage: python3 -I fake_portal.py <bus address> <answer file>

Owns org.freedesktop.portal.Desktop on the private bus at <bus address> and serves
org.freedesktop.portal.FileChooser (version 4): OpenFile and SaveFile. Each request is
printed on stdout as one JSON line (method, parent_window, title, options, sender), and
answered with the answer file's JSON, {"response": <u>, "uris": [...]}, read at that
moment; without the file the request is answered as cancelled (response 1). With
{"hold": true} the request is never answered, as a chooser the user leaves open; when a
caller with a request held leaves the bus (the portal then closes its dialog), a line
{"gone": <sender>} is printed.

The Response signal is sent before the method's reply, as a real portal may do when
the user answers quickly: the browser must already be waiting for it. Prints "ready"
once it owns the name.

Like xdg-desktop-portal (1.22 identifies the caller's app from the sender's process and
opens /proc/<pid>/root to do so), a request is refused with AccessDenied when the
calling process's /proc/<pid>/root cannot be opened: a non-dumpable caller, whose /proc
files belong to root, never gets a chooser. Such a request is printed as JSON with
"refused" in place of the title and options.
"""

import json
import os
import sys

from gi.repository import Gio, GLib

PATH = "/org/freedesktop/portal/desktop"
NAME = "org.freedesktop.portal.Desktop"
METHOD_ARGS = (
    "<arg type='s' name='parent_window' direction='in'/>"
    "<arg type='s' name='title' direction='in'/>"
    "<arg type='a{sv}' name='options' direction='in'/>"
    "<arg type='o' name='handle' direction='out'/>"
)
XML = f"""<node>
  <interface name='org.freedesktop.portal.FileChooser'>
    <method name='OpenFile'>{METHOD_ARGS}</method>
    <method name='SaveFile'>{METHOD_ARGS}</method>
    <property name='version' type='u' access='read'/>
  </interface>
</node>"""


def plain(value):
    """Options as JSON: byte arrays (`ay` paths) as text without their NUL."""
    if isinstance(value, dict):
        return {k: plain(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        if value and all(isinstance(b, int) for b in value) and value[-1] == 0:
            return bytes(value[:-1]).decode("utf-8", "replace")
        return [plain(v) for v in value]
    if isinstance(value, bytes):
        return value.rstrip(b"\0").decode("utf-8", "replace")
    return value


def answer(answer_file):
    """The answer to give now: (response, uris), or None to hold the request."""
    try:
        with open(answer_file, encoding="utf-8") as f:
            data = json.load(f)
    except FileNotFoundError:
        return 1, []
    if data.get("hold"):
        return None
    return int(data["response"]), [str(u) for u in data.get("uris", [])]


def main():
    address, answer_file = sys.argv[1], sys.argv[2]
    connection = Gio.DBusConnection.new_for_address_sync(
        address,
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        None,
        None,
    )
    info = Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0]
    held = set()

    def on_owner_changed(conn, sender, path, interface, signal, params):
        name, _old, new = params.unpack()
        if name in held and not new:
            held.discard(name)
            print(json.dumps({"gone": name}), flush=True)

    connection.signal_subscribe(
        "org.freedesktop.DBus",
        "org.freedesktop.DBus",
        "NameOwnerChanged",
        "/org/freedesktop/DBus",
        None,
        Gio.DBusSignalFlags.NONE,
        on_owner_changed,
    )

    def caller_refused(conn, sender):
        """Why the real portal would refuse the request of `sender`, or None."""
        reply = conn.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            GLib.Variant("(s)", (sender,)),
            GLib.VariantType.new("(u)"),
            Gio.DBusCallFlags.NONE,
            -1,
            None,
        )
        (pid,) = reply.unpack()
        try:
            fd = os.open(f"/proc/{pid}/root", os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
        except OSError:
            return f"Portal operation not allowed: Unable to open /proc/{pid}/root"
        os.close(fd)
        return None

    def on_call(conn, sender, path, interface, method, params, invocation):
        parent, title, options = params.unpack()
        refused = caller_refused(conn, sender)
        if refused:
            print(json.dumps({"method": method, "refused": refused}), flush=True)
            invocation.return_dbus_error("org.freedesktop.DBus.Error.AccessDenied", refused)
            return
        print(json.dumps({"method": method, "parent_window": parent, "title": title, "options": plain(options), "sender": sender}), flush=True)
        token = options.get("handle_token", "t")
        handle = f"{PATH}/request/{sender[1:].replace('.', '_')}/{token}"
        given = answer(answer_file)
        if given is None:
            held.add(sender)
            invocation.return_value(GLib.Variant("(o)", (handle,)))
            return
        response, uris = given
        results = {"uris": GLib.Variant("as", uris)} if response == 0 else {}
        conn.emit_signal(
            sender,
            handle,
            "org.freedesktop.portal.Request",
            "Response",
            GLib.Variant("(ua{sv})", (response, results)),
        )
        invocation.return_value(GLib.Variant("(o)", (handle,)))

    def on_get(conn, sender, path, interface, prop):
        return GLib.Variant("u", 4)

    connection.register_object(PATH, info, on_call, on_get, None)
    loop = GLib.MainLoop()
    Gio.bus_own_name_on_connection(
        connection,
        NAME,
        Gio.BusNameOwnerFlags.NONE,
        lambda *_: print("ready", flush=True),
        lambda *_: loop.quit(),
    )
    loop.run()


if __name__ == "__main__":
    main()
