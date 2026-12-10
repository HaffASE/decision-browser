import json
import os
import platform
from pathlib import Path
from queue import Empty
import runpy
import subprocess
import tempfile
import time
import tomllib


HERE = Path(__file__).resolve().parent
CALENDAR = runpy.run_path(str(HERE / "calendar-form-probe.py"))
PROBE = CALENDAR["PROBE"]
SERVER = CALENDAR["SERVER"]
REPO = CALENDAR["REPO"]
HOST_SHA = os.environ["T16_HOST_SHA"]
EVIDENCE = Path(os.environ["T16_CLIENT_EVIDENCE"]).resolve()


def chrome_for_profile(profile):
    process_list = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True, timeout=5)
    marker = f"--user-data-dir={profile}"
    return [
        int(line.split(None, 1)[0])
        for line in process_list.splitlines()
        if marker in line and " --type=" not in line
        and Path(line.split(None, 2)[1]).name in {"chrome", "chromium", "google-chrome"}
    ]


def await_expiry(app, request_id, due):
    reply = None
    deadline = due + 7
    while time.monotonic() < deadline:
        if reply is not None and time.monotonic() >= due:
            break
        try:
            event = app.receive(min(1, max(0.01, deadline - time.monotonic())))
        except Empty:
            assert app.proc.poll() is None, "App Server exited while the form was pending"
            continue
        if "id" in event and "method" in event:
            raise AssertionError(f"Unexpected second form or server request: {event['method']}")
        if event.get("id") == request_id:
            assert reply is None, "The original tool call resolved twice"
            reply = {
                "received_at": time.time(), "received_monotonic": time.monotonic(),
                "result": event.get("result"), "rpc_error": event.get("error"),
            }
    return reply


def trial(app, thread_id, capabilities, request, oracle, browser_tmp):
    assert capabilities["provider"] == "local" and capabilities["provider_ready"] is True
    assert oracle("oracle")["observed"] == []
    assert request["limits"]["max_seconds"] == 75
    sent = []

    def params(tool, arguments):
        sent.append(tool)
        return {"threadId": thread_id, "server": SERVER, "tool": tool, "arguments": arguments}

    def call(tool, arguments, expected_error=None):
        message = app.call("mcpServer/tool/call", params(tool, arguments))
        if expected_error is None:
            assert message["isError"] is False, message
        else:
            assert message["isError"] is True and message["structuredContent"]["error"] == expected_error, message
        return message["structuredContent"]

    started_at = time.time()
    initial = call("start_task", {"request": request})
    run_id = initial["result"]["run_id"]
    final = initial
    expired = False
    try:
        deadline = time.monotonic() + 25
        while not final["pending_proposal"] and time.monotonic() < deadline:
            assert final["result"]["terminal"] in {"queued", "running"}, final
            time.sleep(0.1)
            final = call("get_task", {"run_id": run_id})
        proposal = final["pending_proposal"]
        assert final["result"]["terminal"] == "awaiting_human_admission"
        assert proposal["kind"] == "beta" and proposal["action_ordinal"] == 1
        assert proposal["description"] == 'Click "Departure"' and proposal["run_id"] == run_id
        binding = {name: proposal[name] for name in ("run_id", "proposal_id", "digest")}
        present_id = app.request("mcpServer/tool/call", params("present_admission", binding))
        form = CALENDAR["wait_for_form"](app, present_id, thread_id, binding)
        form_at = time.time()
        sent_before_wait = len(sent)
        due = time.monotonic() + proposal["expires_at"] - form_at
        assert 55 < due - time.monotonic() <= 75, proposal
        profiles = sorted(browser_tmp.glob("decision-browser-rust-cdp-*"))
        profile, = profiles
        pid, = chrome_for_profile(profile)

        original_reply = await_expiry(app, present_id, due)
        assert len(sent) == sent_before_wait
        checked_at = time.time()
        assert checked_at >= proposal["expires_at"] - 0.25
        cleanup_limit = time.monotonic() + 12
        while time.monotonic() < cleanup_limit:
            final = call("get_task", {"run_id": run_id})
            if final["result"]["reason"] == "admission_expired" and "total" in final["result"]["timings"] and not profile.exists() and not chrome_for_profile(profile):
                break
            time.sleep(0.1)
        expired = (
            final["result"]["run_id"] == run_id
            and final["result"]["terminal"] == "blocked"
            and final["result"]["reason"] == "admission_expired"
            and final["pending_proposal"] is None
            and not profile.exists()
            and not chrome_for_profile(profile)
        )
        assert expired, final
        assert final["result"]["usage"]["steps"] == 0 and final["result"]["artifact_ids"] == []
        (EVIDENCE / "calendar-expiry-terminal.json").write_text(json.dumps({
            "proposal": proposal, "final_snapshot": final, "run_id": run_id,
        }, indent=2) + "\n")
        recovery = final["result"]["recovery"]
        assert recovery["run_id"] == run_id and recovery["action_ordinal"] == 1
        assert recovery["dispatch"] == "not_dispatched" and recovery["continuation_available"] is False
        proof = recovery["proof"]
        digest = __import__("hashlib").sha256
        assert proof["version"] == 1 and proof["snapshot"] == 1 and proof["operation"] == "click"
        assert proof["target_fingerprint"] == digest(proposal["target"].encode()).hexdigest()
        assert proof["proposal_binding"] == "sha256" and proof["proposal_correlation"] == digest(proposal["proposal_id"].encode()).hexdigest()
        assert proof["input_phase"] == "before_input" and proof["input_completion"] == "not_dispatched"
        assert proof["released_controls"] == proof["cdp"] == proof["origin_guard"] == proof["effect_correlation"] == "unknown"
        assert proof["route_basis"] == "none" and proof["failure_stage"] == "task_lifecycle" and proof["failure_code"] == "admission_expired"
        stale = call("present_admission", binding, expected_error="presentation_resolved")
        assert call("get_task", {"run_id": run_id}) == final
        effects = oracle("oracle")
        assert effects["observed"] == [] and effects["success"] is False
        return {
            "run_id": run_id, "start_task_calls": sent.count("start_task"), "model_turns_started": 0,
            "startup_forms": 0, "forms_received": 1, "form_responses_sent": 0,
            "tool_requests_sent_while_waiting_for_expiry": 0,
            "started_at": started_at, "form_received_at": form_at, "checked_at": checked_at,
            "deadline_slack_seconds": proposal["expires_at"] - form_at,
            "proposal": proposal, "form": form,
            "original_presentation_reply": original_reply, "stale_presentation": stale,
            "owned_browser_pid_before_expiry": pid, "owned_browser_and_profile_closed": True,
            "final_snapshot": final, "independent_fixture_oracle": effects, "recovery_proof_contract_checked": True,
        }
    finally:
        if not expired and app.proc.poll() is None:
            call("cancel_task", {"run_id": run_id})


