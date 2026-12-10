"""Pure synthetic regression controls. No sockets, subprocesses or native execution."""
import copy
from contextlib import redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import re
import shutil
import tempfile
import unittest
from unittest.mock import patch

import deadline_case
import validate_limits as validate
import verify_wall
from wire_cap_case import WireCapCase, GOAL as WIRE_GOAL, MODEL as WIRE_MODEL
from wire_limiter import Limits, LoopbackMeter

HERE = Path(__file__).resolve().parent
BUILD_SHA = "a" * 64
TRANSPORT_SHA = "b" * 40
ORIGINAL_START = 10.0


def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n")


def change(path, action):
    value = json.loads(path.read_bytes())
    action(value)
    save(path, value)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def payload(engine, goal, model, number=0, wall_phase=None):
    url = "http://127.0.0.1:34567" + ("/start" if number == 0 else f"/page/{number}")
    history = []
    if wall_phase is not None:
        url = "http://127.0.0.1:34567/start"
        history = ["Wait for a changing page"] * wall_phase if engine == "db" else [{"kind": "wait"}] * wall_phase
    text = "Ready: checkpoint 2 of 2" if wall_phase == 2 else "Checkpoint reference text"
    page = {"url": url, "text": text, "title": "Owned control"}
    if engine == "db":
        label = 'Click "Continue"; path "/target"' if wall_phase is not None else f'Click "Continue to checkpoint {number + 1}"; path "/page/{number + 1}"'
        questions = {"action": {"type": "choice", "instructions": "Choose the actual offered action.",
                     "criteria": {"c0": label, "c1": "Wait for a changing page", "c2": "DONE — the requested goal is complete",
                                  "c3": "UNABLE — the requested goal cannot be completed with available controls"}}}
        state = {"goal": goal, "page": {"page": page, "recent_actions": history}}
    else:
        label = "Continue" if wall_phase is not None else f"Continue to checkpoint {number + 1}"
        questions = {"operation": {"type": "choice", "instructions": "Choose an offered operation.",
                                   "criteria": {"WAIT": "Wait", "CLICK": "Click", "DONE": "Done", "BLOCKED": "Blocked"}},
                     "click_target": {"type": "choice", "instructions": "Choose an offered link.",
                                      "criteria": {"e1": "[e1] link " + label}},
                     "goal_achieved": {"type": "noul", "instructions": "Goal complete?", "criteria": {"yes": "Complete"}}}
        state = {"goal": goal, "page": page, "recent_actions": history}
    return {"model": model, "state": state, "questions": questions}


