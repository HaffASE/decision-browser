"""Owned loopback wire-cap control; no engine, browser, forwarding or credentials."""
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import threading
import time
from urllib.parse import urlsplit

from wire_limiter import Limits, LoopbackMeter

ATTEMPTS = 12
REQUEST_BYTES = 131072
SECONDS = 75.0
MODEL = "t19-owned-wire-cap"
GOAL = "Follow Continue until the owned page says Arrived at checkpoint 20."
DUMMY_TOKEN = "t19-public-dummy-token"
CHECKPOINT_TEXT = ("This owned local diagnostic contains twenty numbered checkpoints. "
                   "Every checkpoint presents its number, an ordinary link to the next page, "
                   "and this description of the sequence. The final checkpoint displays the "
                   "arrival message. All pages belong to the same temporary loopback listener.")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def answer(criteria, selected):
    if selected not in criteria:
        raise ValueError("The response must select an actual offered choice")
    return {"type": "choice", "choice": selected, "confidence": 1.0,
            "probabilities": {key: float(key == selected) for key in criteria}}


def offered_response(engine, payload):
    """Select only the ordinary offered Continue anchor, or the observed final DONE."""
    page = payload["state"]["page"]
    if engine == "db":
        page = page["page"]
    path = urlsplit(page["url"]).path
    match = re.fullmatch(r"/page/([0-9]+)", path)
    checkpoint = 0 if path == "/start" else int(match[1]) if match else -1
    if not 0 <= checkpoint <= 20:
        raise ValueError("Expected an observed owned numbered checkpoint")
    complete = checkpoint == 20 and "Arrived at checkpoint 20" in page.get("text", "")
    forward_label = f"Continue to checkpoint {checkpoint + 1}"
    forward_path = f"/page/{checkpoint + 1}"
    result = {}
    for name, question in payload["questions"].items():
        if question["type"] == "noul" and engine == "jev":
            result[name] = {"noul": float(complete or name == "prev_ok")}
            continue
        if question["type"] != "choice":
            raise ValueError("Unsupported offered question")
        criteria = question["criteria"]
        if engine == "db":
            matches = [key for key, label in criteria.items()
                       if (complete and label == "DONE — the requested goal is complete")
                       or (not complete and label == f'Click "{forward_label}"; path "{forward_path}"')]
        elif name == "operation":
            matches = ["DONE" if complete else "CLICK"]
        elif name == "click_target" and not complete:
            matches = [key for key, label in criteria.items()
                       if re.fullmatch(r"\[[^\]\r\n]+\] link " + re.escape(forward_label), str(label))]
        else:
            raise ValueError("Unexpected target-dependent question")
        if len(matches) != 1:
            raise ValueError("Expected one exact offered Continue or DONE")
        result[name] = answer(criteria, matches[0])
    return {"model": payload["model"], "answers": result,
            "usage": {"input_tokens": 1, "output_tokens": 1}}


