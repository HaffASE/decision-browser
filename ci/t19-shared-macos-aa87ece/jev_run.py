"""Documented Jev arm entry: fresh pinned venv, one probe, complete cleanup."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

from jev_support import CHROME_SHA, REQUIREMENTS_SHA, requirements


def save(root, name, value):
    with (root / name).open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def host_gate(environment):
    assert platform.system() == "Darwin" and platform.machine() == "arm64" and os.getuid() != 0
    assert sys.version_info[:3] == (3, 13, 5)
    assert environment["RUNNER_OS"] == "macOS" and environment["RUNNER_ARCH"] == "ARM64"
    assert environment["RUNNER_ENVIRONMENT"] == "github-hosted"
    assert environment["GITHUB_REF"] == "refs/heads/codex/t19-shared-aa87ece-macos-keyless-20261210"
    assert environment["GITHUB_JOB"] == "t19-shared-macos-arm64"
    assert environment["GITHUB_RUN_ATTEMPT"] == "1"
    assert environment["GITHUB_RUN_ID"].isdigit()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--chrome", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    host_gate(os.environ)
    payload = Path(__file__).resolve().parent
    chrome, fixture = args.chrome.resolve(strict=True), args.fixture.resolve(strict=True)
    assert args.chrome.is_absolute() and args.fixture.is_absolute() and args.evidence.is_absolute()
    assert hashlib.sha256(chrome.read_bytes()).hexdigest() == CHROME_SHA
    lock = payload / "jev_requirements.txt"
    assert hashlib.sha256(lock.read_bytes()).hexdigest() == REQUIREMENTS_SHA
    pins = requirements(lock.read_bytes())
    assert pins["jev-ra"]["version"] == "0.2.8" and pins["browser-harness"]["version"] == "0.1.13"
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    assert not list(evidence.iterdir()), "evidence_must_be_fresh"
    dependencies, native = evidence / "dependencies", evidence / "native"
    dependencies.mkdir()
    native.mkdir()
    runtime = Path(tempfile.mkdtemp(prefix="jm.", dir="/tmp")).resolve(strict=True)
    identity = runtime.stat()
    save(evidence, "ownership.json", {"runtime": str(runtime), "uid": identity.st_uid,
         "device": identity.st_dev, "inode": identity.st_ino})
    save(evidence, "venue.json", {key: os.environ[key] for key in (
         "RUNNER_OS", "RUNNER_ARCH", "RUNNER_ENVIRONMENT", "GITHUB_REF", "GITHUB_JOB",
         "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")})
    child = {key: os.environ[key] for key in ("PATH", "LANG", "TERM") if key in os.environ}
    first_error, status = None, None
    try:
        install = [sys.executable, "-B", str(payload / "jev_install.py"), "--payload", str(payload),
                   "--runtime", str(runtime), "--evidence", str(dependencies)]
        with (evidence / "dependency-helper.stdout").open("x") as stdout, (evidence / "dependency-helper.stderr").open("x") as stderr:
            subprocess.run(install, env=child, cwd=runtime, stdin=subprocess.DEVNULL,
                           stdout=stdout, stderr=stderr, timeout=600, check=True)
        child.update(HOME=str(runtime / "h"), TMPDIR=str(runtime / "t"),
                     XDG_CONFIG_HOME=str(runtime / "x"), PYTHONDONTWRITEBYTECODE="1",
                     GITHUB_RUN_ID=os.environ["GITHUB_RUN_ID"], GITHUB_JOB=os.environ["GITHUB_JOB"])
        command = [str(runtime / "v/bin/python"), "-B", str(payload / "jev_probe.py"),
                   "--chrome", str(chrome), "--fixture", str(fixture), "--evidence", str(native)]
        with (evidence / "probe.stdout").open("x") as stdout, (evidence / "probe.stderr").open("x") as stderr:
            status = subprocess.run(command, env=child, cwd=runtime, stdin=subprocess.DEVNULL,
                                    stdout=stdout, stderr=stderr, timeout=180).returncode
        save(evidence, "execution.json", {"command": command, "exit_code": status,
             "environment_keys": sorted(child), "native_attempts": 1})
    except Exception as error:
        first_error = {"type": type(error).__name__, "message": str(error)}
        save(evidence, "original-runner-error.json", first_error)
    finally:
        current = runtime.stat()
        assert (current.st_uid, current.st_dev, current.st_ino) == (identity.st_uid, identity.st_dev, identity.st_ino)
        ps = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
        remaining = [line.strip() for line in ps.splitlines() if str(runtime) in line]
        if not remaining:
            shutil.rmtree(runtime)
        cleaned = not remaining and not runtime.exists()
        save(evidence, "dependency-runtime-cleanup.json", {"runtime_removed": not runtime.exists(),
             "remaining_owned_processes": remaining, "cleanup_verified": cleaned})
    if (native / "realm.json").is_file():
        realm = json.loads((native / "realm.json").read_bytes())
        realm["cleanup_verified"] = realm["cleanup_verified"] and cleaned
        if not cleaned or first_error is not None or status != 0:
            realm["status"] = "INCOMPLETE_NATIVE_REALM"
    else:
        realm = {"engine": "jev-ra", "chrome_version": None, "chrome_sha256": CHROME_SHA,
                 "fixture_sha256": hashlib.sha256(fixture.read_bytes()).hexdigest(),
                 "github_run_id": os.environ["GITHUB_RUN_ID"], "github_job": os.environ["GITHUB_JOB"],
                 "viewport": None, "navigator_language": None, "navigator_languages": [], "timezone": None,
                 "fixture_gets": 0, "fixture_ready": False, "cleanup_verified": cleaned,
                 "status": "INCOMPLETE_NATIVE_REALM"}
    save(evidence, "realm.json", realm)
    print(json.dumps(realm))
    return 0 if realm["status"] == "PASS_NATIVE_REALM" else 1


if __name__ == "__main__":
    raise SystemExit(main())
