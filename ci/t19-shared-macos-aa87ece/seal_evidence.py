"""Retain the original shared readiness result and a bounded evidence inventory."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re

from validate_shared import EVIDENCE_NAME, SOURCE, TREE, assess, handoff, read, sha


def location(workspace):
    workspace = workspace.resolve(strict=True)
    root = workspace / EVIDENCE_NAME
    assert workspace.is_dir() and not root.is_symlink()
    return root


def initialize(workspace):
    root = location(workspace)
    root.mkdir(mode=0o700)
    marker = {"status": "STARTED_SHARED_MACOS_READINESS_PENDING", "source_commit": SOURCE,
              "source_tree": TREE, "github_run_id": int(os.environ.get("GITHUB_RUN_ID", "0")),
              "github_sha": os.environ.get("GITHUB_SHA"), "github_job": os.environ.get("GITHUB_JOB")}
    with (root / "run-started.json").open("x") as output:
        json.dump(marker, output, indent=2)
        output.write("\n")
    print("T19_SHARED_MACOS_EVIDENCE_STARTED " + str(root), flush=True)
    return root


def sanitize(root):
    """Keep only bounded evidence, recording any excluded generated payload."""
    changed, excluded = [], []
    for path in sorted(root.rglob("*")):
        if path in (root / "evidence-status.json", root / "SHA256SUMS"):
            continue
        name = str(path.relative_to(root))
        if path.is_symlink():
            excluded.append({"path": name, "reason": "symlink"})
            path.unlink()
            continue
        if not path.is_file():
            continue
        size = path.stat().st_size
        forbidden = path.suffix.lower() in (".zip", ".whl", ".gz", ".tgz", ".tar", ".exe", ".dylib")
        with path.open("rb") as stream:
            magic = stream.read(4)
        forbidden = forbidden or magic in (b"\x7fELF", bytes.fromhex("cffaedfe"), bytes.fromhex("cafebabe"), b"PK\x03\x04")
        if forbidden or size > 32 * 1024 * 1024:
            excluded.append({"path": name, "bytes": size, "reason": "package_binary_or_size_limit"})
            path.unlink()
            continue
        raw = path.read_bytes()
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            continue
        retained = re.sub(r"/(?:Users|home)/(?!runner(?:/|$))[^/\s\"']+", "/build/user", text).encode()
        if retained != raw:
            changed.append({"path": name, "original_sha256": hashlib.sha256(raw).hexdigest(),
                            "retained_sha256": hashlib.sha256(retained).hexdigest()})
            path.write_bytes(retained)
    return {"private_path_redactions": changed, "excluded_generated_files": excluded}


def seal(workspace, payload, original_exit_code):
    root = location(workspace)
    assert root.is_dir()
    hygiene = sanitize(root)
    summary = {"status": "INCOMPLETE_SHARED_MACOS_READINESS", "source_commit": SOURCE, "source_tree": TREE,
               "original_step_exit_code": original_exit_code, "actual_paired_trials": 0, "scored_t19_trials": 0,
               "full_T17": False, "hygiene": hygiene}
    try:
        assert original_exit_code == 0, "original_shared_step_failed"
        handoff(payload)
        actual = assess(root)
        assert actual["status"] == "PASS_SHARED_MACOS_READINESS_ENVIRONMENT", "shared_native_or_environment_incomplete"
        assert read(root / "verification.json") == actual, "published_verification_mismatch"
        assert not hygiene["excluded_generated_files"], "evidence_hygiene_incomplete"
        summary["status"] = "VERIFIED_SHARED_MACOS_READINESS_READY_FOR_UPLOAD"
        summary["native_verification"] = actual
    except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
        summary["error_code"] = str(error) if isinstance(error, AssertionError) else type(error).__name__
    files = [path for path in sorted(root.rglob("*")) if path.is_file() and path not in (root / "evidence-status.json", root / "SHA256SUMS")]
    assert len(files) <= 512 and sum(path.stat().st_size for path in files) <= 128 * 1024 * 1024
    summary["evidence_files"] = len(files) + 2
    status = root / "evidence-status.json"
    status.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
    inventory = root / "SHA256SUMS"
    inventory.write_text("".join(sha(path) + "  " + str(path.relative_to(root)) + "\n" for path in sorted(files + [status])))
    print("T19_SHARED_MACOS_EVIDENCE_FINAL " + json.dumps({"status": summary["status"],
          "evidence_status_sha256": sha(status), "inventory_sha256": sha(inventory),
          "evidence_files": summary["evidence_files"]}, sort_keys=True), flush=True)
    return 0 if summary["status"] == "VERIFIED_SHARED_MACOS_READINESS_READY_FOR_UPLOAD" else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", required=True, type=Path)
    parser.add_argument("--payload", type=Path)
    parser.add_argument("--initialize", action="store_true")
    parser.add_argument("--exit-code", type=int)
    args = parser.parse_args()
    if args.initialize:
        initialize(args.workspace)
        return 0
    assert args.exit_code is not None and args.payload is not None
    return seal(args.workspace, args.payload, args.exit_code)


if __name__ == "__main__":
    raise SystemExit(main())
