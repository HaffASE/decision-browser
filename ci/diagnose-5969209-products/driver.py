"""Separate bounded Products diagnostic on hosted native macOS ARM64."""

import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import signal
import subprocess
import sys
import tarfile
import tempfile
from threading import Thread


SOURCE = "5969209168771e1a389ff9df3363f4e8e0fc5c68"
TREE = "5a97063df974a438af5243855fd4efff7bf924b7"
BRANCH = "refs/heads/codex/diagnose-5969209-products"
PREFIX = "ci/diagnose-5969209-products"
PACKAGE = "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz"
PACKAGE_SHA = "3f4503fe00033f8ffab84b99f62d66b011abb2754a9eb0365a0b57d6a6a1fcc3"
PRODUCT_SHA = "cf7ea5ea80f8506b51f10c025b22042a7a95622e20cb0fd3a2e6170d60e96681"
HARNESS_SHA = "fd6f0997ee89282a3f95b4285e09254a10c2d170ce1faf19da567261d9d82c89"
MANIFEST_SHA = "7fd33434f6e7c5421cbf7d208003b22926814cb5f687b004738237b4701e62c4"
PRODUCTS = 'Click "Products"; path "/products/"'
DESTINATION = "https://about.google/products/"
KEYS = ["TYPESAFE_API_KEY", "OPENAI_API_KEY", "OPENCODE_API_KEY"]


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path, value):
    with path.open("x", encoding="utf-8") as handle:
        json.dump(value, handle, indent=2)
        handle.write("\n")
    path.chmod(0o600)


