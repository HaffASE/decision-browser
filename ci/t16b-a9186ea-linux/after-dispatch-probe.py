from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import runpy
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit


HERE = Path(__file__).resolve().parent
PROBE = runpy.run_path(str(HERE / "app-server-installed-probe.py"))
SERVER = PROBE["SERVER"]
EVIDENCE = Path(os.environ["T16_CLIENT_EVIDENCE"]).resolve()
FIXTURE_PATH = "/counter/"


def chrome_pids(profile):
    marker = f"--user-data-dir={profile}"
    lines = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True, timeout=5)
    return [
        int(line.split(None, 1)[0]) for line in lines.splitlines()
        if marker in line and " --type=" not in line
        and (Path(line.split(None, 2)[1]).name in {"chrome", "chromium", "google-chrome"})
    ]


class Counter(ThreadingHTTPServer):
    def __init__(self, mode):
        super().__init__(("127.0.0.1", 0), CounterHandler)
        self.mode = mode
        self.limit = 20 if mode == "deadline" else 15
        self.origin = f"http://127.0.0.1:{self.server_port}"
        self.started = None
        self.lock = threading.Lock()
        self.effects = []
        self.choices = []
        self.errors = []
        self.effect_arrived = threading.Event()
        self.release_response = threading.Event()
        self.response_attempted = threading.Event()
        self.response_attempted_at = None

    def state(self):
        with self.lock:
            return [dict(row) for row in self.effects], list(self.choices), list(self.errors)

    def request(self):
        return {
            "goal": "Click Increase exactly once and verify Count: 1.",
            "start_url": self.origin + FIXTURE_PATH, "mode": "isolated", "values": {},
            "checks": [{"kind": "text", "target": "#count", "expected": "Count: 1"}],
            "limits": {"max_steps": 3, "max_provider_calls": 3, "max_seconds": self.limit, "max_input_bytes": 65536},
            "privacy": {"send_images": False}, "visual": False,
        }


