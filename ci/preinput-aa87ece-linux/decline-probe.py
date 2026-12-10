from pathlib import Path
import hashlib
import json
import os
import platform
import runpy
import tempfile
import time


HERE = Path(__file__).resolve().parent
OUT = Path(os.environ["T16_PREINPUT_EVIDENCE"]).resolve() / "synthetic-decline"
CALENDAR = runpy.run_path(str(HERE / "calendar-form-probe.py"))
PROBE = CALENDAR["PROBE"]
SERVER = PROBE["SERVER"]


def exercise(app, thread_id, capabilities, request, oracle, browser_tmp):
    assert capabilities["provider"] == "local" and capabilities["provider_ready"] is True
    assert oracle("oracle")["observed"] == []
    used = []

    def params(tool, arguments):
        used.append(tool)
        return {"threadId": thread_id, "server": SERVER, "tool": tool, "arguments": arguments}

    def call(tool, arguments, expected_error=None):
        envelope = app.call("mcpServer/tool/call", params(tool, arguments))
        if expected_error is None:
            assert envelope["isError"] is False, envelope
        else:
            assert envelope["isError"] is True and envelope["structuredContent"]["error"] == expected_error, envelope
        return envelope["structuredContent"]

    initial = call("start_task", {"request": request})
    run_id = initial["result"]["run_id"]
    finished = False
    try:
        current = initial
        due = time.monotonic() + 25
        while not current["pending_proposal"] and time.monotonic() < due:
            assert current["result"]["terminal"] in {"queued", "running"}, current
            time.sleep(0.05)
            current = call("get_task", {"run_id": run_id})
        proposal = current["pending_proposal"]
        assert current["result"]["terminal"] == "awaiting_human_admission"
        assert proposal["run_id"] == run_id and proposal["action_ordinal"] == 1
        assert proposal["description"] == 'Click "Departure"' and proposal["classification"] == "unresolved"
        binding = {key: proposal[key] for key in ("run_id", "proposal_id", "digest")}
        presentation = app.request("mcpServer/tool/call", params("present_admission", binding))
        form = CALENDAR["wait_for_form"](app, presentation, thread_id, binding)
        requests = [event for event in app.received if event.get("method") == "mcpServer/elicitation/request"]
        assert len(requests) == 1 and requests[0]["params"] == form
        server_request = requests[0]
        assert form["threadId"] == thread_id and form["serverName"] == SERVER
        profile, = browser_tmp.glob("decision-browser-rust-cdp-*")
        pid, = CALENDAR["chrome_for_profile"](profile)
        assert oracle("oracle")["observed"] == []
        sent_at = time.time()
        assert sent_at < proposal["expires_at"]
        answer = {"id": server_request["id"], "result": {"action": "decline"}}
        app.proc.stdin.write(json.dumps(answer) + "\n")
        app.proc.stdin.flush()
        due = time.monotonic() + 12
        while time.monotonic() < due:
            current = call("get_task", {"run_id": run_id})
            result = current["result"]
            if result["terminal"] == "blocked" and "total" in result["timings"] and not profile.exists() and not CALENDAR["chrome_for_profile"](profile):
                break
            time.sleep(0.05)
        (OUT / "terminal.json").write_text(json.dumps({
            "initial": initial, "proposal": proposal, "form_request": server_request,
            "synthetic_answer": answer, "final_snapshot": current,
        }, indent=2) + "\n")
        result = current["result"]
        assert result["run_id"] == run_id and result["terminal"] == "blocked" and result["reason"] == "admission_declined", current
        assert result["usage"]["steps"] == 0 and result["artifact_ids"] == [] and current["pending_proposal"] is None
        assert not profile.exists() and not CALENDAR["chrome_for_profile"](profile)
        recovery = result["recovery"]
        proof = recovery["proof"]
        assert recovery["run_id"] == run_id and recovery["action_ordinal"] == 1 and recovery["dispatch"] == "not_dispatched"
        assert not recovery["continuation_available"]
        assert proof["proposal_binding"] == "sha256" and proof["proposal_correlation"] == hashlib.sha256(proposal["proposal_id"].encode()).hexdigest()
        assert proof["target_fingerprint"] == hashlib.sha256(proposal["target"].encode()).hexdigest()
        assert proof["input_phase"] == "before_input" and proof["input_completion"] == "not_dispatched"
        assert proof["failure_stage"] == "task_lifecycle" and proof["failure_code"] == "admission_declined"
        replies = [event for event in app.received if event.get("id") == presentation and "method" not in event]
        assert len(replies) == 1
        original = replies[0]["result"]
        assert original["isError"] is False and original["structuredContent"]["result"]["reason"] == "admission_declined", original
        stale = call("present_admission", binding, expected_error="presentation_resolved")
        assert call("get_task", {"run_id": run_id}) == current
        effects = oracle("oracle")
        assert effects["observed"] == [] and effects["success"] is False
        assert used.count("start_task") == 1 and used.count("cancel_task") == 0
        finished = True
        return {
            "run_id": run_id, "proposal": proposal, "form_request": server_request,
            "synthetic_answer": answer, "answer_source": "AUTOMATED_NEGATIVE_CONTROL",
            "answer_sent_at": sent_at, "answer_before_expiry": True,
            "forms_received": 1, "synthetic_decline_responses_sent": 1,
            "human_responses_sent": 0, "startup_forms": 0, "start_task_calls": 1,
            "cancel_task_calls": 0, "model_turns_started": 0,
            "final_snapshot": current, "independent_fixture_oracle": effects,
            "original_presentation_reply": replies[0], "stale_presentation": stale,
            "owned_chrome_pid_before_decline": pid, "owned_browser_and_profile_closed": True,
            "app_server_received_messages": app.received,
            "physical_cdp_input_command_count": None,
            "input_evidence_scope": "product step counter and independent fixture event oracle",
        }
    finally:
        if not finished and app.proc.poll() is None:
            call("cancel_task", {"run_id": run_id})


