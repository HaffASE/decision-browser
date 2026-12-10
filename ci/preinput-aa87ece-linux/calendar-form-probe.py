from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import platform
from pathlib import Path
import runpy
import select
import subprocess
import tempfile
import threading
import time


HERE = Path(__file__).resolve().parent
PROBE = runpy.run_path(str(HERE / "app-server-installed-probe.py"))
REPO = PROBE["REPO"]
SERVER = PROBE["SERVER"]
EVIDENCE = Path(os.environ["T16_PREINPUT_EVIDENCE"]).resolve()


@contextmanager
def calendar_fixture(executable):
    process = subprocess.Popen([executable, "calendar"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               text=True)
    ready = None

    def read():
        if not select.select([process.stdout], [], [], 5)[0]:
            raise TimeoutError("Calendar fixture did not respond")
        line = process.stdout.readline()
        if not line:
            raise EOFError("Calendar fixture exited before replying")
        return json.loads(line)

    def rpc(operation):
        process.stdin.write(operation + "\n")
        process.stdin.flush()
        return read()

    try:
        ready = read()
        assert ready["case"] == "calendar"
        yield ready, rpc
    finally:
        try:
            if ready is not None and process.poll() is None:
                assert rpc("close") == {"closed": True}
                assert process.wait(timeout=6) == 0
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=4)
            process.stdin.close()
            process.stdout.close()


@contextmanager
def local_decision_provider(profile):
    choices = []
    errors = []

    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            try:
                assert self.path == "/v1/systemone" and not self.headers.get("Authorization")
                assert not choices, "A second decision was requested"
                body = self.rfile.read(int(self.headers["Content-Length"]))
                options = json.loads(body)["questions"]["action"]["criteria"]
                key, = [key for key, label in options.items() if label.startswith('Click "Departure"')]
                choices.append(options[key])
                reply = json.dumps({
                    "model": "nimble-latest", "usage": {"input_tokens": 1, "output_tokens": 1},
                    "answers": {"action": {"type": "choice", "choice": key, "confidence": 1,
                                           "probabilities": {item: float(item == key) for item in options}}},
                }).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(reply)))
                self.end_headers()
                self.wfile.write(reply)
            except Exception as error:
                errors.append(str(error))
                self.send_error(422)

    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        profile.write_text(json.dumps({
            "version": 1, "provider": "local", "model": "nimble-latest",
            "endpoint": f"http://127.0.0.1:{server.server_port}/v1/systemone",
        }))
        profile.chmod(0o600)
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield choices, errors
        finally:
            server.shutdown()
            thread.join()


def chrome_for_profile(profile):
    lines = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True, timeout=5)
    marker = f"--user-data-dir={profile}"
    return [int(line.split(None, 1)[0]) for line in lines.splitlines()
            if marker in line and " --type=" not in line
            and Path(line.split(None, 2)[1]).name in {"chrome", "chromium", "google-chrome"}]


def trial(app, thread_id, capabilities, request, oracle, browser_tmp):
    assert capabilities["provider"] == "local" and capabilities["provider_ready"] is True
    assert oracle("oracle")["observed"] == []
    tools = []
    def params(tool, arguments):
        tools.append(tool)
        return {"threadId": thread_id, "server": SERVER, "tool": tool, "arguments": arguments}
    def call(tool, arguments, expected_error=None):
        result = app.call("mcpServer/tool/call", params(tool, arguments))
        if expected_error is None:
            assert result["isError"] is False, result
        else:
            assert result["isError"] is True and result["structuredContent"]["error"] == expected_error, result
        return result["structuredContent"]
    initial = call("start_task", {"request": request})
    run_id = initial["result"]["run_id"]
    current = initial
    cancelled = False
    try:
        deadline = time.monotonic() + 30
        while not current["pending_proposal"] and time.monotonic() < deadline:
            assert current["result"]["terminal"] in {"queued", "running"}, current
            time.sleep(0.05)
            current = call("get_task", {"run_id": run_id})
        proposal = current["pending_proposal"]
        assert current["result"]["run_id"] == run_id and current["result"]["terminal"] == "awaiting_human_admission"
        assert proposal["kind"] == "beta" and proposal["action_ordinal"] == 1
        assert proposal["operation"] == "click" and proposal["classification"] == "unresolved"
        assert proposal["description"] == 'Click "Departure"'
        binding = {key: proposal[key] for key in ("run_id", "proposal_id", "digest")}
        assert binding["run_id"] == run_id
        present_id = app.request("mcpServer/tool/call", params("present_admission", binding))
        form = wait_for_form(app, present_id, thread_id, binding)
        form_received_at = time.time()
        assert oracle("oracle")["observed"] == []
        profile, = browser_tmp.glob("decision-browser-rust-cdp-*")
        pid, = chrome_for_profile(profile)
        cancel_sent_at = time.time()
        assert cancel_sent_at < proposal["expires_at"]
        current = call("cancel_task", {"run_id": run_id})
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            current = call("get_task", {"run_id": run_id})
            value = current["result"]
            if value["terminal"] == "cancelled" and "total" in value["timings"] and not profile.exists() and not chrome_for_profile(profile):
                break
            time.sleep(0.05)
        value = current["result"]
        (EVIDENCE / "cancel-terminal.json").write_text(json.dumps({"initial": initial, "proposal": proposal, "form": form, "final_snapshot": current}, indent=2) + "\n")
        assert value["terminal"] == "cancelled" and value["reason"] == "cancelled", current
        assert value["run_id"] == run_id and value["usage"]["steps"] == 0
        assert current["pending_proposal"] is None and value["artifact_ids"] == []
        assert not profile.exists() and not chrome_for_profile(profile)
        recovery = value["recovery"]
        proof = recovery["proof"]
        digest = __import__("hashlib").sha256
        assert recovery["run_id"] == run_id and recovery["action_ordinal"] == 1 and recovery["dispatch"] == "not_dispatched"
        assert not recovery["continuation_available"]
        assert proof["proposal_binding"] == "sha256" and proof["proposal_correlation"] == digest(proposal["proposal_id"].encode()).hexdigest()
        assert proof["target_fingerprint"] == digest(proposal["target"].encode()).hexdigest()
        assert proof["input_phase"] == "before_input" and proof["input_completion"] == "not_dispatched"
        assert proof["released_controls"] == proof["cdp"] == proof["origin_guard"] == proof["effect_correlation"] == "unknown"
        assert proof["failure_code"] == "cancelled" and proof["failure_stage"] == "task_lifecycle"
        replies = [event for event in app.received if event.get("id") == present_id and "method" not in event]
        assert len(replies) == 1, replies
        original_reply = replies[0]
        assert original_reply["result"]["isError"] is True and original_reply["result"]["structuredContent"]["error"] == "cancelled", original_reply
        stale = call("present_admission", binding, expected_error="presentation_resolved")
        assert call("get_task", {"run_id": run_id}) == current
        effects = oracle("oracle")
        assert effects["observed"] == [] and effects["success"] is False
        assert tools.count("start_task") == tools.count("cancel_task") == 1
        cancelled = True
        return {"run_id": run_id, "start_task_calls": 1, "cancel_task_calls": 1,
                "model_turns_started": 0, "startup_forms": 0, "forms_received": 1, "form_responses_sent": 0,
                "proposal": proposal, "form": form, "form_received_at": form_received_at,
                "cancel_sent_at": cancel_sent_at, "cancel_before_expiry": True,
                "original_presentation_reply": original_reply, "stale_presentation": stale,
                "final_snapshot": current, "independent_fixture_oracle": effects,
                "owned_chrome_pid_before_cancel": pid, "owned_browser_and_profile_closed": True,
                "recovery_proof_contract_checked": True, "app_server_received_messages": app.received,
                "physical_cdp_input_command_count": None,
                "input_evidence_scope": "product step counter and independent fixture event oracle"}
    finally:
        if not cancelled and app.proc.poll() is None:
            call("cancel_task", {"run_id": run_id})


