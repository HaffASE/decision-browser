from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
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


def trial(app, thread_id, capabilities, request, oracle):
    assert capabilities["provider"] == "local" and capabilities["provider_ready"] is True
    assert oracle("oracle")["observed"] == []

    def params(tool, arguments):
        return {"threadId": thread_id, "server": SERVER, "tool": tool, "arguments": arguments}

    def call(tool, arguments):
        result = app.call("mcpServer/tool/call", params(tool, arguments))
        assert result["isError"] is False, result
        return result["structuredContent"]

    initial = call("start_task", {"request": request})
    run_id = initial["result"]["run_id"]
    result = initial
    try:
        deadline = time.monotonic() + 30
        while not result["pending_proposal"] and time.monotonic() < deadline:
            assert result["result"]["terminal"] in {"queued", "running"}, result
            time.sleep(0.05)
            result = call("get_task", {"run_id": run_id})
        proposal = result["pending_proposal"]
        assert result["result"]["run_id"] == run_id
        assert result["result"]["terminal"] == "awaiting_human_admission"
        assert proposal["kind"] == "beta" and proposal["action_ordinal"] == 1
        assert proposal["operation"] == "click" and proposal["classification"] == "unresolved"
        assert proposal["description"] == 'Click "Departure"'
        binding = {key: proposal[key] for key in ("run_id", "proposal_id", "digest")}
        assert binding["run_id"] == run_id
        present_id = app.request("mcpServer/tool/call", params("present_admission", binding))
        form = wait_for_form(app, present_id, thread_id, binding)
        assert oracle("oracle")["observed"] == []
    finally:
        result = call("cancel_task", {"run_id": run_id})
        deadline = time.monotonic() + 12
        while result["result"]["terminal"] in {"queued", "running"} and time.monotonic() < deadline:
            time.sleep(0.05)
            result = call("get_task", {"run_id": run_id})
        assert result["result"]["run_id"] == run_id
    assert result["result"]["terminal"] == "cancelled", result
    assert result["result"]["usage"]["steps"] == 0
    assert result["pending_proposal"] is None and result["result"]["artifact_ids"] == []
    effects = oracle("oracle")
    assert effects["observed"] == [] and effects["success"] is False
    return {
        "run_id": run_id, "start_task_calls": 1, "model_turns_started": 0,
        "startup_forms": 0, "forms_received": 1, "form_responses_sent": 0,
        "proposal": proposal, "form": form, "final_snapshot": result,
        "independent_fixture_oracle": effects,
    }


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
    sha = PROBE["sha"]
    with tempfile.TemporaryDirectory(prefix="decision-t16-calendar-", dir=os.environ["RUNNER_TEMP"]) as temp:
        profile = Path(temp) / "local-provider.json"
        with calendar_fixture(host) as (ready, oracle), local_decision_provider(profile) as (choices, errors):
            request = product_request(ready["request"])
            with PROBE["installed_candidate"](profile) as (codex, project, env, expected):
                def exercise(app, thread_id, capabilities):
                    return trial(app, thread_id, capabilities, request, oracle)

                observed, _ = PROBE["verify_app_server"](codex, project, env, expected, exercise)
                assert len(choices) == 1 and not errors, (choices, errors)
    result = {
        "status": "PASS_CODEX_CALENDAR_FORM_DELIVERY_AND_CANCEL_BEFORE_INPUT",
        "source_commit": PROBE["SOURCE"], "archive_sha256": PROBE["ARCHIVE_SHA"],
        "registered_binary_sha256": PROBE["BINARY_SHA"],
        "codex_binary_sha256": sha(Path(codex).resolve()),
        "fixture_host_sha256": sha(host), "fixture_request": ready, "mcp_request": request,
        "local_test_provider_choices": choices, "external_provider_calls": 0,
        "human_T16": "PENDING",
        **observed,
    }
    print(json.dumps(result, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
