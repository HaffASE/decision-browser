#!/usr/bin/env python3
"""Qualify step admission on owned original fixtures using synthetic MCP replies."""

import argparse
from collections import Counter
import base64
import time
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import subprocess
import threading
import traceback
from urllib.parse import urlsplit


SCOPES = {
    "hotel": ['Click "Find stays"'],
    "calendar": ['Click "Departure"', 'Click "September 20, 2026"', 'Click "Done"'],
    "consent": ['Click "Reject all"', 'Click "Find routes"'],
    "below_fold": ['Click "Mark evidence as read"'],
    "article": ['Click "Search articles"'],
    "autocomplete": ['Click "Zurich Airport (ZRH)"'],
    "delayed_menu": ['Click "Sections"'],
}

PRIORITIES = {
    "hotel": ['Fill "Destination"', 'Click "Find stays"', 'Select "Design" for "Stay category"',
              'Check "Free cancellation"', 'Click "Casa Flora"'],
    "calendar": SCOPES["calendar"],
    "consent": ['Click "Reject all"', 'Fill "From"', 'Click "Find routes"'],
    "below_fold": ['Click "Mark evidence as read"', "Scroll down"],
    "article": ['Fill "Search query"', 'Click "Search articles"', "Click \"Gödel's incompleteness theorems\""],
    "autocomplete": ['Fill "Origin"', 'Click "Zurich Airport (ZRH)"', "Wait"],
    "delayed_menu": ['Click "Sections"', 'Click "Society"', "Wait"],
}

REFUSE_HOTEL_PRIORITIES = [
    'Fill "Destination"', 'Select "Design" for "Stay category"', 'Check "Free cancellation"',
    'Click "Find stays"',
]

AFTER_HOTEL_FILTERS = [
    {"name": "category", "data": {"category": "design"}},
    {"name": "cancellation", "data": {"enabled": True}},
]
AFTER_CONSENT_REJECT = [{"name": "consent", "data": {"choice": "reject"}}]
ALLOWED_REPETITIONS = ("Wait", "Scroll down")


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def new_record(path, value):
    with path.open("x") as stream:
        json.dump(value, stream, indent=2)
        stream.write("\n")


def match_choice(choices, priorities, chosen):
    for priority in priorities:
        if priority in chosen and priority not in ALLOWED_REPETITIONS:
            continue
        matching = [(key, text) for key, text in choices.items()
                    if text == priority or text.startswith(priority + " ")
                    or text.startswith(priority + ";") or text.startswith(priority + " —")]
        if len(matching) > 1:
            raise ValueError(f"ambiguous fixture choice for {priority}")
        if matching:
            chosen.add(priority)
            return matching[0]
    raise ValueError("no expected next fixture action")


def events_match(name, observed, expected):
    if name != "hotel":
        return observed == expected
    canonical = lambda events: Counter(json.dumps(event, sort_keys=True) for event in events)
    return bool(observed and len(observed) == len(expected) and observed[-1] == expected[-1]
                and canonical(observed[:-1]) == canonical(expected[:-1]))


