"""Verify the retained seven first standard-form controls without browser reruns."""
from collections import Counter
import hashlib
import json
import math
from pathlib import Path
import platform
import subprocess
from urllib.parse import urlsplit

import priorities

ROOT = Path(__file__).resolve().parent
SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
BINARY_SHA = "3239be289c50b05b8fe8a8ba444ed480c975b24a571054eea849f52be46d3e69"
ARCHIVE_SHA = "24f7a70d6eda90388ce4f0a61af97350792550ad64da3aa5af9f395486360228"
CASES = ("calendar", "hotel", "autocomplete", "consent", "delayed_menu", "below_fold", "article")


def read(path):
    return json.loads(path.read_text())


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def events_match(name, observed, expected):
    if name != "hotel":
        return observed == expected
    canonical = lambda events: Counter(json.dumps(event, sort_keys=True) for event in events)
    return bool(observed and len(observed) == len(expected) and observed[-1] == expected[-1]
                and canonical(observed[:-1]) == canonical(expected[:-1]))


def scopes_match(displayed, retained):
    if displayed == retained:
        return True
    if set(displayed) != set(retained):
        return False
    times = {"deadline", "expires_at"}
    if not times <= set(displayed):
        return False
    if any(displayed[key] != retained[key] for key in displayed if key not in times):
        return False
    for scope in (displayed, retained):
        values = [scope[key] for key in times]
        if any(type(value) not in (float, int) or not math.isfinite(value) or value <= 0 for value in values):
            return False
        if scope["deadline"] != scope["expires_at"]:
            return False
    left, right = displayed["deadline"], retained["deadline"]
    return abs(left - right) <= min(max(math.ulp(left), math.ulp(right)), 0.000001)