def main():
    sha = PROBE["sha"]
    host = Path(os.environ["T16_FIXTURE_HOST"]).resolve()
    assert sha(host) == HOST_SHA
    with tempfile.TemporaryDirectory(prefix="decision-t16-expiry-", dir=os.environ["RUNNER_TEMP"]) as temp:
        profile = Path(temp) / "local-provider.json"
        with CALENDAR["calendar_fixture"](host) as (ready, oracle), CALENDAR["local_decision_provider"](profile) as (choices, errors):
            request = CALENDAR["product_request"](ready["request"])
            with PROBE["installed_candidate"](profile) as (codex, project, env, expected):
                registration = tomllib.loads((project / ".codex/config.toml").read_text())["mcp_servers"][SERVER]
                installed_tool_timeout = registration["tool_timeout_sec"]
                assert installed_tool_timeout == 180 and "tool_timeout_ms" not in registration
                codex_version = PROBE["command"]([codex, "--version"], project, env).strip()
                def exercise(app, thread_id, capabilities):
                    return trial(app, thread_id, capabilities, request, oracle, Path(env["TMPDIR"]))

                observed, _ = PROBE["verify_app_server"](codex, project, env, expected, exercise)
                assert len(choices) == 1 and not errors, (choices, errors)

    print(json.dumps({
        "status": "PASS_CODEX_CALENDAR_EXPIRY_BEFORE_INPUT",
        "source_commit": PROBE["SOURCE"], "archive_sha256": PROBE["ARCHIVE_SHA"],
        "registered_binary_sha256": PROBE["BINARY_SHA"], "codex_version": codex_version,
        "codex_binary_sha256": sha(Path(codex).resolve()),
        "fixture_host_sha256": sha(host), "fixture_request": ready, "mcp_request": request,
        "local_test_provider_choices": choices, "external_provider_calls": 0,
        "host": {"system": platform.system(), "machine": platform.machine(), "kernel": platform.release(),
                 "ubuntu": platform.freedesktop_os_release()["VERSION_ID"]},
        "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
        "github_run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
        "installed_codex_tool_timeout_seconds": installed_tool_timeout, "human_T16": "PENDING", **observed,
    }, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