class CounterHandler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, body, media_type):
        self.send_response(200)
        self.send_header("Content-Type", media_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def page(self):
        effects, _, _ = self.server.state()
        body = ('<!doctype html><title>Owned native counter</title>'
                '<form action="/counter/" method="post"><button type="submit">Increase</button></form>'
                f'<p id="count">Count: {len(effects)}</p>').encode()
        self.reply(body, "text/html; charset=utf-8")

    def do_GET(self):
        if self.path == FIXTURE_PATH:
            self.page()
        else:
            self.send_error(404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            if self.path == FIXTURE_PATH:
                assert body == b""
                with self.server.lock:
                    self.server.effects.append({
                        "ordinal": len(self.server.effects) + 1, "method": "POST",
                        "path": FIXTURE_PATH, "observed_monotonic": time.monotonic(),
                    })
                self.server.effect_arrived.set()
                assert self.server.release_response.wait(timeout=35), "Test never released the held response"
                with self.server.lock:
                    self.server.response_attempted_at = time.monotonic()
                self.server.response_attempted.set()
                try:
                    self.page()
                except (BrokenPipeError, ConnectionResetError):
                    pass
                return
            assert self.path == "/v1/systemone" and not self.headers.get("Authorization")
            options = json.loads(body)["questions"]["action"]["criteria"]
            key, = [key for key, label in options.items()
                    if label.startswith(('Click "Increase"', 'Submit "Increase"'))]
            with self.server.lock:
                self.server.choices.append(options[key])
                assert len(self.server.choices) == 1 and not self.server.effects
            if self.server.mode == "deadline":
                # Put the actual input inside the final two seconds, before the product
                # wall deadline and inside the ordinary network-settlement window.
                time.sleep(max(0, self.server.started + self.server.limit - 2 - time.monotonic()))
            payload = {
                "model": "nimble-latest", "usage": {"input_tokens": 1, "output_tokens": 1},
                "answers": {"action": {"type": "choice", "choice": key, "confidence": 1,
                    "probabilities": {item: float(item == key) for item in options}}},
            }
            self.reply(json.dumps(payload).encode(), "application/json")
        except Exception as error:
            with self.server.lock:
                self.server.errors.append(repr(error))
            self.send_error(422)


@contextmanager
def counter(mode):
    with Counter(mode) as fixture:
        thread = threading.Thread(target=fixture.serve_forever)
        thread.start()
        try:
            yield fixture
        finally:
            fixture.release_response.set()
            fixture.shutdown()
            thread.join()


def check(app, thread_id, capabilities, fixture, browser_tmp):
    assert capabilities["admission_mode"] == "task_scope"
    assert capabilities["provider"] == "local" and capabilities["provider_ready"] is True, {
        key: capabilities.get(key) for key in ("provider", "provider_ready", "provider_error")
    }
    request = fixture.request()
    tools_used = []

    def call(tool, arguments):
        tools_used.append(tool)
        envelope = app.call("mcpServer/tool/call", {"threadId": thread_id, "server": SERVER,
                                                   "tool": tool, "arguments": arguments})
        assert envelope["isError"] is False, envelope
        return envelope["structuredContent"]

    fixture.started = time.monotonic()
    initial = call("start_task", {"request": request})
    run_id = initial["result"]["run_id"]
    closed = False
    try:
        if not fixture.effect_arrived.wait(timeout=fixture.limit + 3):
            snapshot = call("get_task", {"run_id": run_id})
            detail = {"scenario": fixture.mode, "request": request, "initial": initial,
                      "final_snapshot": snapshot, "fixture": fixture.state(),
                      "browser_entries": [p.name for p in browser_tmp.iterdir()]}
            (EVIDENCE / f"failed-{fixture.mode}.json").write_text(json.dumps(detail, indent=2)+"\n")
            raise AssertionError("The native submission never reached the fixture")
        effects, choices, errors = fixture.state()
        event, = effects
        assert len(choices) == 1 and errors == []
        assert event["observed_monotonic"] < fixture.started + fixture.limit
        assert not fixture.release_response.is_set() and not fixture.response_attempted.is_set()
        profile, = sorted(browser_tmp.glob("decision-browser-rust-cdp-*"))
        pid, = chrome_pids(profile)
        barrier = call("get_task", {"run_id": run_id})
        assert barrier["result"]["run_id"] == run_id
        assert barrier["pending_proposal"] is None and barrier["result"]["terminal"] == "running"
        cancel_at = None
        if fixture.mode == "cancel":
            cancel_at = time.monotonic()
            assert event["observed_monotonic"] <= cancel_at < fixture.started + fixture.limit
            call("cancel_task", {"run_id": run_id})

        wait_until = fixture.started + fixture.limit + 12
        while time.monotonic() < wait_until:
            final = call("get_task", {"run_id": run_id})
            result = final["result"]
            if result["terminal"] not in ("queued", "running", "awaiting_human_admission") and "total" in result["timings"]:
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("The original run did not settle")
        observed_at = time.monotonic()
        assert not fixture.response_attempted.is_set()
        assert result["terminal"] == "outcome_unknown" and result["reason"] == "action_outcome_unknown", result
        assert result["run_id"] == run_id and final["pending_proposal"] is None
        assert result["usage"]["steps"] == result["usage"]["calls"] == 1
        terminal_record = {
            "scenario": fixture.mode, "run_id": run_id, "request": request,
            "initial_snapshot": initial, "barrier_snapshot": barrier, "final_snapshot": final,
            "effects": effects, "choices": choices, "errors": errors,
        }
        (EVIDENCE / f"after-{fixture.mode}-terminal.json").write_text(json.dumps(terminal_record, indent=2) + "\n")
        assert result["artifact_ids"] == [] and result["recovery"]["continuation_available"] is False
        assert result["recovery"]["action_ordinal"] == 1 and result["recovery"]["dispatch"] == "completed"
        proof = result["recovery"]["proof"]
        assert proof["version"] == 1 and proof["snapshot"] == 1
        assert proof["operation"] == "submit"
        assert len(proof["target_fingerprint"]) == 64 and all(c in "0123456789abcdef" for c in proof["target_fingerprint"])
        assert proof["proposal_binding"] == "not_applicable" and proof["proposal_correlation"] is None
        assert proof["input_phase"] == "completed" and proof["input_completion"] == "acknowledged"
        assert proof["released_controls"] == "acknowledged"
        assert proof["cdp"] == "unknown" and proof["origin_guard"] == "configured"
        assert proof["effect_correlation"] == "unknown" and proof["route_basis"] == "none"
        code = "cancelled" if fixture.mode == "cancel" else "budget_limit"
        assert proof["failure_stage"] == "action_settlement" and proof["failure_code"] == code
        assert f"browser:stage=action_settlement code={code}" in result["evidence"], result
        closed = not profile.exists() and not chrome_pids(profile)
        assert closed, "The dedicated Chrome profile is still active"

        released_at = time.monotonic()
        fixture.release_response.set()
        assert fixture.response_attempted.wait(timeout=4)
        assert observed_at <= released_at <= fixture.response_attempted_at
        assert call("get_task", {"run_id": run_id}) == final
        final_effects, final_choices, final_errors = fixture.state()
        assert final_effects == effects and final_choices == choices and final_errors == []
        assert tools_used.count("start_task") == 1
        assert tools_used.count("cancel_task") == int(fixture.mode == "cancel")
        return {
            "scenario": fixture.mode, "request": request, "run_id": run_id, "calls": tools_used,
            "start_task_calls": 1, "model_turns_started": 0, "forms_received": 0, "form_responses_sent": 0,
            "no_response_until_final_result": True, "owned_chrome_pid": pid, "chrome_and_profile_closed": True,
            "effect_events": final_effects, "model_choices": final_choices,
            "seconds_to_effect": event["observed_monotonic"] - fixture.started,
            "seconds_to_cancel_request": cancel_at - fixture.started if cancel_at is not None else None,
            "seconds_to_final_result": observed_at - fixture.started,
            "seconds_to_http_response_release": released_at - fixture.started,
            "seconds_to_http_response_attempt": fixture.response_attempted_at - fixture.started,
            "at_effect_barrier_snapshot": barrier, "final_snapshot": final, "stable_after_response_release": True, "recovery_proof_contract_checked": True,
        }
    finally:
        if not closed and app.proc.poll() is None:
            call("cancel_task", {"run_id": run_id})


def main():
    sha = PROBE["sha"]
    cases = []
    for mode in ("cancel", "deadline"):
        with tempfile.TemporaryDirectory(prefix="decision-t16-after-", dir=os.environ["RUNNER_TEMP"]) as temp:
            provider = Path(temp).resolve() / "local-provider.json"
            with counter(mode) as fixture:
                provider.write_text(json.dumps({"version": 1, "provider": "local", "model": "nimble-latest",
                                               "endpoint": fixture.origin + "/v1/systemone"}))
                provider.chmod(0o600)
                with PROBE["installed_candidate"](provider) as (codex, project, env, expected):
                    codex_version = PROBE["command"]([codex, "--version"], project, env).strip()
                    assert codex_version == "codex-cli 0.175.0"

                    def exercise(app, thread_id, capabilities):
                        return check(app, thread_id, capabilities, fixture, Path(env["TMPDIR"]))

                    result, _ = PROBE["verify_app_server"](codex, project, env, expected, exercise)
                    cases.append(result)
                    (EVIDENCE / f"after-{mode}-case.json").write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    print(json.dumps({
        "status": "PASS_CODEX_CANCEL_AND_EXPIRY_AFTER_NATIVE_SUBMISSION",
        "source_commit": PROBE["SOURCE"], "archive_sha256": PROBE["ARCHIVE_SHA"],
        "registered_binary_sha256": PROBE["BINARY_SHA"], "codex_version": codex_version,
        "codex_binary_sha256": sha(Path(codex).resolve()),
        "host": {"system": platform.system(), "machine": platform.machine(), "kernel": platform.release()},
        "external_provider_calls": 0, "human_T16": "PENDING", "cases": cases,
        "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
        "github_run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
    }, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
