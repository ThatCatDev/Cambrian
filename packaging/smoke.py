#!/usr/bin/env python3
"""Starts a packaged browser and checks that it runs, as somebody who
downloaded it would find out.

    packaging/smoke.py <program> [version]

The browser is sent to a page whose script asks this program for an address.
The request arrives only if the window opened, the engine was found and
Chromium ran the page in its sandbox. The page links to nothing of the
network. Then the browser opens a document of its own platform, for which it
has to start an app process, and that has to keep running.

It needs a display, and a Vulkan driver on Linux.
"""

import http.server
import os
import subprocess
import sys
import tempfile
import threading
import time

PAGE = b"<!doctype html><title>Smoke</title><script>fetch('/ran')</script>It runs."
DOCUMENT = b'document 1\n\ncolumn {\n    "It runs."\n}\n'
ran = threading.Event()
document_sent = threading.Event()
requests = []


class Pages(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        requests.append(f"{self.command} {self.path}")
        document = self.path.startswith("/document")
        if self.path == "/ran":
            ran.set()
        self.send_response(200)
        kind = "text/vnd.browser.document" if document else "text/html"
        self.send_header("Content-Type", kind)
        body = DOCUMENT if document else PAGE
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        # The browser asks what kind of page it is before it asks for it.
        if self.command == "HEAD":
            return
        self.wfile.write(body)
        if document:
            document_sent.set()

    do_HEAD = do_GET

    def log_message(self, *_):
        pass


def process_names():
    if os.name == "nt":
        listed = ["tasklist", "/fo", "csv", "/nh"]
    else:
        listed = ["ps", "-axww", "-o", "command="]
    return subprocess.run(listed, capture_output=True, text=True, check=True).stdout


def fail(why, log):
    log.flush()
    log.seek(0)
    said = log.read().decode(errors="replace")[-6000:]
    ours = [line for line in process_names().splitlines() if "browser-" in line or "cambrian" in line]
    sys.exit(
        "\n".join(
            [why, "--- what it asked for:", *requests, "--- its processes:", *ours]
            + ["--- its log:", said]
        )
    )


def open_address(program, address, until, what):
    """Runs the browser at `address` until `until()` holds."""
    with tempfile.TemporaryFile() as log:
        browser = subprocess.Popen([program, address], stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 90
            while not until():
                if browser.poll() is not None:
                    fail(f"the browser ended with {browser.returncode} before {what}", log)
                if time.monotonic() > deadline:
                    fail(f"no sign that {what}", log)
                time.sleep(0.2)
            # It has to stay, and not only to have started.
            time.sleep(3)
            if browser.poll() is not None or not until():
                fail(f"the browser ended or broke after {what}", log)
            print(f"ok: {what}")
        finally:
            browser.kill()
            browser.wait()
            time.sleep(1)


def main():
    program = os.path.abspath(sys.argv[1])
    if len(sys.argv) > 2:
        said = subprocess.run([program, "--version"], capture_output=True, text=True, check=True)
        if said.stdout.strip() != f"cambrian {sys.argv[2]}":
            sys.exit(f"it says it is {said.stdout.strip()!r}, not {sys.argv[2]}")
        print(f"ok: {said.stdout.strip()}")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    open_address(program, f"{base}/", ran.is_set, "a web page ran")
    open_address(
        program,
        f"{base}/document.page",
        lambda: document_sent.is_set() and "browser-app" in process_names(),
        "a document opened in an app process",
    )


main()