def chrome_pids(profile):
    process_table = subprocess.check_output(["/bin/ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
    marker = "--user-data-dir=" + str(profile)
    return [int(line.split(None, 1)[0]) for line in process_table.splitlines()
            if marker in line and " --type=" not in line
            and Path(line.split(None, 2)[1]).name in {"chrome", "chromium", "google-chrome", "google-chrome-stable"}]


def run_one(job, args, corpus, product_hash):
    name, mode = job
    folder = args.output / f"{name}-{mode}"
    folder.mkdir()
    raw = folder / "result.jsonl"
    log = folder / "client.log"
    case = corpus[name]
    priorities = REFUSE_HOTEL_PRIORITIES if name == "hotel" and mode in ("step_refuse_1", "standard_refuse_1") else PRIORITIES[name]
    chosen = set()
    decisions = []
    provider_errors = []
    browser_tmp = args.runtime_root / name
    browser_tmp.mkdir()
    isolated_home = browser_tmp / "isolated-home"
    isolated_home.mkdir()
    before_profile = None
    before_pids = []

    class DecisionProvider(http.server.BaseHTTPRequestHandler):
        def log_message(self, _format, *items):
            pass

        def do_POST(self):
            try:
                assert self.path == "/v1/systemone" and not self.headers.get("Authorization")
                size = int(self.headers["Content-Length"])
                assert 0 < size < 1048576
                request = json.loads(self.rfile.read(size))
                assert request["model"] == "nimble-latest"
                assert request["state"]["goal"] == case["goal"]
                choices = request["questions"]["action"]["criteria"]
                key, label = match_choice(choices, priorities, chosen)
                decisions.append({"index": len(decisions) + 1, "selected": label, "offered": choices})
                data = json.dumps({
                    "model": "nimble-latest",
                    "usage": {"input_tokens": 1, "output_tokens": 1},
                    "answers": {"action": {
                        "type": "choice", "choice": key, "confidence": 1,
                        "probabilities": {choice: float(choice == key) for choice in choices},
                    }},
                }).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
            except Exception as error:
                provider_errors.append(str(error))
                self.send_error(422, "Unexpected fixture decision request")

    with http.server.HTTPServer(("127.0.0.1", 0), DecisionProvider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            env = {key: os.environ[key] for key in ("HOME", "PATH", "TMPDIR") if key in os.environ}
            env.update(
                DECISION_BROWSER_ENDPOINT=f"http://127.0.0.1:{server.server_port}/v1/systemone",
                DECISION_BROWSER_CHROME=str(args.chrome),
                HOME=str(isolated_home),
                TMPDIR=str(browser_tmp),
            )
            with log.open("x") as stream:
                child = subprocess.Popen(
                    [str(args.harness), str(args.binary), product_hash, str(raw), name, mode],
                    cwd=folder, env=env, stdout=stream, stderr=subprocess.STDOUT,
                )
                deadline = time.monotonic() + 105
                while child.poll() is None and time.monotonic() < deadline:
                    profiles = list(browser_tmp.glob("decision-browser-rust-cdp-*"))
                    if before_profile is None and profiles:
                        assert len(profiles) == 1 and not profiles[0].is_symlink()
                        pids = chrome_pids(profiles[0])
                        if pids:
                            before_profile, before_pids = profiles[0], pids
                            new_record(folder / "chrome-before.json", {"profile": str(before_profile), "pids": before_pids,
                                       "source": "dedicated initially empty case TMPDIR and exact --user-data-dir process match"})
                    time.sleep(0.03)
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=10)
                    raise TimeoutError("Original fixture client deadline exceeded")
                child.wait(timeout=5)
                assert before_profile is not None and before_pids
                cleanup = {"profile_present": before_profile.exists(), "chrome_pids": chrome_pids(before_profile),
                           "runtime_profiles": [str(p) for p in browser_tmp.glob("decision-browser-rust-cdp-*")]}
                new_record(folder / "chrome-after.json", cleanup)
                assert cleanup == {"profile_present": False, "chrome_pids": [], "runtime_profiles": []}
        finally:
            server.shutdown()
            worker.join()
            new_record(folder / "decisions.json", decisions)
            new_record(folder / "provider-errors.json", provider_errors)
    if child.returncode != 0:
        raise ValueError(f"MCP fixture client exited {child.returncode}; see {log}")
    assert not provider_errors, provider_errors
    manifest, row = [json.loads(line) for line in raw.read_text().splitlines()]
    result = row["snapshot"]["result"]
    standard = mode.startswith("standard_")
    no_channel = mode == "no_channel"
    approved = mode in ("step_approve", "standard_approve")
    refused = "refuse_" in mode
    assert row["error"] is None and row["server_exited_cleanly"]
    assert row["case"] == manifest["case"] == name and manifest["qualification"] == mode
    assert row["fixture_variant"] == "original_scripted" and row["provider"] == manifest["provider"] == "local"
    assert row["admission_evidence"] == manifest["admission_evidence"] == "synthetic_fixture_only"
    assert row["admission_mode"] == manifest["admission_mode"] == ("standard_form" if standard else "task_scope")
    assert row["start_task_calls"] == 1
    request = row["request"]
    base_url = request["start_url"]
    url = urlsplit(base_url)
    assert url.scheme == "http" and url.hostname == "127.0.0.1" and url.path == f"/{name}/"
    assert request["goal"] == case["goal"] and request["values"] == case["values"]
    assert request["mode"] == "isolated"
    expected_checks = []
    for check in case["checks"]:
        kind = {"text_equals": "text", "value_equals": "value", "url_equals": "route"}[check["type"]]
        expected = {"kind": kind, "expected": check["value"].replace("__BASE_URL__", base_url)}
        if kind != "route":
            expected["target"] = check["target"]
        expected_checks.append(expected)
    assert request["checks"] == expected_checks
    assert request["limits"] == {
        "max_steps": case["max_steps"], "max_provider_calls": case["max_provider_calls"],
        "max_seconds": int(case["timeout_s"]), "max_input_bytes": case["max_input_bytes"],
    }
    assert row["fixture_observation"]["expected"] == case["expected_events"]
    assert result["run_id"] == row["run_id"]
    assert result["usage"]["calls"] == len(decisions)
    assert row["snapshot"]["pending_proposal"] is None
    scopes = row["synthetic_scopes"]
    click_count = len(SCOPES[name]) if approved else int(mode.rsplit("_", 1)[-1]) if refused else 0
    assert len(scopes) == click_count + int(standard)
    observed = row["fixture_observation"]["observed"]
    if approved:
        assert row["confirmed"] and row["oracle"] and row["artifacts"]
        assert result["terminal"] == result["functional"] == "verified"
        assert events_match(name, observed, case["expected_events"])
        assert set(result["artifact_ids"]) == {a["id"] for a in row["artifacts"]}
        assert all(a["bytes"] > 0 and len(a["sha256"]) == 64 for a in row["artifacts"])
        for artifact in row["artifacts"]:
            artifact_path = folder / artifact["file"]
            data = artifact_path.read_bytes()
            assert artifact_path.parent == folder and artifact_path.is_file() and not artifact_path.is_symlink()
            assert len(data) == artifact["bytes"] and sha256(artifact_path) == artifact["sha256"]
            assert json.loads(data) == {"checks_passed": len(request["checks"])}
    elif no_channel:
        assert result["terminal"] == "blocked" and result["reason"] == "no_supported_human_grant_channel"
        assert decisions[-1]["selected"] == SCOPES[name][0]
        assert not row["confirmed"] and not row["oracle"] and not row["artifacts"] and not observed
        assert row["unsupported_present_attempts"] in (0, 1)
    else:
        expected = AFTER_HOTEL_FILTERS if name == "hotel" else AFTER_CONSENT_REJECT if name == "consent" and click_count == 2 else []
        assert result["terminal"] == "blocked" and result["reason"] == "admission_declined"
        assert decisions[-1]["selected"] == SCOPES[name][click_count - 1]
        assert not row["confirmed"] and not row["oracle"] and not row["artifacts"]
        assert observed == scopes[-1]["events_before"] == expected
        reply = scopes[-1]["exchange"]["response"]["result"]["structuredContent"]["result"]
        assert reply["terminal"] == "blocked" and reply["reason"] == "admission_declined"
    assert click_count <= result["usage"]["steps"] <= case["max_steps"]

    origin = f"http://{url.netloc}"
    for i, record in enumerate(scopes):
        scope = record["scope"]
        exchange = record["exchange"]
        alpha = standard and i == 0
        beta_index = i + 1 - int(standard)
        assert scope["run_id"] == result["run_id"] == row["run_id"]
        assert scope["kind"] == ("alpha" if alpha else "beta")
        if alpha:
            assert scope["origin"] == origin and scope["start_url"] == base_url
        else:
            assert scope["document_origin"] == scope["destination_origin"] == origin
            assert scope["description"] == SCOPES[name][beta_index - 1]
            assert scope["classification"] == "unresolved" and scope["operation"] == "click"
        assert exchange["request"]["method"] == "tools/call" and exchange["request"]["params"]["name"] == "present_admission"
        assert exchange["request"]["params"]["arguments"] == {
            k: scope[k] for k in ("run_id", "proposal_id", "digest")
        }
        assert exchange["request"]["id"] == exchange["response"]["id"]
        assert exchange["form"]["id"] == exchange["synthetic_reply"]["id"]
        assert exchange["form"]["method"] == "elicitation/create"
        reviewed = approved or alpha or beta_index < click_count
        assert exchange["synthetic_reply"]["result"] == {"action": "accept", "content": {"reviewed": reviewed}}
    assert len({r["scope"]["proposal_id"] for r in scopes}) == len(scopes)
    assert len({r["exchange"]["form"]["id"] for r in scopes}) == len(scopes)
    assert manifest["binary_sha256"] == product_hash
    assert manifest["harness_sha256"] == sha256(args.harness)
    return {
        "case": name, "qualification": mode,
        "terminal": result["terminal"], "reason": result["reason"],
        "steps": result["usage"]["steps"], "calls": result["usage"]["calls"],
        "run_id": result["run_id"], "start_task_calls": row["start_task_calls"],
        "startup_forms": sum(s["scope"]["kind"] == "alpha" for s in scopes),
        "step_forms": sum(s["scope"]["kind"] == "beta" for s in scopes),
        "admission_evidence": "synthetic_fixture_only",
        "checked_controls": [s["scope"]["description"] for s in scopes if s["scope"]["kind"] == "beta"],
        "observed_events": observed, "artifacts": row["artifacts"],
        "raw": str(raw.relative_to(args.output)), "sha256": sha256(raw),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--harness", type=Path, required=True)
    parser.add_argument("--fixtures", type=Path, required=True)
    parser.add_argument("--chrome", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--runtime-root", type=Path, required=True)
    parser.add_argument("--workers", type=int, default=2, choices=(1, 2, 3))
    parser.add_argument("--cases", nargs="+", choices=tuple(SCOPES), default=list(SCOPES))
    parser.add_argument("--arms", nargs="+", choices=("step_approve", "step_refuse", "standard_approve", "standard_refuse", "no_channel"),
                        default=["step_approve", "step_refuse", "standard_approve", "standard_refuse", "no_channel"])
    args = parser.parse_args()
    args.binary = args.binary.resolve(strict=True)
    args.harness = args.harness.resolve(strict=True)
    args.fixtures = args.fixtures.resolve(strict=True)
    args.chrome = args.chrome.resolve(strict=True)
    args.output = args.output.resolve()
    args.output.mkdir()
    args.runtime_root = args.runtime_root.resolve(strict=True)
    private_root = Path(os.environ["STANDARD_FORM_PRIVATE_ROOT"]).resolve(strict=True)
    assert private_root.parent == Path("/tmp") and private_root.name.startswith("dbsf.")
    assert sha256(private_root / ".job-owner.json") == os.environ["STANDARD_FORM_OWNER_SHA256"]
    assert args.runtime_root == private_root / "runtime"
    assert not list(args.runtime_root.iterdir())
    corpus_path = args.fixtures / "cases.json"
    workflows_path = args.fixtures / "workflows.html"
    corpus = {case["name"]: case for case in json.loads(corpus_path.read_text())["cases"]}
    tests = []
    for case in args.cases:
        for arm in args.arms:
            if arm.endswith("refuse"):
                tests.extend((case, f"{arm}_{i+1}") for i in range(len(SCOPES[case])))
            else:
                tests.append((case, arm))
    product_hash = sha256(args.binary)
    registration = {
        "revision": args.revision, "binary_sha256": product_hash,
        "harness_sha256": sha256(args.harness), "fixture_cases_sha256": sha256(corpus_path),
        "fixture_pages_sha256": sha256(workflows_path),
        "platform": platform.platform(),
        "browser": subprocess.check_output([str(args.chrome), "--version"], text=True).strip(),
        "admission_evidence": "synthetic replay on owned fixtures only",
        "harness_source_sha256": sha256(Path(__file__).parent / "harness/main.rs"),
        "driver_sha256": sha256(Path(__file__)),
        "native_human_acceptance": False,
        "cases": tests,
    }
    new_record(args.output / "registration.json", registration)

    def verify(job):
        try:
            return run_one(job, args, corpus, product_hash)
        except Exception as error:
            return {"case": job[0], "qualification": job[1], "error": repr(error),
                    "diagnostic": traceback.format_exc()}

    with ThreadPoolExecutor(max_workers=args.workers) as workers:
        results = list(workers.map(verify, tests))
    report = {"registration": registration, "results": results, "checked": len(results),
              "passed": sum("error" not in row for row in results)}
    new_record(args.output / "summary.json", report)
    print(json.dumps({"checked": report["checked"], "passed": report["passed"],
                      "failures": [row for row in results if "error" in row]}))
    if report["passed"] != len(tests):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