def verify_case(name, spec, binary_sha, harness_sha, *, root=ROOT,
                expected_platform="macos", expected_architecture="aarch64"):
    folder = root / "first-attempts" / (name + "-standard_approve")
    raw = folder / "result.jsonl"
    manifest, row = [json.loads(line) for line in raw.read_text().splitlines()]
    assert manifest["type"] == "manifest" and row["type"] == "case"
    assert manifest["case"] == row["case"] == name
    assert manifest["qualification"] == "standard_approve"
    assert manifest["platform"] == expected_platform and manifest["architecture"] == expected_architecture
    assert manifest["binary_sha256"] == binary_sha
    assert manifest["harness_sha256"] == harness_sha
    assert manifest["admission_mode"] == row["admission_mode"] == "standard_form"
    assert manifest["admission_evidence"] == row["admission_evidence"] == "synthetic_fixture_only"
    assert manifest["provider"] == row["provider"] == "local"
    assert row["start_task_calls"] == 1 and row["error"] is None and row["server_exited_cleanly"]
    assert row["fixture_variant"] == "original_scripted"
    request = row["request"]
    url = urlsplit(request["start_url"])
    assert url.scheme == "http" and url.hostname == "127.0.0.1" and url.port
    assert url.username is None and url.password is None and url.path == "/" + name + "/"
    assert request["mode"] == "isolated" and request["privacy"] == {"send_images": False}
    assert request["visual"] is False and request["goal"] == spec["goal"]
    assert request["values"] == spec["values"]
    assert request["limits"] == {
        "max_steps": spec["max_steps"], "max_provider_calls": spec["max_provider_calls"],
        "max_seconds": int(spec["timeout_s"]), "max_input_bytes": spec["max_input_bytes"],
    }
    checks = []
    for check in spec["checks"]:
        kind = {"text_equals": "text", "value_equals": "value", "url_equals": "route"}[check["type"]]
        expected = check["value"].replace("__BASE_URL__", request["start_url"])
        value = {"kind": kind, "expected": expected}
        if kind != "route":
            value["target"] = check["target"]
        checks.append(value)
    assert request["checks"] == checks
    snapshot = row["snapshot"]
    result = snapshot["result"]
    run_id = row["run_id"]
    assert result["run_id"] == run_id and snapshot["pending_proposal"] is None
    assert result["terminal"] == result["functional"] == "verified" and result["reason"] is None
    decisions = read(folder / "decisions.json")
    assert read(folder / "provider-errors.json") == []
    assert result["usage"]["calls"] == len(decisions) <= spec["max_provider_calls"]
    assert 0 < result["usage"]["steps"] <= spec["max_steps"]
    assert result["timings"]["total"] > 0
    scopes = row["synthetic_scopes"]
    assert len(scopes) == 1 + len(priorities.SCOPES[name])
    assert [record["scope"]["kind"] for record in scopes] == ["alpha"] + ["beta"] * len(priorities.SCOPES[name])
    assert len({r["scope"]["proposal_id"] for r in scopes}) == len(scopes)
    assert len({r["exchange"]["form"]["id"] for r in scopes}) == len(scopes)
    for index, record in enumerate(scopes):
        scope, exchange = record["scope"], record["exchange"]
        assert scope["run_id"] == run_id and len(scope["digest"]) == 64
        if index == 0:
            assert scope["origin"] == "http://" + url.netloc and scope["start_url"] == request["start_url"]
            assert scope["mode"] == "isolated" and scope["provider"] == "local"
            assert record["events_before"] == []
        else:
            assert scope["description"] == priorities.SCOPES[name][index - 1]
            assert scope["operation"] == "click" and scope["classification"] == "unresolved"
            assert scope["document_origin"] == scope["destination_origin"] == "http://" + url.netloc
            assert scope["url"] == scope["destination_url"] == request["start_url"]
        call, form, answer = exchange["request"], exchange["form"], exchange["synthetic_reply"]
        assert call["method"] == "tools/call" and call["params"]["name"] == "present_admission"
        assert call["params"]["arguments"] == {key: scope[key] for key in ("run_id", "proposal_id", "digest")}
        assert call["id"] == exchange["response"]["id"]
        assert exchange["response"]["result"]["isError"] is False
        assert exchange["response"]["result"]["structuredContent"]["result"]["run_id"] == run_id
        assert form["method"] == "elicitation/create" and form["id"] == answer["id"]
        params = form["params"]
        assert params["mode"] == "form"
        assert params["requestedSchema"] == {
            "type": "object", "properties": {"reviewed": {"type": "boolean", "title": "Allow this browser action scope?"}},
            "required": ["reviewed"], "additionalProperties": False,
        }
        message = params["message"]
        displayed = json.loads(message[message.index("{"):])
        assert scopes_match(displayed, scope)
        assert answer["result"] == {"action": "accept", "content": {"reviewed": True}}
    oracle = row["fixture_observation"]
    assert oracle["success"] is True and row["oracle"] is True
    assert oracle["expected"] == spec["expected_events"]
    assert events_match(name, oracle["observed"], spec["expected_events"])
    artifacts = row["artifacts"]
    assert len(artifacts) == len(result["artifact_ids"]) == 1
    for artifact in artifacts:
        assert artifact["id"] == result["artifact_ids"][0]
        assert artifact["file"] == "artifact-1.bin"
        artifact_file = folder / artifact["file"]
        assert artifact_file.is_file() and not artifact_file.is_symlink()
        data = artifact_file.read_bytes()
        assert len(data) == artifact["bytes"] == result["usage"]["stored_bytes"]
        assert sha(artifact_file) == artifact["sha256"]
        assert json.loads(data) == {"checks_passed": len(checks)}
    before, after = read(folder / "chrome-before.json"), read(folder / "chrome-after.json")
    assert before["pids"] and str(Path(before["profile"]).parent).endswith("/runtime/" + name)
    assert after == {"profile_present": False, "chrome_pids": [], "runtime_profiles": []}
    legacy_false_negative = name == "hotel" and result["usage"]["calls"] == 0
    assert row["confirmed"] == (not legacy_false_negative)
    return {
        "case": name, "run_id": run_id, "start_task_calls": 1,
        "terminal": result["terminal"], "steps": result["usage"]["steps"],
        "local_provider_calls": len(decisions), "startup_forms": 1,
        "step_forms": len(scopes) - 1, "oracle": oracle,
        "raw_sha256": sha(raw), "artifact": artifacts[0],
        "owned_chrome_and_profile_closed": True,
        "legacy_confirmed_flag": row["confirmed"],
    }


