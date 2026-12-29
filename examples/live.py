"""A page its server keeps up to date: the example server's `/live/room.page`.

Nothing runs in the page. It is a document that never ends: the server sends
the page, keeps the connection, and from then on sends changes to the nodes
it named (`set`, `append`, `replace`, `remove`). The document says where the
browser is to post what happens on it (`events`), and what the server does
about a press or a keystroke comes back as changes down the same connection.

Most of it is shared by whoever has the page open, so two tabs show it best:
a clock the server ticks, a count anyone can add to, and messages. Beside
the shared count is one the server keeps for each window alone.
"""

import itertools
import json
import queue
import threading
import time

KEPT_MESSAGES = 30
LINK = "text-color=#2f6fb5 hover:text-color=#3b82d0"
BUTTON = (
    "role=button listens=click cursor=pointer padding=8,14 corner-radius=6 "
    "background=#3b5fb0 hover:background=#4a70c4 active:background=#2f4d94 "
    "text-color=#ffffff"
)
QUIET = (
    "role=button listens=click cursor=pointer padding=8,14 corner-radius=6 "
    "border-width=1 border-color=#c9c9c2 hover:background=#e9e9e4"
)
CARD = "background=#ffffff border-width=1 border-color=#dcdcd6 corner-radius=10 padding=20"


def quoted(text):
    """`text` as a string of the markup."""
    escaped = text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")
    return f'"{escaped}"'


class Room:
    """What everybody with the page open sees, and who they are."""

    def __init__(self):
        self.lock = threading.Lock()
        self.sessions = {}
        # What each window has counted for itself.
        self.own = {}
        self.count = 0
        self.messages = []
        self.numbers = itertools.count(1)
        threading.Thread(target=self.tick, daemon=True).start()

    def tick(self):
        while True:
            time.sleep(1)
            with self.lock:
                self.tell_all(f"set clock {quoted(time.strftime('%H:%M:%S'))}\n")

    def tell_all(self, changes):
        for waiting in self.sessions.values():
            waiting.put(changes)

    def watching(self):
        one = len(self.sessions) == 1
        return quoted("1 window has this page open." if one else f"{len(self.sessions)} windows have this page open.")

    def message(self, number, who, text):
        return (
            f"row name=m{number} gap=8 {{ {quoted(who)} text-weight=700 {quoted(text)} }}"
        )

    def join(self):
        """A new window: its number, what it waits on, and the page so far."""
        with self.lock:
            session = str(next(self.numbers))
            waiting = queue.Queue()
            self.sessions[session] = waiting
            self.own[session] = 0
            self.tell_all(f"set watching {self.watching()}\n")
            messages = "\n".join(self.message(*message) for message in self.messages)
            if not messages:
                messages = '"Nothing has been said yet." name=nothing text-color=#6b7076'
            page = f"""document 1
events /live/events?session={session}
column align-items=center background=#f5f5f2 text-color=#1f2328 min-height=100% {{
    column gap=18 padding=48,24 width=100% max-width=680 {{
        "← Back" link=/index.page {LINK}
        "A page its server keeps up to date" role=heading text-size=34 text-weight=700
        "Nothing runs in this page. It is a document that has not ended: the
         server sends changes to it for as long as it is open, and the browser
         tells the server what you press and type. Open it in a second tab to
         see both change together."

        column gap=6 {CARD} {{
            row gap=8 {{
                "The time at the server is"
                {quoted(time.strftime('%H:%M:%S'))} name=clock text-weight=700
            }}
            {self.watching()} name=watching text-color=#6b7076
        }}

        column gap=12 {CARD} {{
            "A count everybody shares" text-weight=700
            row gap=12 align-items=center {{
                {quoted(str(self.count))} name=count text-size=40 text-weight=700 min-width=60
                "Add one" name=add {BUTTON}
                "Start again" name=reset {QUIET}
            }}
        }}

        column gap=12 {CARD} {{
            "A count of this window's own" text-weight=700
            "The server keeps one for each window that has the page open.
             Another tab has its own, starting from nothing." text-color=#6b7076
            row gap=12 align-items=center {{
                "0" name=mine text-size=40 text-weight=700 min-width=60
                "Add one" name=add-mine {BUTTON}
                "Start again" name=reset-mine {QUIET}
            }}
        }}

        column gap=12 {CARD} {{
            "Told as you type" text-weight=700
            row gap=12 align-items=center {{
                input name=who listens=text-changed width=220 padding=8,10
                    border-width=1 border-color=#c9c9c2 corner-radius=6 label="Your name"
                "Hello, whoever you are." name=hello
            }}
        }}

        column gap=12 {CARD} {{
            "Messages" text-weight=700
            column name=messages gap=6 {{
                {messages}
            }}
            row gap=8 align-items=center {{
                input name=message grow=1 padding=8,10
                    border-width=1 border-color=#c9c9c2 corner-radius=6 label="A message"
                "Send" name=send {BUTTON}
            }}
        }}
    }}
}}
"""
            return session, waiting, page

    def leave(self, session):
        with self.lock:
            self.own.pop(session, None)
            if self.sessions.pop(session, None):
                self.tell_all(f"set watching {self.watching()}\n")

    def happened(self, session, event):
        """Something was pressed or typed in a window."""
        with self.lock:
            mine = self.sessions.get(session)
            if mine is None:
                return
            node, fields = event.get("node"), event.get("fields", {})
            if node == "add":
                self.count += 1
                self.tell_all(f"set count {quoted(str(self.count))}\n")
            elif node == "reset":
                self.count = 0
                self.tell_all('set count "0"\n')
            elif node in ("add-mine", "reset-mine"):
                self.own[session] = self.own[session] + 1 if node == "add-mine" else 0
                # Said to this window and no other.
                mine.put(f"set mine {quoted(str(self.own[session]))}\n")
            elif node == "who":
                name = event.get("text", "").strip() or "whoever you are"
                mine.put(f"set hello {quoted(f'Hello, {name}.')}\n")
            elif node == "send":
                text = fields.get("message", "").strip()
                if not text:
                    return
                who = fields.get("who", "").strip() or f"Window {session}"
                number = next(self.numbers)
                if not self.messages:
                    self.tell_all("remove nothing\n")
                self.messages.append((number, who, text))
                self.tell_all(f"append messages {{ {self.message(number, who, text)} }}\n")
                if len(self.messages) > KEPT_MESSAGES:
                    gone = self.messages.pop(0)
                    self.tell_all(f"remove m{gone[0]}\n")
                # Only the window that sent it has its field emptied.
                mine.put('set message ""\n')


