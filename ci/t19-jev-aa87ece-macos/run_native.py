"""Host gate, private dependency setup, one native probe and owned cleanup."""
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

from validate import CHROME_ARCHIVE_SHA, CHROME_BINARY_SHA, JOB, REF, SOURCE, TREE


def save(root, name, value):
    with (root / name).open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    payload, evidence = args.payload.resolve(strict=True), args.evidence.resolve(strict=True)
    env = os.environ
    workspace = Path(env["GITHUB_WORKSPACE"]).resolve(strict=True)
    assert evidence == workspace / "t19-jev-macos-evidence"
    assert platform.system() == "Darwin" and platform.machine() == "arm64" and os.getuid() != 0
    assert sys.version_info[:3] == (3, 13, 5)
    assert env["RUNNER_OS"] == "macOS" and env["RUNNER_ARCH"] == "ARM64"
    assert env["RUNNER_ENVIRONMENT"] == "github-hosted" and platform.mac_ver()[0]
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_REF"] == REF
    assert env["GITHUB_JOB"] == JOB and env["GITHUB_RUN_ATTEMPT"] == "1"
    assert env["GITHUB_EVENT_NAME"] == "push" and not env.get("GH_TOKEN") and not env.get("GITHUB_TOKEN")
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    assert event["ref"] == REF and event["before"] == "0" * 40 and event["after"] == env["GITHUB_SHA"]
    assert event["forced"] is False
    assert subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], cwd=workspace, text=True).split() == [env["GITHUB_SHA"], SOURCE]
    assert subprocess.check_output(["git", "rev-parse", "HEAD^1^{tree}"], cwd=workspace, text=True).strip() == TREE
    host = {"system": "Darwin", "machine": "arm64", "macos": platform.mac_ver()[0], "kernel": platform.release(),
            "uid": os.getuid(), "source_commit": SOURCE, "source_tree": TREE,
            "runner_os": env["RUNNER_OS"], "runner_arch": env["RUNNER_ARCH"],
            "runner_environment": env["RUNNER_ENVIRONMENT"],
            "github_run_id": int(env["GITHUB_RUN_ID"]), "github_run_attempt": 1,
            "github_sha": env["GITHUB_SHA"], "github_job": JOB}
    save(evidence, "native-host.json", host)
    runtime = Path(tempfile.mkdtemp(prefix="jm.", dir="/tmp")).resolve(strict=True)
    identity = runtime.stat()
    marker = {"path": str(runtime), "uid": identity.st_uid, "device": identity.st_dev,
              "inode": identity.st_ino, "github_run_id": host["github_run_id"], "github_sha": host["github_sha"]}
    owner = runtime / "owner.json"
    owner.write_text(json.dumps(marker, sort_keys=True) + "\n")
    owner_digest = hashlib.sha256(owner.read_bytes()).hexdigest()
    save(evidence, "runtime-ownership.json", dict(marker, marker_sha256=owner_digest))
    child_env = {name: env[name] for name in ("PATH", "LANG", "LC_ALL") if name in env}
    status = None
    try:
        # The dependency helper creates this runtime's h/x/t before any pip network request.
        with (evidence / "dependency-helper.stdout").open("xb") as stdout, (evidence / "dependency-helper.stderr").open("xb") as stderr:
            subprocess.run([sys.executable, "-B", str(payload / "install_dependencies.py"),
                            "--payload", str(payload), "--runtime", str(runtime), "--evidence", str(evidence)],
                           env=child_env, cwd=runtime, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
                           timeout=600, check=True)
        child_env.update(HOME=str(runtime / "h"), XDG_CONFIG_HOME=str(runtime / "x"), TMPDIR=str(runtime / "t"))
        with (evidence / "chrome-helper.stdout").open("xb") as stdout, (evidence / "chrome-helper.stderr").open("xb") as stderr:
            subprocess.run([sys.executable, "-B", str(payload / "prepare_pinned_chrome.py"), "--scratch", str(runtime),
                            "--evidence", str(evidence)], env=child_env, cwd=runtime, stdin=subprocess.DEVNULL,
                           stdout=stdout, stderr=stderr, timeout=240, check=True)
        chrome = json.loads((evidence / "chrome-input.json").read_bytes())
        assert chrome["download"]["sha256"] == CHROME_ARCHIVE_SHA
        assert chrome["extracted"]["binary_sha256"] == CHROME_BINARY_SHA
        command = [str(runtime / "v/bin/python"), "-B", str(payload / "probe.py"),
                   "--runtime", str(runtime), "--evidence", str(evidence)]
        with (evidence / "probe.stdout").open("xb") as stdout, (evidence / "probe.stderr").open("xb") as stderr:
            process = subprocess.run(command, env=child_env, cwd=runtime, stdin=subprocess.DEVNULL,
                                     stdout=stdout, stderr=stderr, timeout=360)
        status = process.returncode
        save(evidence, "probe-command.json", {"command": command, "exit_code": status,
             "environment_keys": sorted(child_env), "native_attempts": 1})
    finally:
        assert runtime.parent == Path("/tmp").resolve() and runtime.name.startswith("jm.") and not runtime.is_symlink()
        current = runtime.stat()
        assert (current.st_uid, current.st_dev, current.st_ino) == (marker["uid"], marker["device"], marker["inode"])
        assert hashlib.sha256(owner.read_bytes()).hexdigest() == owner_digest
        processes = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
        own = [row.strip() for row in processes.splitlines() if str(runtime) in row]
        removed = False
        if not own:
            shutil.rmtree(runtime)
            removed = not runtime.exists()
        save(evidence, "runtime-cleanup.json", {"runtime": str(runtime), "remaining_owned_processes": own,
             "runtime_removed": removed, "owner_marker_sha256": owner_digest,
             "user_registry_paths_read_or_written": False})
        assert not own and removed
    assert status == 0, "original_native_probe_failed"


if __name__ == "__main__":
    main()