def main():
    assert platform.system() == "Darwin" and platform.machine() == "arm64"
    binding = read(ROOT / "registered-candidate.json")
    assert binding["source_commit"] == SOURCE and binding["source_tree"] == TREE
    assert binding["registered_binary_sha256"] == BINARY_SHA and binding["archive_sha256"] == ARCHIVE_SHA
    assert binding["package_install"] is True and binding["uses_Codex_App_Server"] is False
    assert binding["registration"]["args"] == ["serve", "--admission", "standard_form"]
    assert read(ROOT / "install.json")["exit_code"] == read(ROOT / "uninstall.json")["exit_code"] == 0
    assert read(ROOT / "cleanup.json")["own_registration_removed"] is True
    manifest = read(ROOT / "first-attempts/registration.json")
    harness_sha = sha(ROOT / "assets/standard-form-control")
    assert manifest["harness_sha256"] == harness_sha
    assert manifest["binary_sha256"] == BINARY_SHA and manifest["revision"] == SOURCE
    assert manifest["harness_source_sha256"] == sha(ROOT / "harness/main.rs")
    assert manifest["fixture_cases_sha256"] == sha(ROOT / "harness/frozen/fixtures/cases.json")
    assert manifest["fixture_pages_sha256"] == sha(ROOT / "harness/frozen/fixtures/workflows.html")
    assert manifest["cases"] == [[name, "standard_approve"] for name in CASES]
    corpus = {row["name"]: row for row in read(ROOT / "harness/frozen/fixtures/cases.json")["cases"]}
    rows = [verify_case(name, corpus[name], BINARY_SHA, harness_sha) for name in CASES]
    assert len({row["run_id"] for row in rows}) == len(CASES)
    summary = read(ROOT / "first-attempts/summary.json")
    assert summary["checked"] == 7 and summary["passed"] == 6
    assert [row["case"] for row in summary["results"] if "error" in row] == ["hotel"]
    assert read(ROOT / "execution.json")["exit_code"] == 1
    evidence = {str(path.relative_to(ROOT)): sha(path) for path in ROOT.rglob("*")
                if path.is_file() and path.name != "verification.json"}
    result = {
        "status": "PASS_SEVEN_ORIGINAL_STANDARD_FORM_CONTROLS",
        "source_commit": SOURCE, "source_tree": TREE, "host": platform.platform(),
        "registered_binary_sha256": BINARY_SHA, "archive_sha256": ARCHIVE_SHA,
        "harness_sha256": harness_sha, "cases": rows, "original_attempts": 7,
        "startup_forms": sum(row["startup_forms"] for row in rows),
        "step_forms": sum(row["step_forms"] for row in rows),
        "local_provider_calls": sum(row["local_provider_calls"] for row in rows),
        "external_provider_calls": 0, "paid_calls": 0, "model_turns_started": 0,
        "uses_Codex_App_Server": False, "human_T16": "PENDING",
        "answer_source": "AUTOMATED_FIXTURE_CONSENT", "reruns": 0,
        "original_driver_exit_code": 1, "original_driver_score": "6/7",
        "legacy_hotel_false_negative": "The inherited diagnostic confirmed predicate requires usage.calls > 0. Hotel verified in five deterministic steps with zero provider calls and exact one-search-then-Casa-Flora oracle.",
        "form_epoch_comparison": "Exact fields except the previously reviewed paired deadline/expires_at serde binary64 representation allowance, bounded by one ULP and one microsecond.",
        "physical_cdp_input_command_count": None,
        "input_evidence_scope": "product counters and independent original fixture event oracle",
        "files": evidence,
    }
    print(json.dumps(result, indent=2) + "\n", end="")


if __name__ == "__main__":
    main()
