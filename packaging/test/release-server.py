#!/usr/bin/env python3
"""The AppImage container test's release host, on 127.0.0.1: usage
`release-server.py <directory> <port>`.

It serves the directory as `python3 -m http.server` does (`current` is a link to the
case being served) and redirects as the project's hosts do (ADR 0068):

- `/download/v<version>/<file>`, the release files' address of the updater's test
  source, answers 302 to `/assets/<file>?sig=test`, which answers 302 to
  `/current/<file>`: two hops, as GitHub's download and asset hosts take, and a 404
  when the file's name does not carry the version, so the address is checked too;
- while `current` points at `moved`, the manifest's address answers 302 to the `good`
  case's manifest, which the updater must refuse to follow.

Standard library only, like the test containers.
"""

import http.server
import os
import sys

ROOT = sys.argv[1]
PORT = int(sys.argv[2])
ORIGIN = f"http://127.0.0.1:{PORT}"


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=ROOT, **kwargs)

    def redirect(self, to):
        self.send_response(302)
        self.send_header("Location", ORIGIN + to)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        path = self.path
        if path.startswith("/download/v"):
            version, _, name = path[len("/download/v"):].partition("/")
            if f"-{version}-" not in name or "/" in name:
                self.send_error(404)
                return
            self.redirect(f"/assets/{name}?sig=test")
            return
        if path.startswith("/assets/"):
            name = path[len("/assets/"):].split("?", 1)[0]
            self.redirect(f"/current/{name}")
            return
        if os.readlink(os.path.join(ROOT, "current")) == "moved" and path.startswith(
            "/current/releases.json"
        ):
            self.redirect("/good" + path[len("/current"):])
            return
        super().do_GET()


http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
