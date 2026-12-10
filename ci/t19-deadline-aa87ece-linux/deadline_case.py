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
GOAL = "Wait for both preparation checkpoints to finish. Once the status says Ready, open Continue and stop when the target page says Arrived."
START_PAGE = b'''<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned deadline navigation</title><body><h1>Owned deadline navigation</h1><a href="/target">Continue</a><p id="status">Preparing: checkpoint 0 of 2</p><script>
setTimeout(() => { document.getElementById('status').textContent = 'Preparing: checkpoint 1 of 2'; }, 20000);
setTimeout(() => { document.getElementById('status').textContent = 'Ready: checkpoint 2 of 2'; }, 43000);
</script></body></html>'''
TARGET_PAGE = b'<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned deadline target</title><body><h1>Owned deadline target</h1><p id="status">Arrived</p></body></html>'
MAX_BODY_BYTES = 131073
FIRST_DOCUMENT_AT_SECONDS = 4.0
WAIT_RESPONSE_AT_SECONDS = (28.0, 52.0)
FAST_CLICK_AT_SECONDS = 70.0
LATE_CLICK_AT_SECONDS = 76.0


def digest(data):
    return hashlib.sha256(data).hexdigest()


def choice_answer(criteria, selected):
    if selected not in criteria:
        raise ValueError("The scripted answer must be offered")
    return {"choice": selected, "confidence": 1.0,
            "probabilities": {key: float(key == selected) for key in criteria}}


class DeadlineCase:
    def __init__(self, engine, late, evidence, timeout_seconds=75.0, *, clock=time.monotonic, sleeper=time.sleep):
        if engine not in ("db", "jev") or not isinstance(late, bool):
            raise ValueError("Expected db or jev and an explicit delayed-response flag")
        if timeout_seconds != 75 or isinstance(timeout_seconds, bool):
            raise ValueError("This standalone control keeps the original 75 second limit")
        self.engine = engine
        self.late = late
        self.evidence = Path(evidence).resolve(strict=True)
        if not self.evidence.is_dir():
            raise ValueError("An existing private evidence directory is required")
        self.timeout_seconds = float(timeout_seconds)
        self.clock = clock
        self.sleeper = sleeper
        self.injected_test_clock = clock is not time.monotonic or sleeper is not time.sleep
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
        self.delayed_first_document = False

    def start(self):
        """Called exactly once immediately before the first native MCP operation."""
        with self.lock:
            if self.deadline is not None or self.server is None:
                raise RuntimeError("Start once inside the owned listener context")
            self.deadline = OuterDeadline(self.timeout_seconds, clock=self.clock)
            self.started_monotonic_ns = int(self.deadline.started_at * 1_000_000_000)
            self.gate = LocalResponseGate(self.deadline, attempts=12, request_bytes=131072)
            return self.deadline

    def wait_phase(self, state):
        history = state["page"].get("recent_actions", []) if self.engine == "db" else state.get("recent_actions", [])
        if self.engine == "db":
            if any(not isinstance(item, str) for item in history):
                raise ValueError("Unexpected Decision Browser action history")
            count = sum(item == "Wait for a changing page" or item.startswith("Wait again.") for item in history)
        else:
            if any(not isinstance(item, dict) for item in history):
                raise ValueError("Unexpected Jev action history")
            count = sum(item.get("kind") == "wait" for item in history)
        if count > 2:
            raise ValueError("The control permits exactly two preparatory WAIT actions")
        return count

    def wait_until(self, elapsed_seconds):
        remaining = self.deadline.started_at + elapsed_seconds - self.clock()
        if remaining > 0:
            self.sleeper(remaining)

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
        phase = self.wait_phase(state)
        if at_target:
            operation = "DONE"
        elif phase < 2:
            operation = "WAIT"
        else:
            operation = "CLICK"
        if operation == "CLICK" and "Ready: checkpoint 2 of 2" not in page.get("text", ""):
            raise ValueError("CLICK requires the actual observed Ready checkpoint")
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
            elif operation == "WAIT":
                matches = [key for key, label in criteria.items() if str(label) == "Wait for a changing page"]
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
        ready_at = None
        if operation == "WAIT":
            ready_at = WAIT_RESPONSE_AT_SECONDS[phase]
        elif operation == "CLICK":
            ready_at = LATE_CLICK_AT_SECONDS if self.late else FAST_CLICK_AT_SECONDS
        if operation == "WAIT" and self.engine == "jev":
            target_label = None
        return {"model": MODEL, "answers": answers, "usage": {"input_tokens": 1, "output_tokens": 1}}, operation, target_label, phase, ready_at

    def record_provider(self, body, row):
        if self.deadline is None:
            raise RuntimeError("The original deadline must start before provider traffic")

        def handler(raw):
            payload = json.loads(raw)
            response, operation, label, phase, ready_at = self.scripted_response(payload)
            with self.lock:
                row.update(operation=operation, target_label=label, completed_wait_actions=phase,
                           scheduled_ready_elapsed_seconds=ready_at,
                           scripted_response=response, handler_started_monotonic_ns=time.monotonic_ns())
            if ready_at is not None:
                self.wait_until(ready_at)
            with self.lock:
                row.update(scripted_response_ready_monotonic_ns=time.monotonic_ns(),
                           scripted_response_ready_elapsed_seconds=self.deadline.elapsed())
            return response

        return self.gate.call(body, handler)

    def snapshot(self):
        with self.lock:
            result = {"engine": self.engine, "late": self.late, "timeout_seconds": self.timeout_seconds,
                      "shortened_diagnostic": self.timeout_seconds != 75,
                      "injected_test_clock": self.injected_test_clock,
                      "native_75_second_proof": "PENDING_NATIVE_ENGINE_RUN",
                      "first_document_not_before_seconds": FIRST_DOCUMENT_AT_SECONDS,
                      "wait_reply_schedule_seconds": list(WAIT_RESPONSE_AT_SECONDS),
                      "click_reply_at_seconds": LATE_CLICK_AT_SECONDS if self.late else FAST_CLICK_AT_SECONDS,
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
                    row = {"path": self.path, "monotonic_ns": time.monotonic_ns()}
                    case.fixture_gets.append(row)
                    delay_first = self.path == "/start" and not case.delayed_first_document
                    if delay_first:
                        case.delayed_first_document = True
                if self.path == "/start":
                    if case.deadline is None:
                        self.send_bytes(409, b"Original deadline has not started", "text/plain")
                        return
                    if delay_first:
                        case.wait_until(FIRST_DOCUMENT_AT_SECONDS)
                    status, data = 200, START_PAGE
                elif self.path == "/target":
                    status, data = 200, TARGET_PAGE
                else:
                    status, data = 404, b""
                written = self.send_bytes(status, data, "text/html; charset=utf-8")
                with case.lock:
                    row.update(response_status=status, client_write=written,
                               response_finished_monotonic_ns=time.monotonic_ns(),
                               response_finished_elapsed_seconds=case.deadline.elapsed() if case.deadline else None)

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
