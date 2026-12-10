"""Check the immutable first-creation transport and actual native host."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import subprocess

from contract import BRANCH, DRIVER, PINS, SOURCE, TREE


def sha(data):
    return hashlib.sha256(data).hexdigest()


def validate_paths(manifest, actual):
    pins = manifest["files"]
    assert manifest["source_commit"] == SOURCE and manifest["source_tree"] == TREE
    expected = set(pins) | {DRIVER + "/payload-pins.json"}
    assert actual == expected, "unexpected_transport_paths"
    for name, pin in pins.items():
        path = PurePosixPath(name)
        assert not path.is_absolute() and ".." not in path.parts and "\\" not in name
        assert pin["mode"] == "100644"
    return pins


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=PINS, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    env = os.environ
    pin = PINS[args.platform]
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    head = env["GITHUB_SHA"]
    def git(*values):
        return subprocess.check_output(["git", *values], text=True).strip()
    assert platform.system() == pin["system"] and platform.machine() == pin["machine"]
    assert env["RUNNER_OS"] == pin["runner_os"] and env["RUNNER_ARCH"] == pin["runner_arch"]
    assert env["RUNNER_ENVIRONMENT"] == "github-hosted" and os.getuid() != 0
    if args.platform == "linux":
        release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
        assert release["ID"].strip('"') == "ubuntu" and release["VERSION_ID"].strip('"') == "22.04"
    else:
        assert platform.mac_ver()[0].startswith("15.")
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_EVENT_NAME"] == "push"
    assert env["GITHUB_REF"] == event["ref"] == "refs/heads/" + BRANCH
    assert env["GITHUB_JOB"] == pin["job"] and env["GITHUB_RUN_ATTEMPT"] == "1"
    assert event["before"] == "0" * 40 and event["after"] == head and event["forced"] is False
    assert git("rev-parse", "HEAD") == head
    assert git("rev-list", "--parents", "-n", "1", head).split() == [head, SOURCE]
    assert git("rev-parse", SOURCE + "^{tree}") == TREE
    raw_changes = git("diff", "--name-status", "--no-renames", "-z", SOURCE, head).split("\0")
    assert raw_changes[-1] == ""
    assert len(raw_changes[:-1]) % 2 == 0
    assert all(state == "A" for state in raw_changes[:-1:2])
    manifest = json.loads((Path(DRIVER) / "payload-pins.json").read_bytes())
    pins = validate_paths(manifest, set(raw_changes[1:-1:2]))
    for name, expected in pins.items():
        path = Path(name)
        assert path.is_file() and not path.is_symlink()
        data = path.read_bytes()
        assert len(data) == expected["bytes"] and sha(data) == expected["sha256"], name
        index = git("ls-files", "--stage", "--", name)
        assert index.startswith("100644 ") and index.endswith("\t" + name)
    assert not git("status", "--porcelain", "--untracked-files=all")
    assert not env.get("GH_TOKEN") and not env.get("GITHUB_TOKEN")
    args.output.mkdir(mode=0o700)
    proof = {
        "status": "PASS_EXACT_NATIVE_SOURCE_AND_ADD_ONLY_TRANSPORT",
        "source_commit": SOURCE, "source_tree": TREE, "ci_commit": head,
        "platform": args.platform, "system": platform.system(), "machine": platform.machine(),
        "release": platform.release(), "macos": platform.mac_ver()[0] if args.platform == "macos" else None,
        "github_run_id": int(env["GITHUB_RUN_ID"]), "github_job": env["GITHUB_JOB"], "github_run_attempt": 1,
        "payload_files_checked": len(pins), "uid": os.getuid(),
        "external_provider_calls": 0, "paid_calls": 0, "scored_trials": 0,
    }
    with (args.output / "source-proof.json").open("x") as output:
        json.dump(proof, output, indent=2)
        output.write("\n")
    print(json.dumps(proof, sort_keys=True))


if __name__ == "__main__":
    main()
