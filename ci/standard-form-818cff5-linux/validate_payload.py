"""Require one first native workflow and all exact payload/source pins."""
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import subprocess

ROOT = Path(__file__).resolve().parent
SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
REF = "refs/heads/codex/standard-form-818cff5-linux-keyless-20261211"
HANDOFF_SHA = "cb8742363c6e72c78c75f7c21e7243d3d7733b5c09cfd73d7e46944149fda05f"
MAC_VERIFY_SHA = "014049e0ca73d1c999bd4475d10b122a4da528924ef830063168619aa78e2f55"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify_pins(root):
    pins = json.loads((root / "payload-pins.json").read_bytes())
    assert pins["source_commit"] == SOURCE and pins["source_tree"] == TREE
    inventory = pins["files"]
    assert inventory and "payload-pins.json" not in inventory
    actual = {str(path.relative_to(root)) for path in root.rglob("*") if path.is_file()}
    assert actual == set(inventory) | {"payload-pins.json"}
    for name, spec in inventory.items():
        path = PurePosixPath(name)
        assert path.parts and not path.is_absolute() and ".." not in path.parts and "\\" not in name
        target = root / name
        assert target.is_file() and not target.is_symlink() and target.resolve().is_relative_to(root.resolve())
        assert target.stat().st_size == spec["bytes"] and sha(target) == spec["sha256"]
    handoff_file = root / "mac-handoff.json"
    assert sha(handoff_file) == HANDOFF_SHA
    handoff = json.loads(handoff_file.read_bytes())
    assert handoff["source_commit"] == SOURCE and handoff["source_tree"] == TREE
    assert handoff["verification_sha256"] == MAC_VERIFY_SHA
    for name, spec in handoff["portable_files"].items():
        if name == "driver.py":
            continue
        target = root / ("mac_case_verifier.py" if name == "verify.py" else name)
        assert target.stat().st_size == spec["bytes"] and sha(target) == spec["sha256"]
    return pins


def main():
    verify_pins(ROOT)
    env = os.environ
    assert platform.system() == "Linux" and platform.machine() == "x86_64"
    assert env["RUNNER_ARCH"] == "X64" and env["RUNNER_OS"] == "Linux"
    assert env["RUNNER_ENVIRONMENT"] == "github-hosted" and env["GITHUB_EVENT_NAME"] == "push"
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_REF"] == REF
    assert env["GITHUB_JOB"] == "standard-form-linux-amd64"
    assert env["GITHUB_RUN_ATTEMPT"] == "1"
    assert not env.get("GH_TOKEN") and not env.get("GITHUB_TOKEN")
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    assert event["ref"] == REF and event["before"] == "0" * 40 and event["forced"] is False
    assert event["after"] == env["GITHUB_SHA"]
    workspace = Path(env["GITHUB_WORKSPACE"]).resolve(strict=True)
    assert ROOT == workspace / "ci/standard-form-818cff5-linux"
    parents = subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], cwd=workspace, text=True).split()
    assert parents == [env["GITHUB_SHA"], SOURCE]
    assert subprocess.check_output(["git", "rev-parse", SOURCE + "^{tree}"], cwd=workspace, text=True).strip() == TREE
    handoff = json.loads((ROOT / "mac-handoff.json").read_bytes())
    for name in handoff["portable_files"]:
        if name.startswith("harness/frozen/"):
            source_path = name.removeprefix("harness/frozen/")
            body = subprocess.check_output(["git", "show", SOURCE + ":" + source_path], cwd=workspace)
            assert hashlib.sha256(body).hexdigest() == handoff["portable_files"][name]["sha256"]
    print("verified exact standard-form fixture payload")


if __name__ == "__main__":
    main()
