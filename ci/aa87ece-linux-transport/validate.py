"""Check the scoped first-push transport before starting a native job."""

import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess


SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
REF = "refs/heads/codex/verify-aa87ece-linux-keyless-20261210"
WORKFLOW = ".github/workflows/verify-aa87ece-linux-keyless.yml"
COMMON = "ci/aa87ece-linux-transport/validate.py"
CLIENT = "ci/client-aa87ece-linux/"
CLIENT_FILES = {
    "app-server-installed-probe.py", "after-dispatch-probe.py", "calendar-form-probe.py",
    "calendar-expiry-probe.py", "fixture_host.rs", "fetch_t17.py", "run.sh",
    "validate_receipts.py", "test_payload.py",
}
OBSERVER = "ci/observe-aa87ece-linux/"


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

    pins = json.loads(Path(OBSERVER + "payload-pins.json").read_bytes())
    declared = json.loads(Path(OBSERVER + "producer-paths.json").read_bytes())
    expected = {WORKFLOW, COMMON, *(CLIENT + name for name in CLIENT_FILES),
                OBSERVER + "payload-pins.json", *(OBSERVER + name for name in pins)}
    require(len(declared) == len(expected) and set(declared) == expected, "transport_declared_scope_mismatch")
    changes = git("diff", "--name-status", "--no-renames", "-z", SOURCE, head).split("\0")[:-1]
    require(len(changes) == 2 * len(expected) and set(changes[1::2]) == expected
            and all(status == "A" for status in changes[::2]), "transport_changes_outside_declared_additions")
    require(all(Path(name).is_file() and not Path(name).is_symlink() for name in expected), "transport_files_must_be_regular")
    for name, digest in pins.items():
        require(hashlib.sha256(Path(OBSERVER + name).read_bytes()).hexdigest() == digest, "observer_input_digest_changed")
    print(json.dumps({"source_commit": SOURCE, "source_tree": TREE, "transport_commit": head,
                      "added_files": len(expected), "first_push": True, "run_attempt": 1}))


if __name__ == "__main__":
    main()
