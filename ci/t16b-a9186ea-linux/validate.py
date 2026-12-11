"""Check the scoped first-push transport before starting a native job."""

import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess


SOURCE = "a9186eacd030a05df1454b109f681ff46ef59059"
TREE = "539667a1988382c7eca5328990063c5ec288cd3f"
REF = "refs/heads/codex/t16b-a9186ea-ubuntu-before-20261211"
WORKFLOW = ".github/workflows/t16b-a9186ea-linux-keyless.yml"
COMMON = "ci/t16b-a9186ea-linux/validate.py"
CLIENT = "ci/t16b-a9186ea-linux/"
CLIENT_FILES = {
    "app-server-installed-probe.py", "after-dispatch-probe.py", "calendar-form-probe.py",
    "calendar-expiry-probe.py", "calendar-cancel-probe.py", "fixture_host.rs", "fetch_t17.py", "run.sh",
    "validate_receipts.py", "test_payload.py",
}


def require(condition, code):
    if not condition:
        raise SystemExit(code)


def git(*arguments):
    return subprocess.check_output(["git", *arguments], text=True)


def main():
    env = os.environ
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    head = env["GITHUB_SHA"]
    require(platform.system() == "Linux" and platform.machine() == "x86_64"
            and env.get("RUNNER_OS") == "Linux" and env.get("RUNNER_ARCH") == "X64"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted", "native_ubuntu_required")
    release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    require(release["ID"].strip('"') == "ubuntu" and release["VERSION_ID"].strip('"') == "22.04", "ubuntu_22_04_required")
    require(env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_EVENT_NAME"] == "push"
            and env["GITHUB_REF"] == event["ref"] == REF and env["GITHUB_RUN_ATTEMPT"] == "1"
            and event["before"] == "0" * 40 and event["after"] == head and event["forced"] is False,
            "first_creation_push_required")
    require(git("rev-parse", "HEAD").strip() == head and git("rev-list", "--parents", "-n", "1", head).split() == [head, SOURCE]
            and git("rev-parse", SOURCE + "^{tree}").strip() == TREE, "exact_candidate_parent_required")
    require(not git("status", "--porcelain", "--untracked-files=all"), "checkout_must_be_clean")

    pins = json.loads(Path(CLIENT + "payload-pins.json").read_bytes())
    require(pins["source_commit"] == SOURCE and pins["source_tree"] == TREE, "payload_source_mismatch")
    expected = {WORKFLOW, COMMON, CLIENT + "payload-pins.json", *(CLIENT + name for name in CLIENT_FILES)}
    require(set(pins["files"]) == CLIENT_FILES, "payload_file_inventory_mismatch")
    changes = git("diff", "--name-status", "--no-renames", "-z", SOURCE, head).split("\0")[:-1]
    require(len(changes) == 2 * len(expected) and set(changes[1::2]) == expected
            and all(status == "A" for status in changes[::2]), "transport_changes_outside_declared_additions")
    require(all(Path(name).is_file() and not Path(name).is_symlink() for name in expected), "transport_files_must_be_regular")
    for name, spec in pins["files"].items():
        data = Path(CLIENT + name).read_bytes()
        require(len(data) == spec["bytes"] and hashlib.sha256(data).hexdigest() == spec["sha256"], "client_payload_digest_changed")
    print(json.dumps({"source_commit": SOURCE, "source_tree": TREE, "transport_commit": head,
                      "added_files": len(expected), "first_push": True, "run_attempt": 1}))


if __name__ == "__main__":
    main()