def wait_for_form(app, present_id, thread_id, binding):
    deadline = time.monotonic() + 12
    while (remaining := deadline - time.monotonic()) > 0:
        event = app.receive(remaining)
        if "id" in event and "method" in event:
            assert event["method"] == "mcpServer/elicitation/request", event["method"]
            form = event["params"]
            assert form["threadId"] == thread_id and form["serverName"] == SERVER and form["mode"] == "form"
            assert form["requestedSchema"]["required"] == ["reviewed"]
            assert form["requestedSchema"]["properties"]["reviewed"]["type"] == "boolean"
            message = form["message"]
            displayed, _ = json.JSONDecoder().raw_decode(message[message.index("{"):])
            assert {key: displayed[key] for key in binding} == binding
            return form
        assert not (event.get("id") == present_id and "method" not in event), event
    raise TimeoutError("App Server did not emit an elicitation request")


def product_request(fixture_request):
    kinds = {"text_equals": "text", "value_equals": "value", "url_equals": "route"}
    checks = []
    for fixture_check in fixture_request["checks"]:
        kind = kinds[fixture_check["type"]]
        check = {"kind": kind, "expected": fixture_check["value"]}
        if kind != "route":
            check["target"] = fixture_check["target"]
        checks.append(check)
    return {**fixture_request, "checks": checks}


def main():
    host = Path(os.environ["T16_FIXTURE_HOST"]).resolve()
    assert PROBE["sha"](host) == os.environ["T16_HOST_SHA"]
    sha = PROBE["sha"]
    with tempfile.TemporaryDirectory(prefix="decision-t16-calendar-", dir=os.environ["RUNNER_TEMP"]) as temp:
        profile = Path(temp) / "local-provider.json"
        with calendar_fixture(host) as (ready, oracle), local_decision_provider(profile) as (choices, errors):
            request = product_request(ready["request"])
            with PROBE["installed_candidate"](profile) as (codex, project, env, expected):
                codex_version = PROBE["command"]([codex, "--version"], project, env).strip()
                assert codex_version == "codex-cli 0.175.0"
                def exercise(app, thread_id, capabilities):
                    return trial(app, thread_id, capabilities, request, oracle, Path(env["TMPDIR"]))

                observed, _ = PROBE["verify_app_server"](codex, project, env, expected, exercise)
                assert len(choices) == 1 and not errors, (choices, errors)
    result = {
        "status": "PASS_CODEX_CALENDAR_FORM_DELIVERY_AND_CANCEL_BEFORE_INPUT",
        "source_commit": PROBE["SOURCE"], "archive_sha256": PROBE["ARCHIVE_SHA"],
        "registered_binary_sha256": PROBE["BINARY_SHA"],
        "codex_version": codex_version,
        "host": {"system": platform.system(), "machine": platform.machine(),
                 "kernel": platform.release(), "ubuntu": platform.freedesktop_os_release()["VERSION_ID"]},
        "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
        "github_run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
        "codex_binary_sha256": sha(Path(codex).resolve()),
        "fixture_host_sha256": sha(host), "fixture_request": ready, "mcp_request": request,
        "local_test_provider_choices": choices, "external_provider_calls": 0,
        "human_T16": "PENDING",
        **observed,
    }
    print(json.dumps(result, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
