#!/usr/bin/env python3
"""Serves examples/dist on this machine only, with the media types the
browser chooses an engine by: apps as application/wasm and documents
(*.doc.json) as application/vnd.browser.document+json.

    examples/serve.py [port]      # default 8000
"""

import functools
import http.server
import pathlib
import sys


class Handler(http.server.SimpleHTTPRequestHandler):
    def guess_type(self, path):
        if str(path).endswith(".doc.json"):
            return "application/vnd.browser.document+json"
        return super().guess_type(path)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8000
    dist = pathlib.Path(__file__).resolve().parent / "dist"
    handler = functools.partial(Handler, directory=str(dist))
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), handler) as server:
        print(f"http://localhost:{port}/index.doc.json")
        server.serve_forever()
