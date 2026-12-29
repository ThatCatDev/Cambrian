#!/usr/bin/env python3
"""Serves examples/dist on this machine only, with the media types the
browser chooses an engine by: apps as application/wasm, documents written as
markup (*.page) as text/vnd.browser.document, and compiled documents
(*.pagec) as application/vnd.browser.document-stream.

    examples/serve.py [port]      # default 8000

Adding ?slow to an address sends the file a little at a time, as a slow
network would, to show a document appearing as it arrives.

/live/room.page is not a file: it is a document that never ends, which this
server goes on changing and which tells it what is pressed (see live.py).
"""

import functools
import http.server
import pathlib
import sys
import time

import live

SLOW_PIECE = 1024
SLOW_PAUSE = 0.1


class Handler(http.server.SimpleHTTPRequestHandler):
    # So that an answer can be sent in pieces and its end told from a break.
    protocol_version = "HTTP/1.1"

    def do_HEAD(self):
        if not live.serve(self):
            super().do_HEAD()

    def do_POST(self):
        if not live.serve(self):
            self.send_error(404)

    def guess_type(self, path):
        if str(path).endswith(".pagec"):
            return "application/vnd.browser.document-stream"
        if str(path).endswith(".page"):
            return "text/vnd.browser.document"
        return super().guess_type(path)

    def do_GET(self):
        if live.serve(self):
            return
        if not self.path.endswith("?slow"):
            return super().do_GET()
        path = pathlib.Path(self.translate_path(self.path))
        if not path.is_file():
            return self.send_error(404)
        # No length is given, so the end of the connection ends the file.
        self.send_response(200)
        self.send_header("Content-Type", self.guess_type(path))
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        try:
            with path.open("rb") as file:
                while piece := file.read(SLOW_PIECE):
                    self.wfile.write(piece)
                    self.wfile.flush()
                    time.sleep(SLOW_PAUSE)
        except (BrokenPipeError, ConnectionResetError):
            pass


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8000
    dist = pathlib.Path(__file__).resolve().parent / "dist"
    handler = functools.partial(Handler, directory=str(dist))
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), handler) as server:
        print(f"http://localhost:{port}/index.page")
        server.serve_forever()
