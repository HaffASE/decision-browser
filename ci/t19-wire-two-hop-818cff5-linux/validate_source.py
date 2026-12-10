"""Verify the native Ubuntu host and exact add-only first creation."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import subprocess

from contract import BRANCH, DRIVER, JOB, SOURCE, TREE


def validate_paths(manifest, actual):
    assert manifest["source_commit"] == SOURCE and manifest["source_tree"] == TREE
    files = manifest["files"]
    assert actual == set(files) | {DRIVER + "/payload-pins.json"}
    for name, row in files.items():
        path = PurePosixPath(name)
        assert not path.is_absolute() and ".." not in path.parts and "\\" not in name
        assert row["mode"] == "100644" and row["bytes"] > 0
    return files


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    env = os.environ
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    head = env["GITHUB_SHA"]
    def git(*arguments):
        return subprocess.check_output(["git", *arguments], text=True).strip()
    release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    assert platform.system() == "Linux" and platform.machine() == "x86_64" and os.getuid() > 0
    assert release["ID"].strip('"') == "ubuntu" and release["VERSION_ID"].strip('"') == "22.04"
    assert env["RUNNER_OS"] == "Linux" and env["RUNNER_ARCH"] == "X64" and env["RUNNER_ENVIRONMENT"] == "github-hosted"
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_EVENT_NAME"] == "push"
    assert env["GITHUB_REF"] == event["ref"] == "refs/heads/" + BRANCH
    assert env["GITHUB_RUN_ATTEMPT"] == "1" and env["GITHUB_JOB"] == JOB
    assert event["before"] == "0" * 40 and event["after"] == head and event["forced"] is False
    assert git("rev-parse", "HEAD") == head
    assert git("rev-list", "--parents", "-n", "1", head).split() == [head, SOURCE]
    assert git("rev-parse", SOURCE + "^{tree}") == TREE
    entries = git("diff", "--name-status", "--no-renames", "-z", SOURCE, head).split("\0")
    assert entries[-1] == "" and len(entries[:-1]) % 2 == 0
    assert all(state == "A" for state in entries[:-1:2])
    manifest = json.loads((Path(DRIVER) / "payload-pins.json").read_bytes())
    files = validate_paths(manifest, set(entries[1:-1:2]))
    for name, expected in files.items():
        path = Path(name)
        assert path.is_file() and not path.is_symlink()
        data = path.read_bytes()
        assert len(data) == expected["bytes"] and hashlib.sha256(data).hexdigest() == expected["sha256"], name
        index = git("ls-files", "--stage", "--", name)
        assert index.startswith("100644 ") and index.endswith("\t" + name)
    assert not git("status", "--porcelain", "--untracked-files=all")
    assert not env.get("GH_TOKEN") and not env.get("GITHUB_TOKEN")
    args.output.mkdir(mode=0o700)
    proof = {"status": "PASS_EXACT_NATIVE_SOURCE_AND_ADD_ONLY_TRANSPORT", "source_commit": SOURCE,
             "source_tree": TREE, "ci_commit": head, "github_run_id": int(env["GITHUB_RUN_ID"]),
             "github_job": JOB, "run_attempt": 1, "platform": "linux", "system": platform.system(),
             "machine": platform.machine(), "ubuntu": "22.04", "uid": os.getuid(),
             "payload_files_checked": len(files), "provider_calls": 0, "paid_calls": 0, "scored_trials": 0}
    with (args.output / "source-proof.json").open("x") as stream:
        json.dump(proof, stream, indent=2)
        stream.write("\n")
    print(json.dumps(proof, sort_keys=True))


if __name__ == "__main__":
    main()