ROOM = Room()


def serve(handler):
    """Answers a request under `/live/`. Returns whether it was one."""
    path = handler.path.split("?")[0]
    if path == "/live/room.page" and handler.command in ("GET", "HEAD"):
        handler.send_response(200)
        handler.send_header("Content-Type", "text/vnd.browser.document")
        handler.send_header("Cache-Control", "no-store")
        if handler.command == "HEAD":
            # Asked only what is here; nobody has opened the page yet.
            handler.send_header("Content-Length", "0")
            handler.end_headers()
            return True
        # Sent in pieces with no end in sight. Ending without the piece
        # that says "the end" is how the browser knows the server went and
        # did not simply finish.
        handler.send_header("Transfer-Encoding", "chunked")
        handler.end_headers()
        session, waiting, page = ROOM.join()

        def send(text):
            data = text.encode()
            handler.wfile.write(f"{len(data):x}\r\n".encode() + data + b"\r\n")
            handler.wfile.flush()

        try:
            send(page)
            while True:
                try:
                    send(waiting.get(timeout=15))
                except queue.Empty:
                    # Nothing to say, but still here.
                    send("\n")
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        finally:
            ROOM.leave(session)
            handler.close_connection = True
        return True
    if path == "/live/events" and handler.command == "POST":
        session = handler.path.partition("session=")[2]
        length = int(handler.headers.get("Content-Length", 0))
        try:
            event = json.loads(handler.rfile.read(length))
        except ValueError:
            event = None
        if isinstance(event, dict):
            ROOM.happened(session, event)
        handler.send_response(204)
        handler.send_header("Content-Length", "0")
        handler.end_headers()
        return True
    return False