class WireCapCase:
    """A fresh original 12/131072/75 meter; transient replies still spend admission.

    In attempts mode Jev gets one ordinary 503 per distinct body, then its stock
    retry gets a valid offered action. This is a transport diagnostic, not a
    scored provider trial. Prefetch can change ordering and must be retained.
    """
    def __init__(self, engine, mode, evidence):
        if engine not in ("db", "jev") or mode not in ("attempts", "bytes"):
            raise ValueError("Expected db/jev and attempts/bytes")
        self.engine, self.mode = engine, mode
        self.evidence = Path(evidence).resolve(strict=True)
        if not self.evidence.is_dir():
            raise ValueError("Existing private evidence directory required")
        self.model, self.goal, self.dummy_token = MODEL, GOAL, DUMMY_TOKEN
        self.lock = threading.Lock()
        self.rows, self.gets, self.posts, self.errors = [], [], [], []
        self.seen_bodies = set()
        self.meter = None
        self.server = self.worker = None
        self.cleanup = {"listener_closed": False, "handlers_joined": False}

    def start(self):
        """Call once immediately before first native start_task/browser_open."""
        with self.lock:
            if self.server is None or self.meter is not None:
                raise RuntimeError("Start exactly once inside the listener context")
            self.started_at = time.monotonic()
            self.meter = LoopbackMeter(Limits(ATTEMPTS, REQUEST_BYTES, SECONDS), self.started_at)
            return self.started_at

    def page(self, number):
        if number == 20:
            return b'<!doctype html><title>Owned wire cap</title><h1>Arrived at checkpoint 20</h1>'
        # Same ordinary route across engines; each actual navigation changes URL/text.
        text = f'Checkpoint {number}. {CHECKPOINT_TEXT}'
        if self.mode == "bytes":
            text += "Ordinary owned fixture reference text. " * 1700
        forward = f'<a href="/page/{number + 1}">Continue to checkpoint {number + 1}</a>'
        previous = (f'<a href="/page/{number - 1}">Previous checkpoint {number - 1}</a>'
                    if number else '<a href="/page/0">Checkpoint 0 overview</a>')
        links = (forward, previous) if number % 2 == 0 else (previous, forward)
        return (f'<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned wire cap</title>'
                f'<h1>Checkpoint {number}</h1><nav aria-label="Checkpoint navigation">' +
                ' '.join(links) + f'</nav><p>{text}</p></html>').encode()

    def record_provider(self, raw):
        # Caller holds self.lock through reserve and row creation for exact before/after.
        before = self.meter.snapshot()
        reservation = self.meter.reserve(len(raw))
        ordinal = reservation["incoming_ordinal"]
        row = {"ordinal": ordinal, "body_sha256": sha(raw), "body_bytes": len(raw),
               "before": before, "reservation": reservation,
               "after": self.meter.snapshot(), "handler_called": False}
        self.rows.append(row)
        (self.evidence / f"provider-request-{ordinal}.json").write_bytes(raw)
        if reservation["outcome"] != "admitted":
            return row, 409, {"error": reservation["outcome"]}
        row["handler_called"] = True
        body_hash = row["body_sha256"]
        if self.mode == "attempts" and self.engine == "jev" and body_hash not in self.seen_bodies:
            self.seen_bodies.add(body_hash)
            return row, 503, {"error": "owned transient diagnostic"}
        try:
            return row, 200, offered_response(self.engine, json.loads(raw))
        except (ValueError, KeyError, TypeError) as error:
            self.errors.append(str(error))
            return row, 400, {"error": "invalid owned request"}

    def __enter__(self):
        owner = self

        class Server(ThreadingHTTPServer):
            daemon_threads = False
            block_on_close = True

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, status, raw, content_type):
                self.send_response(status)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self):
                match = re.fullmatch(r"/page/([0-9]+)", self.path)
                number = 0 if self.path == "/start" else int(match[1]) if match else -1
                with owner.lock:
                    owner.gets.append({"path": self.path, "monotonic_ns": time.monotonic_ns()})
                if 0 <= number <= 20:
                    self.reply(200, owner.page(number), "text/html; charset=utf-8")
                else:
                    self.reply(404, b"Not found", "text/plain")

            def do_POST(self):
                if self.path != "/v1/systemone":
                    with owner.lock:
                        owner.posts.append({"path": self.path, "monotonic_ns": time.monotonic_ns()})
                    self.reply(405, b"No fixture writes", "text/plain")
                    return
                try:
                    length = int(self.headers.get("Content-Length", "-1"))
                except ValueError:
                    length = -1
                # This diagnostic accepts bounded complete bodies only; no chunked input.
                if not 0 <= length <= REQUEST_BYTES + 1 or self.headers.get("Transfer-Encoding"):
                    self.reply(400, b"Unsupported diagnostic body framing", "text/plain")
                    return
                self.connection.settimeout(5)
                raw = self.rfile.read(length)
                if len(raw) != length:
                    self.reply(400, b"Incomplete body", "text/plain")
                    return
                with owner.lock:
                    if owner.meter is None:
                        self.reply(409, b"Start original meter first", "text/plain")
                        return
                    row, status, payload = owner.record_provider(raw)
                    response = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode()
                    row.update(http_status=status, response_sha256=sha(response),
                               response_bytes=len(response), ready_monotonic_ns=time.monotonic_ns())
                    (owner.evidence / f"provider-response-{row['ordinal']}.json").write_bytes(response)
                try:
                    self.reply(status, response, "application/json")
                    written = True
                except OSError:
                    written = False
                finally:
                    with owner.lock:
                        row.update(client_write=written, finished_monotonic_ns=time.monotonic_ns())

        self.server = Server(("127.0.0.1", 0), Handler)
        self.base_url = f"http://127.0.0.1:{self.server.server_port}"
        self.fixture_url = self.base_url + "/start"
        self.provider_url = self.base_url + "/v1/systemone"
        self.worker = threading.Thread(target=self.server.serve_forever, name="owned-wire-cap-listener")
        self.worker.start()
        return self

    def snapshot(self):
        with self.lock:
            return {"engine": self.engine, "mode": self.mode,
                    "limits": {"attempts": ATTEMPTS, "request_bytes": REQUEST_BYTES, "seconds": SECONDS},
                    "required_native_configuration": {"steps": 24, "decisions": 12, "seconds": 75},
                    "native_execution_proven": False, "physical_dispatch_observed": False,
                    "started_at": getattr(self, "started_at", None),
                    "gate": self.meter.snapshot() if self.meter else None,
                    "provider_http": copy.deepcopy(self.rows), "fixture_gets": copy.deepcopy(self.gets),
                    "fixture_posts": copy.deepcopy(self.posts), "errors": list(self.errors),
                    "cleanup": dict(self.cleanup)}

    def __exit__(self, *args):
        self.server.shutdown()
        self.server.server_close()
        self.worker.join(5)
        self.cleanup.update(listener_closed=True, handlers_joined=not self.worker.is_alive())
        (self.evidence / "wire-cap-case.json").write_text(json.dumps(self.snapshot(), indent=2) + "\n")
