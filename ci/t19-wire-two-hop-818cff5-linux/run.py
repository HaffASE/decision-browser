"""Run four original native observations through the scoped two-hop TLS fixture."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import urllib.request

from contract import ARCHIVE_SHA, BINARY_SHA, CHROME_ARCHIVE_SHA, CHROME_BINARY_SHA
from contract import BRANCH, DRIVER, JOB, LIMITS, PACKAGE, SOURCE, TREE, WHEEL_SHA


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def save(path, value):
    with path.open("x") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")


def command(arguments, environment, stdout, stderr, timeout):
    with stdout.open("xb") as out, stderr.open("xb") as err:
        process = subprocess.Popen(arguments, env=environment, stdin=subprocess.DEVNULL,
                                   stdout=out, stderr=err, start_new_session=True)
        try:
            return process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=10)
            return 124


def remaining_owned(runtime):
    rows = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
    return [line.strip() for line in rows.splitlines()
            if str(runtime) in line and line.strip().split(maxsplit=1)[0] != str(os.getpid())]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    driver = Path(__file__).resolve().parent
    out = args.output.resolve(strict=True)
    source = json.loads((out / "source-proof.json").read_bytes())
    assert source["source_commit"] == SOURCE and source["source_tree"] == TREE
    assert source["github_job"] == JOB and source["github_run_id"] == int(os.environ["GITHUB_RUN_ID"])
    assert os.environ["GITHUB_REF"] == "refs/heads/" + BRANCH and os.environ["GITHUB_RUN_ATTEMPT"] == "1"
    assert not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
    inputs = args.input.resolve(strict=True)
    package = inputs / PACKAGE
    assert sha(package) == ARCHIVE_SHA
    shutil.copyfile(inputs / "t17-inputs.json", out / "t17-inputs.json")
    shutil.copyfile(driver / "payload-pins.json", out / "payload-pins.json")
    runtime = Path(tempfile.mkdtemp(prefix="jl.", dir="/tmp")).resolve(strict=True)
    identity = runtime.stat()
    runtime_identity = (identity.st_uid, identity.st_dev, identity.st_ino)
    assert runtime.parent == Path("/tmp").resolve() and identity.st_uid == os.getuid()
    save(runtime / "owner.json", {"uid": identity.st_uid, "device": identity.st_dev, "inode": identity.st_ino})
    owner_sha = sha(runtime / "owner.json")
    cases = []
    error = None
    result = {"status": "INCOMPLETE_NATIVE_TWO_HOP_WIRE_OBSERVATIONS",
              "source_commit": SOURCE, "source_tree": TREE, "github_sha": os.environ["GITHUB_SHA"],
              "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_job": JOB, "run_attempt": 1,
              "native_limits": LIMITS, "shared_limits": {"attempts": 12, "request_bytes": 131072, "seconds": 75},
              "provider_calls": 0, "paid_calls": 0, "scored_t19_trials": 0,
              "scope": "exact native clients and controlled local TLS receiver observations"}
    environment = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ}
    environment["PYTHONDONTWRITEBYTECODE"] = "1"
    try:
        deps = out / "dependencies"
        deps.mkdir(mode=0o700)
        status = command([sys.executable, "-B", str(driver / "install_dependencies.py"),
                          "--payload", str(driver), "--runtime", str(runtime), "--evidence", str(deps)],
                         environment, out / "dependency-prepare.stdout", out / "dependency-prepare.stderr", 300)
        assert status == 0, "pinned_dependency_preparation_failed"
        python = runtime / "v/bin/python"
        wheel, = [path for path in (runtime / "w").iterdir() if path.name.startswith("jev_ra-0.2.8-")]
        assert sha(wheel) == WHEEL_SHA
        import prepare_chrome
        archive = runtime / "chrome-linux64.zip"
        opener = urllib.request.build_opener(prepare_chrome.NoRedirect(), urllib.request.ProxyHandler({}))
        download = prepare_chrome.download(archive, opener=opener)
        save(out / "chrome-download.json", download)
        assert download["sha256"] == CHROME_ARCHIVE_SHA
        extracted = prepare_chrome.extract(archive, runtime / "chrome")
        save(out / "chrome-extraction.json", extracted)
        chrome = Path(extracted["binary"]).resolve(strict=True)
        assert chrome.is_relative_to(runtime) and sha(chrome) == extracted["binary_sha256"] == CHROME_BINARY_SHA
        scoped = dict(environment, HOME=str(runtime / "h"), XDG_CONFIG_HOME=str(runtime / "x"),
                      TMPDIR=str(runtime / "t"), TZ="UTC")
        version = subprocess.check_output([str(chrome), "--version"], env=scoped, text=True, timeout=30).strip()
        assert version == "Google Chrome for Testing 160.0.8195.19"
        save(out / "chrome-input.json", {"status": "VERIFIED_PINNED_NATIVE_CHROME", "version": version,
             "archive_sha256": CHROME_ARCHIVE_SHA, "binary_sha256": CHROME_BINARY_SHA,
             "sandbox_disabled": False, "tls": "default_https_validation"})
        (out / "cases").mkdir(mode=0o700)
        for engine in ("db", "jev"):
            for mode in ("attempts", "bytes"):
                name = engine + "-" + mode
                case_dir = out / "cases" / name
                argv = [str(python), "-B", str(driver / "native/run_native.py"), "--platform", "linux",
                        "--engine", engine, "--case", mode, "--gate-dir", str(driver / "gate"),
                        "--chrome", str(chrome), "--evidence", str(case_dir)]
                argv += ["--product-archive", str(package)] if engine == "db" else ["--jev-wheel", str(wheel)]
                code = command(argv, scoped, out / (name + ".stdout"), out / (name + ".stderr"), 160)
                replay = None
                if (case_dir / "native-case.json").is_file():
                    replay = command([str(python), "-B", str(driver / "native/verify_native.py"),
                                      "--evidence", str(case_dir)], scoped,
                                     out / (name + "-verification.json"), out / (name + "-verification.stderr"), 30)
                gate_replay = None
                if (case_dir / "gate/final-snapshot.json").is_file() and (case_dir / "receiver/final-snapshot.json").is_file():
                    gate_replay = command([str(python), "-B", str(driver / "gate/verify_gate.py"),
                                           "--gate", str(case_dir / "gate"), "--receiver", str(case_dir / "receiver")],
                                          scoped, out / (name + "-gate-verification.json"),
                                          out / (name + "-gate-verification.stderr"), 30)
                cases.append({"case": name, "engine": engine, "mode": mode, "exit_code": code,
                              "native_replay_exit_code": replay, "gate_replay_exit_code": gate_replay, "invocation": argv,
                              "native_attempts_requested": 1})
        if len(cases) == 4 and all(row["exit_code"] == row["native_replay_exit_code"] == row["gate_replay_exit_code"] == 0 for row in cases):
            result["status"] = "PASS_FOUR_NATIVE_TWO_HOP_WIRE_OBSERVATIONS"
    except Exception as failure:
        error = {"type": type(failure).__name__, "message": str(failure)}
    finally:
        remaining = remaining_owned(runtime)
        current = runtime.stat()
        assert (current.st_uid, current.st_dev, current.st_ino) == runtime_identity
        assert sha(runtime / "owner.json") == owner_sha
        if not remaining:
            shutil.rmtree(runtime)
        cleanup = {"owned_runtime_removed": not runtime.exists(), "owned_processes_remaining": remaining}
        result.update(case_runs=cases, bootstrap_error=error, cleanup=cleanup)
        if remaining or runtime.exists():
            result["status"] = "INCOMPLETE_NATIVE_TWO_HOP_WIRE_OBSERVATIONS"
        save(out / "evidence-status.json", result)
        files = sorted(path for path in out.rglob("*") if path.is_file())
        assert all(not path.is_symlink() and path.stat().st_size <= 16 * 1024 * 1024 for path in files)
        assert all(path.suffix != ".key" for path in files), "fixture_private_key_retained"
        with (out / "SHA256SUMS").open("x") as stream:
            for path in files:
                stream.write(sha(path) + "  " + path.relative_to(out).as_posix() + "\n")
        print("T19_TWO_HOP_FINAL " + json.dumps({"status": result["status"],
              "evidence_status_sha256": sha(out / "evidence-status.json"),
              "inventory_sha256": sha(out / "SHA256SUMS")}, sort_keys=True), flush=True)
    return 0 if result["status"] == "PASS_FOUR_NATIVE_TWO_HOP_WIRE_OBSERVATIONS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