def main():
    host = Path(os.environ["T16_FIXTURE_HOST"]).resolve()
    assert PROBE["sha"](host) == os.environ["T16_HOST_SHA"]
    with tempfile.TemporaryDirectory(prefix="decline-provider-", dir=os.environ["RUNNER_TEMP"]) as temp:
        profile = Path(temp) / "local-provider.json"
        with CALENDAR["calendar_fixture"](host) as (ready, oracle), CALENDAR["local_decision_provider"](profile) as (choices, errors):
            request = CALENDAR["product_request"](ready["request"])
            with PROBE["installed_candidate"](profile) as (codex, project, env, expected):
                version = PROBE["command"]([codex, "--version"], project, env).strip()
                assert version == "codex-cli 0.175.0"
                observed, _ = PROBE["verify_app_server"](
                    codex, project, env, expected,
                    lambda app, thread, capabilities: exercise(app, thread, capabilities, request, oracle, Path(env["TMPDIR"])),
                )
                assert len(choices) == 1 and errors == []
    print(json.dumps({
        "status": "PASS_NATIVE_CODEX_FIXTURE_SYNTHETIC_DECLINE_BEFORE_INPUT",
        "source_commit": PROBE["SOURCE"], "archive_sha256": PROBE["ARCHIVE_SHA"],
        "registered_binary_sha256": PROBE["BINARY_SHA"], "codex_version": version,
        "codex_binary_sha256": PROBE["sha"](Path(codex).resolve()),
        "fixture_host_sha256": PROBE["sha"](host), "fixture_request": ready,
        "mcp_request": request, "local_test_provider_choices": choices,
        "external_provider_calls": 0, "paid_calls": 0,
        "host": {"system": platform.system(), "machine": platform.machine(),
                 "kernel": platform.release(), "ubuntu": platform.freedesktop_os_release()["VERSION_ID"]},
        "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
        "github_run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
        "human_T16": "PENDING", **observed,
    }, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
