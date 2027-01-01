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


def processes():
    """Every process there is: its id, its parent's, and its command line."""
    if os.name == "nt":
        query = (
            "Get-CimInstance Win32_Process | ForEach-Object "
            '{ "$($_.ProcessId) $($_.ParentProcessId) $($_.Name) $($_.CommandLine)" }'
        )
        listed = ["powershell", "-NoProfile", "-Command", query]
    else:
        listed = ["ps", "-axww", "-o", "pid=,ppid=,command="]
    listed = subprocess.run(listed, capture_output=True, text=True, errors="replace", check=True)
    fields = (line.split(None, 2) for line in listed.stdout.splitlines())
    return [
        (int(field[0]), int(field[1]), field[2])
        for field in fields
        if len(field) == 3 and field[0].isdigit() and field[1].isdigit()
    ]


def has_app_process(browser):
    """Whether the browser has an app process, which it starts itself."""
    return any(
        parent == browser.pid and "browser-app" in command for _, parent, command in processes()
    )


def fail(why, log):
    log.flush()
    log.seek(0)
    said = log.read().decode(errors="replace")[-6000:]
    ours = [
        f"{process} (of {parent}) {command}"
        for process, parent, command in processes()
        if "browser-" in command or "cambrian" in command
    ]
    sys.exit(
        "\n".join(
            [why, "--- what it asked for:", *requests, "--- its processes:", *ours]
            + ["--- its log:", said]
        )
    )


def open_address(program, address, until, what):
    """Runs the browser at `address` until `until(browser)` holds."""
    with tempfile.TemporaryFile() as log:
        # The keychain would ask whoever is at the machine for access.
        environment = {**os.environ, "BROWSER_MOCK_KEYCHAIN": "1"}
        browser = subprocess.Popen([program, address], stdout=log, stderr=log, env=environment)
        try:
            deadline = time.monotonic() + 90
            while not until(browser):
                if browser.poll() is not None:
                    fail(f"the browser ended with {browser.returncode} before {what}", log)
                if time.monotonic() > deadline:
                    fail(f"no sign that {what}", log)
                time.sleep(0.2)
            # It has to stay, and not only to have started.
            time.sleep(3)
            if browser.poll() is not None or not until(browser):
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
    open_address(program, f"{base}/", lambda _: ran.is_set(), "a web page ran")
    open_address(
        program,
        f"{base}/document.page",
        lambda browser: document_sent.is_set() and has_app_process(browser),
        "a document opened in an app process",
    )


main()