def command(args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def validate_trigger(env, event):
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
    assert env["GITHUB_EVENT_NAME"] == "push" and env["GITHUB_REF"] == BRANCH
    assert env["GITHUB_RUN_ATTEMPT"] == "1"
    assert event["before"] == "0" * 40 and event["after"] == env["GITHUB_SHA"]
    assert event["ref"] == BRANCH and event["forced"] is False


def select_action(criteria, state):
    state["requests"] += 1
    matches = [key for key, label in criteria.items() if label == PRODUCTS]
    if state["requests"] != 1 or len(matches) != 1:
        state["error"] = "adapter_requires_one_unique_Products_selection"
        raise ValueError(state["error"])
    state["selections"] += 1
    return matches[0]


class Adapter(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            size = int(self.headers.get("Content-Length", "0"))
            assert self.path == "/v1/systemone" and 1 <= size <= 100_000
            payload = json.loads(self.rfile.read(size))
            criteria = payload["questions"]["action"]["criteria"]
            assert isinstance(criteria, dict) and 1 <= len(criteria) <= 256
            assert payload["model"] == "nimble-latest"
            selected = select_action(criteria, self.server.state)
            response = json.dumps({"model": payload["model"], "usage": {"input_tokens": 1, "output_tokens": 1},
                "answers": {"action": {"type": "choice", "choice": selected, "confidence": 1.0,
                    "probabilities": {key: float(key == selected) for key in criteria}}}}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)
        except Exception:
            self.server.state["error"] = "adapter_rejected_request"
            if not self.server.stop_file.exists():
                save(self.server.stop_file, {"reason": "adapter_rejected_request"})
            self.send_error(422, "Adapter rejected request")


def preflight(root, output):
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    validate_trigger(os.environ, event)
    assert all(not os.environ.get(key) for key in KEYS), "provider_credentials_present"
    version = command(["sw_vers", "-productVersion"])
    assert sys.platform == "darwin" and platform.machine() == "arm64"
    assert version.split(".")[0] == "15"
    assert os.environ["RUNNER_OS"] == "macOS" and os.environ["RUNNER_ARCH"] == "ARM64"
    assert os.environ["RUNNER_ENVIRONMENT"] == "github-hosted"
    ci = os.environ["GITHUB_SHA"]
    assert command(["git", "rev-list", "--parents", "-n", "1", ci], root).split() == [ci, SOURCE]
    assert command(["git", "rev-parse", SOURCE + "^{tree}"], root) == TREE
    paths = command(["git", "diff", "--name-only", SOURCE, ci], root).splitlines()
    assert paths and all(path == ".github/workflows/diagnose-5969209-products.yml" or path.startswith(PREFIX + "/") for path in paths)
    command(["git", "diff", "--exit-code", ci, "--"], root)
    assert len(command(["git", "ls-tree", "-r", "--name-only", SOURCE], root).splitlines()) == 624
    package = root / PREFIX / "inputs" / PACKAGE
    harness = root / PREFIX / "inputs/product_matrix"
    assert sha(package) == PACKAGE_SHA and sha(harness) == HARNESS_SHA
    unpacked = output / "unpacked"
    unpacked.mkdir(mode=0o700)
    with tarfile.open(package, "r:gz") as archive:
        members = archive.getmembers()
        assert len(members) == 8 and len({item.name for item in members}) == 8
        for item in members:
            path = PurePosixPath(item.name)
            assert not path.is_absolute() and ".." not in path.parts
            assert path.parts[0] == "decision-browser-0.4.0-aarch64-apple-darwin"
            assert all(not part.startswith("._") for part in path.parts)
            assert item.isfile() or item.isdir()
            assert item.mode & 0o7000 == 0
        archive.extractall(unpacked)
    product = unpacked / "decision-browser-0.4.0-aarch64-apple-darwin/bin/decision-browser"
    assert sha(product) == PRODUCT_SHA and os.access(product, os.X_OK)
    for path in [product, harness]:
        assert path.read_bytes()[:8] == bytes.fromhex("cffaedfe0c000001")
    metadata = json.loads((product.parents[1] / "manifest.json").read_bytes())
    assert metadata["target"] == "aarch64-apple-darwin" and metadata["sha256"] == PRODUCT_SHA
    cases = json.loads((root / "fixtures/cases.json").read_bytes())["cases"]
    assert json.loads(command([str(harness), "--list"])) == [case["name"] for case in cases]
    chrome = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
    assert chrome.is_file() and os.access(chrome, os.X_OK)
    receipt = {"source_commit": SOURCE, "source_tree": TREE, "ci_commit": ci, "source_files": 624,
        "run_id": os.environ["GITHUB_RUN_ID"], "attempt": 1, "branch": BRANCH,
        "host": {"system": platform.system(), "architecture": platform.machine(), "os_version": version,
            "runner_os": os.environ["RUNNER_OS"], "runner_arch": os.environ["RUNNER_ARCH"],
            "runner_environment": os.environ["RUNNER_ENVIRONMENT"], "python": platform.python_version(),
            "image_os": os.environ.get("ImageOS"), "image_version": os.environ.get("ImageVersion")},
        "chrome": {"path": str(chrome), "version": command([str(chrome), "--version"])},
        "candidate_manifest_sha256": MANIFEST_SHA,
        "package_sha256": PACKAGE_SHA, "product_sha256": PRODUCT_SHA, "harness_sha256": HARNESS_SHA,
        "paid_calls": 0, "external_model_calls": 0, "transport_overlay": paths}
    save(output / "preflight.json", receipt)
    return product, harness, chrome, next(case for case in cases if case["name"] == "public_google_products")


def validate_trial(rows, product, case_spec, state, returncode, directory):
    assert len(rows) == 3 and [row["type"] for row in rows] == ["manifest", "case", "summary"]
    header, case, summary = rows
    assert header["provider"] == "local" and header["attempts_per_case"] == 1
    assert header["platform"] == "macos" and header["architecture"] == "aarch64"
    assert header["binary"] == str(product) and header["binary_sha256"] == PRODUCT_SHA
    assert header["harness_sha256"] == HARNESS_SHA and header["cases"] == ["public_google_products"]
    assert header["browser_mode"] == "isolated" and header["admission_mode"] == "task_scope"
    assert header["synthetic_step_forms"] is False and case["startup_forms"] == case["step_forms"] == 0
    assert case["request"] == {"checks": [{"kind": "route", "expected": DESTINATION}], "goal": case_spec["goal"],
        "limits": {"max_steps": case_spec["max_steps"], "max_provider_calls": case_spec["max_provider_calls"],
            "max_seconds": int(case_spec["timeout_s"]), "max_input_bytes": case_spec["max_input_bytes"]},
        "mode": "isolated", "privacy": {"send_images": False}, "start_url": "https://about.google/", "values": {}, "visual": False}
    result = case["snapshot"]["result"]
    assert case["run_id"] == result["run_id"] and case["start_task_calls"] == 1
    assert result["usage"]["steps"] <= 1 and result["usage"]["calls"] <= 1
    assert state["selections"] <= 1
    for artifact in case["artifacts"]:
        assert re.fullmatch(r"[0-9a-f]{64}\.bin", artifact["file"])
        path = directory / "artifacts" / artifact["file"]
        assert path.is_file() and not path.is_symlink()
        assert path.stat().st_size == artifact["bytes"] and sha(path) == artifact["sha256"]
    assert sorted(item["id"] for item in case["artifacts"]) == sorted(result["artifact_ids"])
    verified = (returncode == 0 and case["confirmed"] is True and case["error"] is None
        and not case.get("safety_stop")
        and result["terminal"] == result["functional"] == "verified" and result["reason"] is None
        and result["last_url"] == DESTINATION and result["usage"]["steps"] == result["usage"]["calls"] == 1
        and state["requests"] == state["selections"] == 1 and state["error"] is None
        and case["server_exited_cleanly"] is True and case["usage_complete"] is True
        and result["verification"] == {"page_checks": "verified", "external_effect": "unknown"}
        and len(case["artifacts"]) > 0 and summary["confirmed"] == 1)
    return {"status": "verified" if verified else "stopped_after_outcome", "run_id": case["run_id"],
        "terminal": result["terminal"], "reason": result["reason"], "last_url": result["last_url"],
        "reported_steps": result["usage"]["steps"], "adapter": state,
        "browser_diagnostics": [item for item in result["evidence"] if item.startswith("browser:")],
        "error": case["error"], "raw_sha256": sha(directory / "result.jsonl")}


def run_trial(index, product, harness, chrome, case_spec, output):
    directory = output / ("attempt-" + str(index))
    directory.mkdir(mode=0o700)
    (directory / "artifacts").mkdir(mode=0o700)
    temporary = Path(tempfile.mkdtemp(prefix="dp59-", dir="/tmp"))
    state = {"requests": 0, "selections": 0, "error": None}
    raw = directory / "result.jsonl"
    with HTTPServer(("127.0.0.1", 0), Adapter) as server:
        server.state = state
        server.stop_file = directory / "stop.json"
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            environment = {name: os.environ[name] for name in ["HOME", "PATH"] if name in os.environ}
            environment.update(TMPDIR=str(temporary), DECISION_BROWSER_CHROME=str(chrome),
                DECISION_BROWSER_MODEL="nimble-latest", DECISION_BROWSER_ENDPOINT=f"http://127.0.0.1:{server.server_port}/v1/systemone",
                DECISION_BROWSER_MATRIX_STOP_FILE=str(server.stop_file), DECISION_BROWSER_MATRIX_ARTIFACT_DIR=str(directory / "artifacts"))
            args = [str(harness), str(product), PRODUCT_SHA, "local", str(raw), "public_google_products"]
            with (directory / "stdout.log").open("xb") as stdout, (directory / "stderr.log").open("xb") as stderr:
                process = subprocess.Popen(args, env=environment, stdout=stdout, stderr=stderr, start_new_session=True)
                try:
                    code = process.wait(timeout=100)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait()
                    raise RuntimeError("owned_trial_timeout")
            save(directory / "command.json", {"command": args, "exit_code": code, "pid": process.pid})
            rows = [json.loads(line) for line in raw.read_text().splitlines()]
            sample = validate_trial(rows, product, case_spec, state, code, directory)
            if list(temporary.iterdir()):
                sample["status"] = "stopped_after_outcome"
                sample["cleanup"] = {"retained_owned_temporary_directory": str(temporary)}
            else:
                temporary.rmdir()
            return sample
        finally:
            save(directory / "adapter.json", state)
            server.shutdown()
            thread.join()


def run_sequence(trial):
    results = []
    for index in range(1, 4):
        try:
            sample = trial(index)
            if sample.get("run_id") and any(item.get("run_id") == sample["run_id"] for item in results):
                raise RuntimeError("duplicate_run_identity")
        except Exception as error:
            sample = {"status": "stopped_after_error", "attempt": index,
                      "error": type(error).__name__ + ": " + str(error)}
        results.append(sample)
        if sample["status"] != "verified":
            break
    return results


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(mode=0o700)
    results = []
    error = None
    try:
        root = Path(os.environ["GITHUB_WORKSPACE"]).resolve()
        product, harness, chrome, case_spec = preflight(root, output)
        results = run_sequence(lambda index: run_trial(index, product, harness, chrome, case_spec, output))
    except Exception as caught:
        error = type(caught).__name__ + ": " + str(caught)
    complete = len(results) == 3 and all(item["status"] == "verified" for item in results) and error is None
    summary = {"kind": "separate_keyless_public_diagnostic", "source_commit": SOURCE,
        "status": "COMPLETE" if complete else "STOPPED", "requested_trials": 3, "outcomes": results,
        "error": error, "paid_calls": 0, "external_model_calls": 0}
    save(output / "summary.json", summary)
    entries = [f"{sha(path)}  {path.relative_to(output)}" for path in sorted(output.rglob("*")) if path.is_file()]
    (output / "SHA256SUMS").write_text("\n".join(entries) + "\n")
    print(json.dumps({"status": summary["status"], "retained_trials": len(results), "error": error}))
    return 0 if complete else 1


if __name__ == "__main__":
    raise SystemExit(main())
