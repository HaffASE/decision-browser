"""One non-hidden CI evidence directory; preserve first failures and fail closed."""
import argparse
import hashlib
import json
import os
from pathlib import Path

from validate_inputs import SOURCE, TREE

DIRECTORY = "t16-task-scope-evidence"


def save(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def root_for(workspace):
    root = workspace.resolve(strict=True) / DIRECTORY
    assert not root.is_symlink()
    return root


def initialize(workspace):
    root = root_for(workspace)
    root.mkdir(mode=0o700)
    save(root / "run-started.json", {"status": "STARTED_NATIVE_PROOF_PENDING",
         "source_commit": SOURCE, "source_tree": TREE, "evidence_path": str(root),
         "github_run_id": os.environ.get("GITHUB_RUN_ID"),
         "github_sha": os.environ.get("GITHUB_SHA")})
    print("T16_TASK_SCOPE_STARTED " + str(root), flush=True)
    return root


def start_run(workspace):
    root = root_for(workspace)
    if not root.exists():
        initialize(workspace)
    marker = json.loads((root / "run-started.json").read_bytes())
    assert marker["source_commit"] == SOURCE and marker["source_tree"] == TREE
    assert marker["evidence_path"] == str(root)
    assert marker["github_run_id"] == os.environ.get("GITHUB_RUN_ID")
    assert marker["github_sha"] == os.environ.get("GITHUB_SHA")
    with (root / "native-phase.json").open("x") as handle:
        json.dump({"status": "NATIVE_PHASE_STARTED_ONCE"}, handle)
    return root


def seal(workspace, exit_code):
    root = root_for(workspace)
    assert root.is_dir()
    status = {"status": "INCOMPLETE_NATIVE_TASK_SCOPE_SEVEN", "source_commit": SOURCE,
              "source_tree": TREE, "original_exit_code": exit_code,
              "human_T16": "PENDING", "paid_T15": "PENDING"}
    try:
        assert exit_code == 0, "native_command_failed"
        receipt = json.loads((root / "verification.json").read_bytes())
        assert receipt["status"] == "PASS_FIRST_REAL_TASKS_NATIVE_UBUNTU_CODEX_TASK_SCOPE_SEVEN"
        assert receipt["source_commit"] == SOURCE and receipt["source_tree"] == TREE
        assert receipt["passed"] == receipt["first_real_tasks"] == len(receipt["cases"]) == 7
        assert len({case["run_id"] for case in receipt["cases"]}) == 7
        assert receipt["native_human"] is False and receipt["human_T16"] == "PENDING"
        assert receipt["paid_calls"] == receipt["external_provider_calls"] == receipt["model_turns_started"] == 0
        assert json.loads((root / "command-status.json").read_bytes()) == {"probe": 0, "cleanup": 0, "audit": 0}
        assert json.loads((root / "scratch-cleanup.json").read_bytes())["remaining"] == []
        assert json.loads((root / "linux-preservation.json").read_bytes())["same"] is True
        plugins = json.loads((root / "plugins-feature.json").read_bytes())
        assert plugins == {
            "status": "VERIFIED_DISABLED",
            "binary_sha256": "fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0",
            "arguments": ["--disable", "plugins", "features", "list"],
            "exit_code": 0, "plugins_enabled": False, "isolated_config_root_removed": True,
        }
        for name in ("run-started.json", "native-phase.json", "t17-inputs.json", "native-host.json", "codex-input.json", "chrome-input.json", "plugins-feature.json", "plugins-feature.stdout", "plugins-feature.stderr"):
            assert (root / name).is_file() and not (root / name).is_symlink()
            if name.endswith(".json"):
                json.loads((root / name).read_bytes())
        status.update(status="VERIFIED_NATIVE_TASK_SCOPE_SEVEN_READY_FOR_UPLOAD", passed=7,
                      run_ids=[case["run_id"] for case in receipt["cases"]],
                      forms=sum(case["forms"] for case in receipt["cases"]),
                      verification_sha256=hashlib.sha256((root / "verification.json").read_bytes()).hexdigest())
    except Exception as error:
        status["proof_error"] = type(error).__name__ + ": " + str(error)
    files = []
    for path in sorted(root.rglob("*")):
        if path.is_symlink():
            status.update(status="INCOMPLETE_NATIVE_TASK_SCOPE_SEVEN", packaging_error="evidence_symlink")
            continue
        if path.is_file() and path.name not in ("evidence-status.json", "SHA256SUMS"):
            files.append(path)
    status["evidence_file_count"] = len(files) + 2
    output = root / "evidence-status.json"
    save(output, status)
    inventory = root / "SHA256SUMS"
    inventory.write_text("".join(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + str(path.relative_to(root)) + "\n"
                                 for path in sorted(files + [output])))
    print("T16_TASK_SCOPE_FINAL " + json.dumps(dict(status, inventory_sha256=hashlib.sha256(inventory.read_bytes()).hexdigest()), sort_keys=True), flush=True)
    return 0 if status["status"] == "VERIFIED_NATIVE_TASK_SCOPE_SEVEN_READY_FOR_UPLOAD" else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--start-run", action="store_true")
    mode.add_argument("--exit-code", type=int)
    args = parser.parse_args()
    if args.start_run:
        start_run(args.workspace)
    else:
        raise SystemExit(seal(args.workspace, args.exit_code))
