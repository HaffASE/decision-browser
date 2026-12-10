"""Single original public Products keyless trial; adapter/run_trial reused from reviewed diagnostic driver."""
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


PRODUCT_SHA = "abb135370b570f7872e189b269a4192015f57e66aa7fa52837c12d8b7b1f193f"
HARNESS_SHA = "0308d53b63a571a43a7b4c0ee11eb251032a882d23fb89087a178d33b7264e48"
PRODUCTS = 'Click "Products"; path "/products/"'
DESTINATION = "https://about.google/products/"

def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path, value):
    with path.open("x", encoding="utf-8") as handle:
        json.dump(value, handle, indent=2)
        handle.write("\n")
    path.chmod(0o600)


def command(args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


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
            assert not self.headers.get("Authorization")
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


def validate_trial(rows, product, case_spec, state, returncode, directory):
    assert len(rows) == 3 and [row["type"] for row in rows] == ["manifest", "case", "summary"]
    header, case, summary = rows
    assert header["provider"] == "local" and header["attempts_per_case"] == 1
    assert header["platform"] == "linux" and header["architecture"] == "x86_64"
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
