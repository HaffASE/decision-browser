"""One controlled fixture and one shared upstream gate for a native attempt."""
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import threading
import time

from fixture_logic import offered_response, page


class Fixture:
    page = page

    def __init__(self, mode):
        if mode not in ("attempts", "bytes"):
            raise ValueError("Expected attempts or bytes")
        self.mode = mode
        self.rows = []
        self.lock = threading.Lock()
        self.closed = False

    def __enter__(self):
        owner = self

        class Server(ThreadingHTTPServer):
            daemon_threads = False
            block_on_close = True

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                match = re.fullmatch(r"/page/([0-9]+)", self.path)
                number = 0 if self.path == "/start" else int(match[1]) if match else -1
                with owner.lock:
                    owner.rows.append({"method": "GET", "path": self.path,
                                       "monotonic_ns": time.monotonic_ns()})
                body = owner.page(number) if 0 <= number <= 20 else b"Not found"
                self.send_response(200 if 0 <= number <= 20 else 404)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                try:
                    self.wfile.write(body)
                except OSError:
                    pass

            def do_POST(self):
                with owner.lock:
                    owner.rows.append({"method": "POST", "path": self.path,
                                       "monotonic_ns": time.monotonic_ns()})
                self.send_response(405)
                self.send_header("Content-Length", "0")
                self.end_headers()

        self.server = Server(("127.0.0.1", 0), Handler)
        self.base_url = f"http://127.0.0.1:{self.server.server_port}"
        self.fixture_url = self.base_url + "/start"
        self.worker = threading.Thread(target=self.server.serve_forever)
        self.worker.start()
        return self

    def snapshot(self):
        with self.lock:
            return {"http": copy.deepcopy(self.rows), "listener_closed": self.closed,
                    "worker_joined": not self.worker.is_alive()}

    def __exit__(self, *args):
        self.server.shutdown()
        self.server.server_close()
        self.worker.join(timeout=5)
        self.closed = not self.worker.is_alive()


class ResponsePlan:
    """Keep the accepted original offered-choice and transient-error semantics."""

    def __init__(self, engine, mode, reply_type):
        self.engine, self.mode, self.reply_type = engine, mode, reply_type
        self.seen = set()
        self.lock = threading.Lock()

    def __call__(self, body):
        with self.lock:
            digest = hashlib.sha256(body).hexdigest()
            if self.engine == "jev" and self.mode == "attempts" and digest not in self.seen:
                self.seen.add(digest)
                return self.reply_type(503, b'{"error":"owned transient diagnostic"}',
                                       {"Content-Type": "application/json"})
            try:
                payload = offered_response(self.engine, json.loads(body))
            except (ValueError, KeyError, TypeError):
                return self.reply_type(400, b'{"error":"invalid owned request"}',
                                       {"Content-Type": "application/json"})
            return self.reply_type(200, json.dumps(payload, separators=(",", ":")).encode(),
                                   {"Content-Type": "application/json"})


class NativeCase:
    """The existing client adapters consume this narrow original-case interface."""

    model = "t19-owned-wire-cap"
    goal = "Follow Continue until the owned page says Arrived at checkpoint 20."
    dummy_token = "t19-public-dummy-token"

    def __init__(self, fixture, gate):
        self.fixture, self.gate = fixture, gate
        self.base_url = fixture.base_url
        self.fixture_url = fixture.fixture_url
        self.provider_url = gate.endpoint

    def start(self):
        return self.gate.start()