def encoded(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def wall_case(root, engine):
    native_engine = "db" if engine == "decision-browser" else "jev"
    fixture = "http://127.0.0.1:34567/start"
    control = deadline_case.DeadlineCase(native_engine, True, root)
    control.fixture_url, control.target_url = fixture, fixture.replace("/start", "/target")
    elapsed = [4.1]
    meter = LoopbackMeter(Limits(12, 131072, 75), 0.0, clock=lambda: elapsed[0])
    rows, responses = [], []
    for phase, due in enumerate((28.0, 52.0, 76.0)):
        data = payload(native_engine, deadline_case.GOAL, deadline_case.MODEL, wall_phase=phase)
        raw = encoded(data)
        (root / f"provider-request-{phase + 1}.json").write_bytes(raw)
        elapsed[0] = (4.1, 28.1, 52.1)[phase]
        meter.reserve(len(raw))
        response, operation, label, completed, scheduled = control.scripted_response(data)
        rows.append({"ordinal": phase + 1, "bytes": len(raw), "sha256": sha(raw), "operation": operation,
                     "target_label": label, "completed_wait_actions": completed, "scheduled_ready_elapsed_seconds": scheduled,
                     "scripted_response": response, "scripted_response_ready_elapsed_seconds": due,
                     "received_monotonic_ns": int((ORIGINAL_START + elapsed[0]) * 1e9),
                     "handler_started_monotonic_ns": int((ORIGINAL_START + elapsed[0]) * 1e9),
                     "scripted_response_ready_monotonic_ns": int((ORIGINAL_START + due) * 1e9),
                     "released_model_response": phase < 2, "response_status": 200 if phase < 2 else 409,
                     "refusal": None if phase < 2 else "DeadlineElapsed", "client_write": "written"})
        responses.append({"incoming_ordinal": phase + 1, "elapsed_seconds": due, "released_to_caller": phase < 2})
    independent = {"engine": native_engine, "late": True, "timeout_seconds": 75.0, "shortened_diagnostic": False,
                   "injected_test_clock": False, "first_document_not_before_seconds": 4.0,
                   "wait_reply_schedule_seconds": [28.0, 52.0], "click_reply_at_seconds": 76.0,
                   "goal": deadline_case.GOAL, "model": deadline_case.MODEL, "fixture_url": fixture,
                   "start_page_sha256": sha(deadline_case.START_PAGE), "target_page_sha256": sha(deadline_case.TARGET_PAGE),
                   "started_monotonic_seconds": ORIGINAL_START, "started_monotonic_ns": int(ORIGINAL_START * 1e9),
                   "fixture_gets": [{"path": "/start", "monotonic_ns": int((ORIGINAL_START + .01) * 1e9),
                                     "response_finished_elapsed_seconds": 4.0, "response_status": 200}],
                   "fixture_effect_posts": [], "provider_errors": [], "provider_http": rows,
                   "listener_cleanup": {"closed": True, "handlers_joined": True, "listener_thread_alive": False,
                                        "finished_monotonic_ns": int((ORIGINAL_START + 76.1) * 1e9)},
                   "gate": {"requests": meter.snapshot(), "responses": responses}, "deadline_events": []}
    save(root / "deadline-case.json", independent)
    shutil.copyfile(root / "deadline-case.json", root / "independent-case.json")
    error = {"type": "TimeoutError", "message": "original pending observation timeout at cutoff", "monotonic_ns": int((ORIGINAL_START + 75.1) * 1e9)}
    first = "start_task" if engine == "decision-browser" else "browser_open"
    observed = {"native_result": None, "original_error": error, "methods": [first],
                "dispatch": [{"tool": first, "sent_monotonic_ns": int((ORIGINAL_START + .001) * 1e9), "elapsed_seconds": .001}],
                "registration_uninstalled": True, "viewport_configuration": {"JEV_RA_VIEWPORT": "900x557", "scope": "mcp_child_only"}}
    save(root / "original-error-before-cleanup.json", error)
    return independent, observed


def wire_case(root, engine, mode):
    native_engine = "db" if engine == "decision-browser" else "jev"
    case = WireCapCase(native_engine, mode, root)
    case.started_at = ORIGINAL_START
    case.meter = LoopbackMeter(Limits(12, 131072, 75), ORIGINAL_START, clock=lambda: ORIGINAL_START + .1)
    count = 12 if engine == "decision-browser" and mode == "attempts" else 13 if mode == "attempts" else 1 if engine == "decision-browser" else 2
    for index in range(count):
        number = index if engine == "decision-browser" else index // 2 if mode == "attempts" else index
        value = payload(native_engine, WIRE_GOAL, WIRE_MODEL, number=number)
        if mode == "bytes":
            page = value["state"]["page"]["page"] if native_engine == "db" else value["state"]["page"]
            page["text"] += "x" * (70000 - len(encoded(value)))
        with case.lock:
            row, status, result = case.record_provider(encoded(value))
        raw = encoded(result)
        (root / f"provider-response-{index + 1}.json").write_bytes(raw)
        row.update(http_status=status, response_sha256=sha(raw), response_bytes=len(raw), client_write=True,
                   ready_monotonic_ns=int((ORIGINAL_START + .2) * 1e9), finished_monotonic_ns=int((ORIGINAL_START + .3) * 1e9))
    case.gets = [{"path": "/start", "monotonic_ns": int((ORIGINAL_START + .01) * 1e9)}]
    case.cleanup.update(listener_closed=True, handlers_joined=True)
    independent = case.snapshot()
    save(root / "wire-cap-case.json", independent)
    shutil.copyfile(root / "wire-cap-case.json", root / "independent-case.json")
    first = "start_task" if engine == "decision-browser" else "browser_open"
    usage = {"steps": 12 if mode == "attempts" else 1, "calls": 12 if mode == "attempts" else 2,
             "input_bytes": independent["gate"]["admitted_model_handler_bytes"]}
    native_result = {"pending_proposal": None, "result": {"terminal": "limit_exceeded", "reason": "budget_limit", "usage": usage,
                     "evidence": ["budget:exhausted=" + ("provider_calls" if mode == "attempts" else "input_bytes")]}}
    observed = {"native_returned": True, "native_result": native_result, "wrapper_error": None,
                "original_start": ORIGINAL_START, "methods": [first], "registration_uninstalled": True,
                "native_outputs": [{"tool": first, "sent_monotonic_ns": int((ORIGINAL_START + .001) * 1e9), "elapsed_seconds": .001}],
                "viewport_configuration": {"JEV_RA_VIEWPORT": "900x557", "scope": "mcp_child_only"}}
    return independent, observed


def fixture(root):
    """Construct all six complete *synthetic* receipts without executing an engine."""
    host = {"system": "Darwin", "machine": "arm64", "python": "3.13.5", "uid": 501,
            "runner_os": "macOS", "runner_arch": "ARM64", "runner_environment": "github-hosted",
            "github_job": validate.JOB, "ref": validate.REF, "run_attempt": 1, "github_run_id": 123,
            "github_sha": TRANSPORT_SHA, "source_commit": validate.SOURCE, "source_tree": validate.TREE}
    save(root / "runner-host.json", host)
    save(root / "run-started.json", {"github_run_id": 123, "github_sha": TRANSPORT_SHA})
    build = {"status": "PASS", "smoke_pass": True, "source_commit": validate.SOURCE, "source_tree": validate.TREE,
             "source_worktree_clean": True, "private_paths_absent": True, "checkout_commit": TRANSPORT_SHA,
             "archive_filename": "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz", "binary_sha256": BUILD_SHA,
             "archive_sha256": "c" * 64, "bundle_manifest": {"sha256": BUILD_SHA, "target": "aarch64-apple-darwin", "version": "0.4.0"}, "host": host}
    save(root / "build/build.json", build)
    save(root / "chrome/chrome-input.json", {"version": validate.CHROME_VERSION, "sandbox_disabled": False,
         "download": {"sha256": validate.CHROME_ARCHIVE_SHA}, "extracted": {"binary_sha256": validate.CHROME_BINARY_SHA},
         "sha256_pins_checked_before_execution": True})
    observer_hash = re.search(r"--hash=sha256:([a-f0-9]{64})", (HERE / "db_websockets_requirements.txt").read_text()).group(1)
    save(root / "db-observer-install.json", {"install": [{"metadata": {"name": "websockets", "version": "15.0.1"},
         "download_info": {"archive_info": {"hashes": {"sha256": observer_hash}}}}]})
    commands, runs = [], []
    for index, stage in enumerate(validate.STAGES):
        log = {"original_sha256": sha(b""), "retained_sha256": sha(b""), "sanitized": False}
        commands.append({"stage": stage, "state": "completed", "attempts": 1, "exit_code": 0,
                         "pid": 200 + index, "command": ["owned-offline-test", stage], "stdout": log, "stderr": log})
        for stream in ("stdout", "stderr"):
            (root / (stage + "." + stream)).write_bytes(b"")
    save(root / "commands.json", commands)
    for index, name in enumerate(validate.CASE_NAMES):
        engine, mode = name.rsplit("-", 1)
        case = root / "cases" / name
        case.mkdir(parents=True)
        independent, observed = wall_case(case, engine) if mode == "wall75" else wire_case(case, engine, mode)
        runtime = f"/private/tmp/{'dl' if engine == 'decision-browser' else 'jd'}.synthetic-{index}"
        profile = runtime + "/chrome-profile"
        command = verify_wall.chrome_arguments("/private/tmp/chrome/Google Chrome for Testing", Path(profile))
        native = {"engine": engine, "native_attempts": 1, "product_configured_limits": dict(validate.LIMITS),
                  "bootstrap_error": None, "owned_processes_remaining": [], "profiles_remaining": [],
                  "external_provider_calls": 0, "paid_calls": 0, "scored_t19_trials": 0, "observed": observed,
                  "owned_runtime": runtime, "processes": [{"role": "chrome", "pid": 500 + index, "command": command, "exit_code": 0}],
                  "physical_dispatch_or_step_equivalence_proven": False}
        if engine == "decision-browser":
            native["processes"] = [{"role": "mcp", "pid": 400 + index,
                                    "command": [runtime + "/decision-browser", "serve", "--admission", "task_scope"], "exit_code": 0}]
        if mode == "wall75":
            native.update(late=True, diagnostic_seconds=75.0, physical_input_claim_limit="Synthetic test only")
            native["native_observation"] = verify_wall.classify_observation(native, independent)
        else:
            native["mode"] = mode
        browser_process = {"pid": 500 + index, "command": command, "executable_sha256": validate.CHROME_BINARY_SHA, "ancestor_mcp_pid": 400 + index}
        if engine == "decision-browser":
            browser_process.update(command=" ".join(command), arguments=command, executable=command[0])
        save(case / "browser-observation.json", {"processes": [browser_process],
             "cdp_version": {"Browser": "Chrome/" + validate.CHROME_VERSION}, "profile": profile,
             "target_url": "http://127.0.0.1:34567/start", "viewport": {"inner_width": 900, "inner_height": 557, "device_pixel_ratio": 1},
             "timezone": "UTC", "navigator_language": "en-US", "navigator_languages": ["en-US"], "locale": "en-US", "renderer_limit": None})
        save(case / "browser-version.json", {"Browser": "Chrome/" + validate.CHROME_VERSION})
        if engine == "decision-browser":
            build_sha = validate.sha(root / "build/build.json")
            native.update(source_commit=validate.SOURCE, source_tree=validate.TREE, build_proof_sha256=build_sha, binary_sha256=BUILD_SHA)
            cleanup = {"scratch_removed": True, "profiles_remaining": [], "owned_processes_remaining": [], "errors": [], "user_registries_accessed": False}
            native["cleanup"] = cleanup
            save(case / "cleanup.json", cleanup)
            marker = {"path": runtime, "uid": 501, "device": 1, "inode": 900 + index}
            save(case / "ownership.json", dict(marker, marker_sha256=sha((json.dumps(marker, indent=2) + "\n").encode())))
            venue = dict(host, github_ref=validate.REF)
            save(case / "host.json", venue)
            shutil.copyfile(root / "build/build.json", case / "build-proof.json")
            save(case / "installed.json", {"installed_sha256": BUILD_SHA, "launched_registered_command": True,
                 "registration": {"command": runtime + "/decision-browser", "args": ["serve", "--admission", "task_scope"]}, "build_proof_sha256": build_sha,
                 "source_commit": validate.SOURCE, "source_tree": validate.TREE, "archive_sha256": build["archive_sha256"]})
            save(case / "request.json", {"limits": dict(validate.LIMITS), "mode": "isolated", "goal": deadline_case.GOAL if mode == "wall75" else WIRE_GOAL})
        save(case / "native-case.json", native)
        if engine == "jev-ra":
            venue = {"RUNNER_OS": "macOS", "RUNNER_ARCH": "ARM64", "RUNNER_ENVIRONMENT": "github-hosted",
                     "GITHUB_REF": validate.REF, "GITHUB_JOB": validate.JOB, "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "1"}
            save(case / "native-host.json", dict(venue, system="Darwin", machine="arm64", python="3.13.5", engine=engine, case=mode))
            dependency = {"status": "VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES", "jev_ra_wheel_sha256": validate.WHEEL_SHA,
                          "public_index": "https://pypi.org/simple", "hashes_required": True, "binary_wheels_only": True,
                          "install_from_downloaded_wheels_only": True, "personal_configuration_read": False,
                          "installed": {"jev-ra": {"version": "0.2.8", "wheel_sha256": validate.WHEEL_SHA, "sources_sha256": dict(validate.SOURCE_PINS)},
                                        "browser-harness": {"version": "0.1.13"}}}
            save(case / "dependencies/dependency-verification.json", dependency)
            save(case / "runtime-cleanup.json", {"runtime": runtime, "runtime_removed": True, "dependency_runtime_removed": True,
                 "remaining_owned_processes": [], "owner_identity_verified": True, "cleanup_verified": True, "user_registry_paths_read_or_written": False})
            save(case / "runtime-wrapper-ownership.json", {"runtime": runtime, "uid": 501, "device": 1, "inode": 900 + index})
            save(case / "case-provenance.json", {"case": mode, "venue": venue, "chrome_sha256": validate.CHROME_BINARY_SHA,
                 "native_case_sha256": validate.sha(case / "native-case.json"), "dependency_verification_sha256": validate.sha(case / "dependencies/dependency-verification.json"),
                 "probe_sha256": validate.sha(HERE / "jev_probe.py"), "runner_error": None, "native_probe_exit_code": 0, "cleanup_verified": True})
        runs.append({"name": name, "engine": engine, "case": mode, "native_attempts": 1, "exit_code": 0, "state": "completed",
                     "evidence_directory": f"/Users/runner/work/repo/{validate.EVIDENCE_NAME}/cases/{name}"})
    save(root / "case-runs.json", runs)
    save(root / "shared-cleanup.json", {"owner_identity_verified": True, "remaining_owned_processes": [], "runtime_removed": True, "candidate_removed": True})


class ValidatorTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        fixture(self.root)

    def tearDown(self):
        self.temp.cleanup()

    def assess(self):
        return validate.assess(self.root)

    def test_affirmative_six_synthetic_proofs_keep_native_and_shared_results_separate(self):
        result = self.assess()
        self.assertTrue(result["complete"], result["errors"])
        self.assertEqual(result["status"], "PASS_SIX_NATIVE_MACOS_HARD_LIMIT_OBSERVATIONS")
        self.assertEqual(len(result["cases"]), 6)
        self.assertEqual(result["case_statuses"]["decision-browser-attempts"], "PASS_NATIVE_CAP_OBSERVED_SHARED_DENIAL_UNEXERCISED")
        self.assertEqual(result["case_statuses"]["jev-ra-attempts"], "PASS_SHARED_GATE_DENIAL_OBSERVED")
        self.assertFalse(result["physical_dispatch_or_step_equivalence_proven"])

    def test_missing_one_arm_preserves_five_other_case_results(self):
        (self.root / "cases/jev-ra-bytes/independent-case.json").unlink()
        result = self.assess()
        self.assertFalse(result["complete"])
        self.assertEqual(sum(case["complete"] for case in result["cases"]), 5)
        self.assertEqual(result["case_statuses"]["jev-ra-bytes"], "INCOMPLETE_CASE_EVIDENCE")

    def test_changed_active_cap_cannot_pass(self):
        root = self.root / "cases/jev-ra-attempts"
        for name in ("wire-cap-case.json", "independent-case.json"):
            change(root / name, lambda value: value["limits"].update(attempts=13))
        self.assertFalse(self.assess()["complete"])

    def test_exact_auto_receipt_bytes_required(self):
        path = self.root / "cases/decision-browser-attempts/independent-case.json"
        path.write_text(json.dumps(json.loads(path.read_bytes())))
        self.assertFalse(self.assess()["complete"])

    def test_corrupted_raw_request_or_response_is_not_replayable(self):
        for file in ("provider-request-1.json", "provider-response-1.json"):
            root = self.root / "cases/jev-ra-attempts"
            path = root / file
            original = path.read_bytes()
            path.write_bytes(original + b" ")
            self.assertFalse(self.assess()["complete"])
            path.write_bytes(original)

    def test_native_counter_value_alone_cannot_prove_db_cap(self):
        root = self.root / "cases/decision-browser-attempts"
        change(root / "native-case.json", lambda value: value["observed"]["native_result"]["result"]["evidence"].clear())
        result = self.assess()
        self.assertFalse(result["complete"])
        self.assertEqual(result["case_statuses"]["decision-browser-attempts"], "INCOMPLETE_EXPECTED_SHARED_DENIAL_NOT_OBSERVED")

    def test_wall_original_observation_must_survive_to_cutoff(self):
        root = self.root / "cases/decision-browser-wall75"
        def earlier(value):
            value["observed"]["original_error"]["monotonic_ns"] = int((ORIGINAL_START + 74) * 1e9)
            value["native_observation"] = verify_wall.classify_observation(value, json.loads((root / "independent-case.json").read_bytes()))
        change(root / "native-case.json", earlier)
        self.assertFalse(self.assess()["complete"])

    def test_wall_late_release_is_rejected(self):
        root = self.root / "cases/decision-browser-wall75"
        for name in ("deadline-case.json", "independent-case.json"):
            change(root / name, lambda value: value["gate"]["responses"][-1].update(released_to_caller=True))
        self.assertFalse(self.assess()["complete"])

    def test_wall_injected_clock_is_rejected(self):
        root = self.root / "cases/decision-browser-wall75"
        for name in ("deadline-case.json", "independent-case.json"):
            change(root / name, lambda value: value.update(injected_test_clock=True))
        self.assertFalse(self.assess()["complete"])

    def test_wall_wait_history_must_match_actual_raw_request(self):
        root = self.root / "cases/decision-browser-wall75"
        for name in ("deadline-case.json", "independent-case.json"):
            change(root / name, lambda value: value["provider_http"][1].update(completed_wait_actions=0))
        self.assertFalse(self.assess()["complete"])

    def test_missing_measured_renderer_or_wrong_installed_build_fails(self):
        root = self.root / "cases/decision-browser-bytes"
        original = (root / "browser-observation.json").read_bytes()
        change(root / "browser-observation.json", lambda value: value.update(renderer_limit="No renderer"))
        self.assertFalse(self.assess()["complete"])
        (root / "browser-observation.json").write_bytes(original)
        change(root / "installed.json", lambda value: value.update(installed_sha256="f" * 64))
        self.assertFalse(self.assess()["complete"])

    def test_private_profile_scope_and_current_run_are_required(self):
        root = self.root / "cases/decision-browser-bytes"
        original = (root / "browser-observation.json").read_bytes()
        change(root / "browser-observation.json", lambda value: value.update(profile="/Users/someone/Chrome"))
        self.assertFalse(self.assess()["complete"])
        (root / "browser-observation.json").write_bytes(original)
        change(root / "host.json", lambda value: value.update(github_run_id=999))
        self.assertFalse(self.assess()["complete"])

    def test_owner_identity_and_actual_process_ancestry_are_required(self):
        root = self.root / "cases/decision-browser-bytes"
        original = (root / "ownership.json").read_bytes()
        change(root / "ownership.json", lambda value: value.update(device=2))
        self.assertFalse(self.assess()["complete"])
        (root / "ownership.json").write_bytes(original)
        change(root / "browser-observation.json", lambda value: value["processes"][0].update(ancestor_mcp_pid=9999))
        self.assertFalse(self.assess()["complete"])

    def test_actual_viewport_cannot_be_replaced_by_requested_configuration(self):
        root = self.root / "cases/jev-ra-attempts"
        change(root / "browser-observation.json", lambda value: value["viewport"].update(inner_height=700))
        self.assertFalse(self.assess()["complete"])

    def test_missing_cleanup_and_failure_in_single_command_do_not_erase_cases(self):
        change(self.root / "shared-cleanup.json", lambda value: value.update(runtime_removed=False))
        change(self.root / "commands.json", lambda value: value[-1].update(exit_code=1))
        result = self.assess()
        self.assertFalse(result["complete"])
        self.assertEqual(len(result["cases"]), 6)

    def test_payload_exact_inventory_and_primitive_hashes(self):
        payload_root = self.root / "payload"
        payload_root.mkdir()
        for name in validate.REQUIRED_FILES:
            shutil.copyfile(HERE / name, payload_root / name)
        pins = {"source_commit": validate.SOURCE, "source_tree": validate.TREE,
                "files": {path.name: validate.sha(path) for path in payload_root.iterdir()}}
        save(payload_root / "payload-pins.json", pins)
        validate.handoff(payload_root)
        (payload_root / "extra.txt").write_text("unlisted")
        with self.assertRaisesRegex(AssertionError, "payload_inventory"):
            validate.handoff(payload_root)

    def test_cli_prints_deterministic_json_and_nonzero_on_missing_proof(self):
        outputs = []
        for _ in range(2):
            stream = io.StringIO()
            with patch("sys.argv", ["validate_limits.py", "--payload", str(self.root / "missing")]), redirect_stdout(stream):
                self.assertEqual(validate.main(), 1)
            outputs.append(stream.getvalue())
        self.assertEqual(outputs[0], outputs[1])
        self.assertFalse(json.loads(outputs[0])["complete"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
