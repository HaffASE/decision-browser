"""Execute one hosted build and six original hard-limit cases with one pinned Chrome."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from validate_limits import CHROME_BINARY_SHA, EVIDENCE_NAME, JOB, REF, SOURCE, TREE, sha


def write(path, value):
    with path.open("x") as stream:
        json.dump(value, stream, indent=2)
        stream.write("\n")


def sanitized(text, workspace=None):
    if workspace is not None:
        text = text.replace(str(workspace), "$GITHUB_WORKSPACE")
    return re.sub(r"/(?:Users|home)/[^/\s\"']+", "/build/user", text)


def run_stage(stage, command, evidence, environment, workspace, timeout):
    record = {"stage": stage, "state": "started", "attempts": 1,
              "command": [sanitized(str(item), workspace) for item in command], "timeout_seconds": timeout}
    started = time.monotonic()
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        process = subprocess.Popen([str(item) for item in command], env=environment, cwd=workspace,
            stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, start_new_session=True)
        record["pid"] = process.pid
        try:
            record["exit_code"] = process.wait(timeout=timeout)
            record["state"] = "completed"
        except subprocess.TimeoutExpired:
            record["state"] = "timed_out"
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=8)
            record["exit_code"] = process.returncode
        record["elapsed_seconds"] = time.monotonic() - started
        for name, handle in (("stdout", stdout), ("stderr", stderr)):
            handle.seek(0)
            raw = handle.read(32 * 1024 * 1024 + 1)
            assert len(raw) <= 32 * 1024 * 1024, "stage_log_bound_exceeded"
            retained = sanitized(raw.decode("utf-8", errors="replace"), workspace).encode()
            (evidence / (stage + "." + name)).write_bytes(retained)
            record[name] = {"original_sha256": hashlib.sha256(raw).hexdigest(),
                            "retained_sha256": hashlib.sha256(retained).hexdigest(),
                            "sanitized": raw != retained}
    return record


def skipped(stage, reason):
    return {"stage": stage, "state": "skipped", "attempts": 0, "exit_code": None, "reason": reason}


def stages(payload, evidence, workspace, runtime, environment, invoke=run_stage):
    records = []
    candidate = runtime / "candidate"

    def retain(record):
        records.append(record)
        (evidence / "commands.json").write_text(json.dumps(records, indent=2) + "\n")
        return record["state"] == "completed" and record["exit_code"] == 0

    def attempt(stage, command, timeout, child_environment=environment):
        try:
            return retain(invoke(stage, command, evidence, child_environment, workspace, timeout))
        except Exception as error:
            retain({"stage": stage, "state": "failed", "attempts": 1, "exit_code": None,
                    "error_class": type(error).__name__})
            return False

    build_ok = attempt("build", [sys.executable, "-B", payload / "build_candidate.py", "--repo", workspace,
        "--candidate", candidate, "--evidence", evidence / "build"], 1200)
    chrome_evidence = evidence / "chrome"
    chrome_evidence.mkdir(mode=0o700)
    chrome_ok = attempt("chrome", [sys.executable, "-B", payload / "prepare_pinned_chrome.py",
        "--scratch", runtime, "--evidence", chrome_evidence], 300)
    chrome = None
    if chrome_ok:
        try:
            observed = json.loads((chrome_evidence / "chrome-input.json").read_bytes())
            chrome = Path(observed["extracted"]["binary"]).resolve(strict=True)
            assert chrome.is_relative_to(runtime) and sha(chrome) == CHROME_BINARY_SHA
        except Exception as error:
            chrome_ok = False
            write(evidence / "chrome-prerequisite-error.json", {"error_class": type(error).__name__})
    if build_ok and chrome_ok:
        db_python = runtime / "db-observer/bin/python"
        db_environment = {key: environment[key] for key in ("PATH", "LANG", "LC_ALL") if key in environment}
        for name in ("db-home", "db-config", "db-tmp"):
            (runtime / name).mkdir(mode=0o700)
        db_environment.update(HOME=str(runtime / "db-home"), XDG_CONFIG_HOME=str(runtime / "db-config"),
                              TMPDIR=str(runtime / "db-tmp"), PIP_NO_INPUT="1", PIP_CONFIG_FILE="/dev/null")
        db_ready = attempt("db-observer-venv", [sys.executable, "-m", "venv", runtime / "db-observer"], 120, db_environment)
        if db_ready:
            db_ready = attempt("db-observer-install", [db_python, "-m", "pip", "--isolated", "--disable-pip-version-check",
                "install", "--index-url", "https://pypi.org/simple", "--require-hashes", "--only-binary=:all:",
                "--no-deps", "--no-cache-dir", "--report", evidence / "db-observer-install.json",
                "-r", payload / "db_websockets_requirements.txt"], 180, db_environment)
        else:
            retain(skipped("db-observer-install", "observer_venv_failed"))
    else:
        db_ready = False
        retain(skipped("db-observer-venv", "build_or_shared_chrome_failed"))
        retain(skipped("db-observer-install", "build_or_shared_chrome_failed"))
    cases = evidence / "cases"
    cases.mkdir(mode=0o700)
    case_records = []
    for case in ("wall75", "attempts", "bytes"):
        for engine in ("decision-browser", "jev-ra"):
            name = engine + "-" + case
            output = cases / name
            ready = db_ready if engine == "decision-browser" else chrome_ok
            if ready:
                command = ([db_python, "-B", payload / "db_probe.py", "--candidate", candidate,
                    "--build-proof", evidence / "build/build.json"] if engine == "decision-browser"
                    else [sys.executable, "-B", payload / "jev_run.py"])
                command += ["--chrome", chrome, "--case", case, "--evidence", output]
                attempt(name, command, 180 if engine == "decision-browser" else 360)
            else:
                retain(skipped(name, "build_chrome_or_observer_setup_failed" if engine == "decision-browser"
                               else "shared_chrome_failed"))
            original = records[-1]
            case_records.append({"name": name, "engine": engine, "case": case,
                "evidence_directory": str(output), "native_attempts": original["attempts"],
                "exit_code": original["exit_code"], "state": original["state"]})
            (evidence / "case-runs.json").write_text(json.dumps(case_records, indent=2) + "\n")
    return records


def cleanup(runtime, owner):
    current = runtime.stat()
    verified = (not runtime.is_symlink() and runtime.parent == Path("/tmp").resolve()
                and runtime.name.startswith("jm.")
                and (current.st_uid, current.st_dev, current.st_ino) == (owner["uid"], owner["device"], owner["inode"])
                and sha(runtime / "owner.json") == owner["marker_sha256"])
    assert verified, "shared_runtime_owner_changed"
    process_lines = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
    remaining = [sanitized(line.strip()) for line in process_lines.splitlines() if str(runtime) in line]
    candidate = runtime / "candidate"
    if not remaining:
        shutil.rmtree(runtime)
    return {"owner_identity_verified": True, "remaining_owned_processes": remaining,
            "runtime_removed": not runtime.exists(), "candidate_removed": not candidate.exists(),
            "user_registries_read_or_written_by_shared_runner": False}


def native_host(workspace):
    env = os.environ
    host = {"system": platform.system(), "machine": platform.machine(), "python": platform.python_version(),
            "uid": os.getuid(), "runner_os": env.get("RUNNER_OS"), "runner_arch": env.get("RUNNER_ARCH"),
            "runner_environment": env.get("RUNNER_ENVIRONMENT"), "github_run_id": int(env["GITHUB_RUN_ID"]),
            "github_sha": env["GITHUB_SHA"], "github_job": env["GITHUB_JOB"],
            "run_attempt": int(env["GITHUB_RUN_ATTEMPT"]), "ref": env["GITHUB_REF"],
            "source_commit": SOURCE, "source_tree": TREE}
    assert host["system"] == "Darwin" and host["machine"] == "arm64" and host["python"] == "3.13.5" and host["uid"] != 0
    assert host["runner_os"] == "macOS" and host["runner_arch"] == "ARM64" and host["runner_environment"] == "github-hosted"
    assert host["ref"] == REF and host["github_job"] == JOB and host["run_attempt"] == 1
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_EVENT_NAME"] == "push"
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    assert event["before"] == "0" * 40 and event["after"] == host["github_sha"] and event["ref"] == REF and event["forced"] is False
    assert subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], cwd=workspace, text=True).split() == [host["github_sha"], SOURCE]
    assert subprocess.check_output(["git", "rev-parse", "HEAD^1^{tree}"], cwd=workspace, text=True).strip() == TREE
    return host


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--payload", required=True, type=Path)
    parser.add_argument("--evidence", required=True, type=Path)
    args = parser.parse_args()
    payload, evidence = args.payload.resolve(strict=True), args.evidence.resolve(strict=True)
    workspace = Path(os.environ["GITHUB_WORKSPACE"]).resolve(strict=True)
    assert evidence == workspace / EVIDENCE_NAME
    assert not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
    runtime = None
    status = 1
    try:
        write(evidence / "runner-host.json", native_host(workspace))
        environment = {key: os.environ[key] for key in ("PATH", "HOME", "TMPDIR", "LANG", "LC_ALL",
            "RUSTUP_HOME", "CARGO_HOME", "RUSTUP_TOOLCHAIN", "SDKROOT", "DEVELOPER_DIR",
            "GITHUB_WORKSPACE", "GITHUB_REPOSITORY", "GITHUB_REF", "GITHUB_EVENT_NAME", "GITHUB_EVENT_PATH",
            "GITHUB_SHA", "GITHUB_JOB", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "RUNNER_OS", "RUNNER_ARCH",
            "RUNNER_ENVIRONMENT", "RUNNER_TEMP") if key in os.environ}
        runtime = Path(tempfile.mkdtemp(prefix="jm.", dir="/tmp")).resolve(strict=True)
        current = runtime.stat()
        owner = {"uid": current.st_uid, "device": current.st_dev, "inode": current.st_ino,
                 "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"]}
        write(runtime / "owner.json", owner)
        owner["marker_sha256"] = sha(runtime / "owner.json")
        write(evidence / "shared-runtime-owner.json", owner)
        records = stages(payload, evidence, workspace, runtime, environment)
        status = 0 if all(item["state"] == "completed" and item["exit_code"] == 0 for item in records) else 1
    except Exception as error:
        write(evidence / "original-runner-error.json", {"error_class": type(error).__name__})
    finally:
        if runtime is not None:
            try:
                result = cleanup(runtime, owner)
            except Exception as error:
                result = {"owner_identity_verified": False, "runtime_removed": False, "candidate_removed": False,
                          "remaining_owned_processes": [], "error_class": type(error).__name__}
            write(evidence / "shared-cleanup.json", result)
            if not result["runtime_removed"]:
                status = 1
    return status


if __name__ == "__main__":
    raise SystemExit(main())
