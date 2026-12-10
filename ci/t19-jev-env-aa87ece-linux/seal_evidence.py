"""Always retain early evidence and fail closed when native proof is absent."""
import argparse
import hashlib
import json
import os
from pathlib import Path

from validate import EVIDENCE_NAME, SOURCE, TREE, handoff, validate


def evidence_path(workspace):
    workspace = workspace.resolve(strict=True)
    root = workspace / EVIDENCE_NAME
    assert workspace.is_dir() and not root.is_symlink()
    return root


def initialize(workspace):
    root = evidence_path(workspace)
    root.mkdir(mode=0o700)
    started = {"status": "STARTED_NATIVE_JEV_PROOF_PENDING", "source_commit": SOURCE,
               "source_tree": TREE, "evidence_path": str(root), "github_run_id": os.environ.get("GITHUB_RUN_ID"),
               "github_sha": os.environ.get("GITHUB_SHA"), "github_job": os.environ.get("GITHUB_JOB")}
    with (root / "run-started.json").open("x") as output:
        json.dump(started, output, indent=2)
        output.write("\n")
    print("T19_JEV_EVIDENCE_STARTED " + str(root), flush=True)
    return root


def seal(workspace, original_exit_code):
    root = evidence_path(workspace)
    assert root.is_dir()
    summary = {"status": "INCOMPLETE_ORIGINAL_NATIVE_JEV_PROOF", "source_commit": SOURCE,
               "source_tree": TREE, "original_step_exit_code": original_exit_code,
               "evidence_path": str(root)}
    try:
        assert original_exit_code == 0, "original_native_step_failed"
        started = json.loads((root / "run-started.json").read_bytes())
        assert started["evidence_path"] == str(root) and started["source_commit"] == SOURCE
        handoff(Path(__file__).resolve().parent)
        actual = validate(root)
        published = json.loads((root / "verification.json").read_bytes())
        assert published == actual
        assert (root / "browser-environment.json").is_file()
        assert (root / "mcp-messages.json").is_file()
        summary["status"] = "VERIFIED_NATIVE_JEV_READINESS_PROOF_READY_FOR_UPLOAD"
        summary["native_verification"] = actual
    except Exception as error:
        summary["proof_error"] = type(error).__name__ + ": " + str(error)
    files = []
    try:
        for path in sorted(root.rglob("*")):
            assert not path.is_symlink()
            if path.is_file():
                assert path.stat().st_size < 64 * 1024 * 1024
                assert path.suffix not in (".whl", ".zip", ".exe")
                assert path.name not in ("chrome", "chrome_crashpad_handler")
                if path.name not in ("evidence-status.json", "SHA256SUMS"):
                    files.append(path)
        summary["evidence_file_count"] = len(files) + 2
    except Exception as error:
        summary["status"] = "INCOMPLETE_ORIGINAL_NATIVE_JEV_PROOF"
        summary["packaging_error"] = type(error).__name__ + ": " + str(error)
    status = root / "evidence-status.json"
    status.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
    inventory = root / "SHA256SUMS"
    inventory.write_text("".join(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + str(path.relative_to(root)) + "\n"
                                 for path in sorted(files + [status])))
    print("T19_JEV_EVIDENCE_FINAL " + json.dumps(dict(summary,
          evidence_status_sha256=hashlib.sha256(status.read_bytes()).hexdigest(),
          inventory_sha256=hashlib.sha256(inventory.read_bytes()).hexdigest()), sort_keys=True), flush=True)
    return 0 if summary["status"] == "VERIFIED_NATIVE_JEV_READINESS_PROOF_READY_FOR_UPLOAD" else 1


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--initialize", action="store_true")
    parser.add_argument("--exit-code", type=int)
    args = parser.parse_args()
    if args.initialize:
        initialize(args.workspace)
    else:
        assert args.exit_code is not None
        raise SystemExit(seal(args.workspace, args.exit_code))


if __name__ == "__main__":
    main()
