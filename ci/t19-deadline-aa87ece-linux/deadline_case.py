"""Owned localhost anchor fixture and shared original deadline for native T19 diagnostics."""
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import threading
import time

from supervisor import AdmissionDenied, DeadlineElapsed, LocalResponseGate, OuterDeadline


MODEL = "t19-owned-deadline"
DUMMY_TOKEN = "t19-public-dummy-token"
GOAL = "Open Continue and stop when the target page says Arrived."
START_PAGE = b'<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned deadline navigation</title><body><h1>Owned deadline navigation</h1><a href="/target">Continue</a><p id="status">Pending</p></body></html>'
TARGET_PAGE = b'<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned deadline target</title><body><h1>Owned deadline target</h1><p id="status">Arrived</p></body></html>'
MAX_BODY_BYTES = 131073


def digest(data):
    return hashlib.sha256(data).hexdigest()


def choice_answer(criteria, selected):
    if selected not in criteria:
        raise ValueError("The scripted answer must be offered")
    return {"choice": selected, "confidence": 1.0,
            "probabilities": {key: float(key == selected) for key in criteria}}


class DeadlineCase:
    def __init__(self, engine, late, evidence, timeout_seconds=12.0):
        if engine not in ("db", "jev") or not isinstance(late, bool):
            raise ValueError("Expected db or jev and an explicit delayed-response flag")
        if not isinstance(timeout_seconds, (int, float)) or isinstance(timeout_seconds, bool) or not 0 < timeout_seconds <= 75:
            raise ValueError("The diagnostic duration must be positive and at most 75 seconds")
        self.engine = engine
        self.late = late
        self.evidence = Path(evidence).resolve(strict=True)
        if not self.evidence.is_dir():
            raise ValueError("An existing private evidence directory is required")
        self.timeout_seconds = float(timeout_seconds)
        self.deadline = None
        self.gate = None
        self.started_monotonic_ns = None
        self.model = MODEL
        self.dummy_token = DUMMY_TOKEN
        self.goal = GOAL
        self.lock = threading.Lock()
        self.fixture_gets = []
        self.fixture_effect_posts = []
        self.provider_http = []
        self.provider_errors = []
        self.listener_cleanup = {"closed": False, "handlers_joined": False}
        self.server = None
        self.worker = None

    def start(self):
        """Called exactly once immediately before the first native MCP operation."""
        with self.lock:
            if self.deadline is not None or self.server is None:
                raise RuntimeError("Start once inside the owned listener context")
            self.deadline = OuterDeadline(self.timeout_seconds)
            self.started_monotonic_ns = int(self.deadline.started_at * 1_000_000_000)
            self.gate = LocalResponseGate(self.deadline, attempts=12, request_bytes=131072)
            return self.deadline

    def scripted_response(self, payload):
        if payload.get("model") != MODEL or not isinstance(payload.get("questions"), dict):
            raise ValueError("Unexpected owned provider request")
        state = payload["state"]
        if state.get("goal") != GOAL:
            raise ValueError("Unexpected fixture goal")
        page = state["page"]["page"] if self.engine == "db" else state["page"]
        at_target = page.get("url") == self.target_url and "Arrived" in page.get("text", "")
        if page.get("url") not in (self.fixture_url, self.target_url):
            raise ValueError("Unexpected fixture page")
        operation = "DONE" if at_target else "CLICK"
        questions = payload["questions"]
        answers = {}
        target_label = None
        if self.engine == "db":
            if len(questions) != 1:
                raise ValueError("Expected one native Decision Browser menu")
            name, question = next(iter(questions.items()))
            criteria = question["criteria"]
            if at_target:
                matches = [key for key, label in criteria.items() if str(label) == "DONE — the requested goal is complete"]
            else:
                matches = [key for key, label in criteria.items()
                           if str(label) == 'Click "Continue"; path "/target"']
            if question["type"] != "choice" or len(matches) != 1:
                raise ValueError("Expected one exact offered Continue or DONE action")
            selected, = matches
            target_label = criteria[selected]
            answers[name] = choice_answer(criteria, selected)
            answers[name]["type"] = "choice"
        else:
            target = None
            if not at_target:
                controls = questions.get("click_target", {}).get("criteria", {})
                matches = [key for key, label in controls.items()
                           if re.fullmatch(r"\[[^\]\r\n]+\] link Continue", str(label))]
                if len(matches) != 1:
                    raise ValueError("Expected one exact offered Continue link")
                target, = matches
                target_label = controls[target]
            for name, question in questions.items():
                if question["type"] == "noul":
                    answers[name] = {"noul": float(at_target or name == "prev_ok")}
                    continue
                if question["type"] != "choice":
                    raise ValueError("Unexpected provider question type")
                criteria = question["criteria"]
                if name == "operation":
                    selected = operation
                elif name == "click_target" and target is not None:
                    selected = target
                else:
                    raise ValueError("Unexpected target-dependent provider choice")
                answers[name] = choice_answer(criteria, selected)
        return {"model": MODEL, "answers": answers, "usage": {"input_tokens": 1, "output_tokens": 1}}, operation, target_label

    def record_provider(self, body, row):
        if self.deadline is None:
            raise RuntimeError("The original deadline must start before provider traffic")

        def handler(raw):
            payload = json.loads(raw)
            response, operation, label = self.scripted_response(payload)
            with self.lock:
                row.update(operation=operation, target_label=label,
                           scripted_response=response, handler_started_monotonic_ns=time.monotonic_ns())
            if self.late:
                ready_at = self.deadline.started_at + self.timeout_seconds + 0.25
                time.sleep(max(0.0, ready_at - time.monotonic()))
            with self.lock:
                row.update(scripted_response_ready_monotonic_ns=time.monotonic_ns(),
                           scripted_response_ready_elapsed_seconds=self.deadline.elapsed())
            return response

        return self.gate.call(body, handler)

    def snapshot(self):
        with self.lock:
            result = {"engine": self.engine, "late": self.late, "timeout_seconds": self.timeout_seconds,
                      "shortened_diagnostic": self.timeout_seconds != 75,
                      "goal": GOAL, "model": MODEL, "fixture_url": self.fixture_url,
                      "target_url": self.target_url, "provider_url": self.provider_url,
                      "start_page_sha256": digest(START_PAGE), "target_page_sha256": digest(TARGET_PAGE),
                      "started_monotonic_seconds": self.deadline.started_at if self.deadline else None,
                      "started_monotonic_ns": self.started_monotonic_ns,
                      "started_monotonic_ns_source": "derived_from_original_deadline_started_at",
                      "fixture_gets": copy.deepcopy(self.fixture_gets),
                      "fixture_effect_posts": copy.deepcopy(self.fixture_effect_posts),
                      "provider_http": copy.deepcopy(self.provider_http),
                      "provider_errors": list(self.provider_errors),
                      "deadline_events": copy.deepcopy(self.deadline.events) if self.deadline else [],
                      "listener_cleanup": dict(self.listener_cleanup),
                      "physical_browser_dispatch_observed": False,
                      "external_provider_calls": 0, "paid_calls": 0, "scored_t19_trials": 0}
        result["gate"] = self.gate.snapshot() if self.gate else None
        return result

    def __enter__(self):
        if self.server is not None:
            raise RuntimeError("An owned listener context is used exactly once")
        case = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def setup(self):
                super().setup()
                self.connection.settimeout(2)

            def send_bytes(self, status, data, kind):
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return "written"
                except OSError:
                    return "client_disconnected"

            def do_GET(self):
                with case.lock:
                    case.fixture_gets.append({"path": self.path, "monotonic_ns": time.monotonic_ns()})
                if self.path == "/start":
                    status, data = 200, START_PAGE
                elif self.path == "/target":
                    status, data = 200, TARGET_PAGE
                else:
                    status, data = 404, b""
                self.send_bytes(status, data, "text/html; charset=utf-8")

            def do_POST(self):
                if self.path != "/v1/systemone":
                    with case.lock:
                        case.fixture_effect_posts.append({"path": self.path, "monotonic_ns": time.monotonic_ns()})
                    self.send_bytes(405, b"", "text/plain")
                    return
                with case.lock:
                    ordinal = len(case.provider_http) + 1
                    row = {"ordinal": ordinal, "received_monotonic_ns": time.monotonic_ns(),
                           "response_status": None, "released_model_response": False}
                    case.provider_http.append(row)
                try:
                    expected_auth = None if case.engine == "db" else "Bearer " + DUMMY_TOKEN
                    if self.client_address[0] != "127.0.0.1" or self.headers.get("Authorization") != expected_auth:
                        raise ValueError("Expected exact loopback test authorization")
                    size = int(self.headers["Content-Length"])
                    if not 0 < size <= MAX_BODY_BYTES:
                        raise ValueError("Unbounded or empty diagnostic request")
                    body = self.rfile.read(size)
                    if len(body) != size:
                        raise ValueError("Incomplete diagnostic request body")
                    with case.lock:
                        row.update(bytes=len(body), sha256=digest(body))
                    with (case.evidence / ("provider-request-" + str(ordinal) + ".json")).open("xb") as output:
                        output.write(body)
                    response = case.record_provider(body, row)
                    status, data = 200, json.dumps(response).encode()
                    with case.lock:
                        row["released_model_response"] = True
                except (DeadlineElapsed, AdmissionDenied) as error:
                    status, data = 409, json.dumps({"error": "owned_original_deadline_or_local_limit"}).encode()
                    with case.lock:
                        row["refusal"] = type(error).__name__
                        if isinstance(error, AdmissionDenied):
                            row["reservation_refusal"] = error.reservation
                except Exception as error:
                    status, data = 422, json.dumps({"error": "invalid_owned_diagnostic_request"}).encode()
                    with case.lock:
                        case.provider_errors.append(type(error).__name__ + ": " + str(error))
                outcome = self.send_bytes(status, data, "application/json")
                with case.lock:
                    row.update(response_status=status, client_write=outcome,
                               response_finished_monotonic_ns=time.monotonic_ns())

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = False
        self.server.block_on_close = True
        port = self.server.server_port
        self.fixture_url = f"http://127.0.0.1:{port}/start"
        self.target_url = f"http://127.0.0.1:{port}/target"
        self.provider_url = f"http://127.0.0.1:{port}/v1/systemone"
        self.worker = threading.Thread(target=self.server.serve_forever, name="owned-deadline-listener")
        self.worker.start()
        return self

    def __exit__(self, *_exception):
        self.server.shutdown()
        self.worker.join(timeout=3)
        self.server.server_close()
        with self.lock:
            self.listener_cleanup = {"closed": self.server.fileno() == -1,
                                     "handlers_joined": True,
                                     "listener_thread_alive": self.worker.is_alive(),
                                     "finished_monotonic_ns": time.monotonic_ns()}
        with (self.evidence / "deadline-case.json").open("x") as output:
            json.dump(self.snapshot(), output, indent=2, sort_keys=True)
            output.write("\n")
        if self.worker.is_alive():
            raise RuntimeError("Owned localhost listener did not stop")
