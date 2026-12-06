#!/usr/bin/env python3
"""Answers "Open" to the browser's question about a local page from another program.

A start's local page (`file://` URL of an .html file) is always asked about before it
opens (docs/adr/0063-links-from-other-programs.md). The packaging tests start the
browser with one and answer the question as the user would, through the UI page's own
command over DevTools: usage `answer-link.py <devtools port> <path of the page>`. Exits
0 once the question about that path was answered, 1 after 60 s without one.

Standard library only: the test containers have Python but no WebSocket client.
"""

import base64
import json
import os
import socket
import struct
import sys
import time
import urllib.request

port, path = int(sys.argv[1]), sys.argv[2]
deadline = time.monotonic() + 60

# Waits for the question about `path`, answers Open, and says what the command returned.
SCRIPT = """new Promise((resolve) => {
  const tick = () => {
    const link = state.programLink;
    if (link && link.file === %s) {
      cefQuery({
        request: JSON.stringify({ cmd: "answer_program_link", id: link.id, open: true }),
        onSuccess: () => resolve("answered"),
        onFailure: (code, message) => resolve("error " + code + " " + message),
      });
    } else {
      setTimeout(tick, 200);
    }
  };
  tick();
})""" % json.dumps(path)


def ui_target():
    """The WebSocket address of the browser's UI page, once DevTools lists it."""
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=5) as r:
                for target in json.load(r):
                    if target.get("title") == "Browser UI":
                        return target["webSocketDebuggerUrl"]
        except OSError:
            pass
        time.sleep(1)
    sys.exit("error: the browser's UI page did not appear within 60 s")


def recv_exact(sock, n):
    data = b""
    while len(data) < n:
        chunk = sock.recv(n - len(data))
        if not chunk:
            raise ConnectionError("DevTools closed the connection")
        data += chunk
    return data


def send_text(sock, text):
    payload = text.encode()
    mask = os.urandom(4)
    header = bytes([0x81])
    if len(payload) < 126:
        header += bytes([0x80 | len(payload)])
    elif len(payload) < 1 << 16:
        header += bytes([0x80 | 126]) + struct.pack(">H", len(payload))
    else:
        header += bytes([0x80 | 127]) + struct.pack(">Q", len(payload))
    sock.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))


def recv_text(sock):
    """The next text message; DevTools sends unmasked, unfragmented frames."""
    while True:
        first, second = recv_exact(sock, 2)
        length = second & 0x7F
        if length == 126:
            length = struct.unpack(">H", recv_exact(sock, 2))[0]
        elif length == 127:
            length = struct.unpack(">Q", recv_exact(sock, 8))[0]
        payload = recv_exact(sock, length)
        if first & 0x0F == 0x1:
            return payload.decode()
        if first & 0x0F == 0x8:
            raise ConnectionError("DevTools closed the connection")


url = ui_target()
host_port, resource = url.removeprefix("ws://").split("/", 1)
host, _, ws_port = host_port.partition(":")
sock = socket.create_connection((host, int(ws_port)), timeout=60)
key = base64.b64encode(os.urandom(16)).decode()
sock.sendall(
    (
        f"GET /{resource} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\n"
        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    ).encode()
)
response = b""
while b"\r\n\r\n" not in response:
    response += recv_exact(sock, 1)
if b" 101 " not in response.split(b"\r\n", 1)[0]:
    sys.exit("error: DevTools refused the WebSocket connection")
remaining = max(1, int(deadline - time.monotonic()))
sock.settimeout(remaining)
send_text(
    sock,
    json.dumps(
        {
            "id": 1,
            "method": "Runtime.evaluate",
            "params": {"expression": SCRIPT, "awaitPromise": True, "returnByValue": True},
        }
    ),
)
try:
    while True:
        message = json.loads(recv_text(sock))
        if message.get("id") == 1:
            break
except socket.timeout:
    sys.exit(f"error: no question about {path} within 60 s")
value = message.get("result", {}).get("result", {}).get("value")
if value != "answered":
    sys.exit(f"error: the question could not be answered: {message}")
print(f"answered Open to the question about {path}")
