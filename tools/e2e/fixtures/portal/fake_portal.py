"""A stand-in for the XDG desktop portal's file chooser, for the end-to-end test.

Usage: python3 -I fake_portal.py <bus address> <answer file>

Owns org.freedesktop.portal.Desktop on the private bus at <bus address> and serves
org.freedesktop.portal.FileChooser (version 4): OpenFile and SaveFile. Each request is
printed on stdout as one JSON line (method, title, options), and answered with the
answer file's JSON, {"response": <u>, "uris": [...]}, read at that moment; without the
file the request is answered as cancelled (response 1).

The Response signal is sent before the method's reply, as a real portal may do when
the user answers quickly: the browser must already be waiting for it. Prints "ready"
once it owns the name.
"""

import json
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
    try:
        with open(answer_file, encoding="utf-8") as f:
            data = json.load(f)
        return int(data["response"]), [str(u) for u in data.get("uris", [])]
    except FileNotFoundError:
        return 1, []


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

    def on_call(conn, sender, path, interface, method, params, invocation):
        _parent, title, options = params.unpack()
        print(json.dumps({"method": method, "title": title, "options": plain(options)}), flush=True)
        token = options.get("handle_token", "t")
        handle = f"{PATH}/request/{sender[1:].replace('.', '_')}/{token}"
        response, uris = answer(answer_file)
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
