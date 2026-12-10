"""Keep the CI upload path explicit and make missing native proof fail closed."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys

from validate_probe import SOURCE, TREE, handoff, validate

NAME = "t19-native-evidence"
REQUIRED = (
    "run-started.json", "native-host.json", "chrome-input.json",
    "probe-command.json", "node-runtime.json", "dom/raw.json",
    "dom/fixture.html", "verification.json", "runtime-cleanup.json",
    "probe.stdout", "probe.stderr", "runner.stderr",
)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def evidence_path(workspace):
    workspace = workspace.resolve(strict=True)
    assert workspace.is_dir()
    root = workspace / NAME
    assert not root.is_symlink(), "evidence_symlink"
    return root


def initialize(workspace):
    root = evidence_path(workspace)
    root.mkdir(mode=0o700)  # An existing directory is never reused.
    (root / "run-started.json").write_text(json.dumps({
        "status": "STARTED_NATIVE_PROOF_PENDING", "source_commit": SOURCE,
        "source_tree": TREE, "evidence_path": str(root),
        "github_run_id": os.environ.get("GITHUB_RUN_ID"),
        "github_sha": os.environ.get("GITHUB_SHA"),
        "github_job": os.environ.get("GITHUB_JOB"),
    }, indent=2, sort_keys=True) + "\n")
    print("T19_EVIDENCE_STARTED " + str(root), flush=True)
    return root


def seal(workspace, exit_code):
    root = evidence_path(workspace)
    assert root.is_dir(), "evidence_directory_missing"
    summary = {
        "status": "INCOMPLETE_NATIVE_PROOF", "source_commit": SOURCE,
        "source_tree": TREE, "original_step_exit_code": exit_code,
        "evidence_path": str(root),
    }
    try:
        for name in REQUIRED:
            path = root / name
            assert path.is_file() and not path.is_symlink(), "missing_proof:" + name
            if path.suffix == ".json":
                assert path.stat().st_size > 0, "empty_proof:" + name
        started = json.loads((root / "run-started.json").read_bytes())
        assert started["source_commit"] == SOURCE and started["source_tree"] == TREE
        assert started["evidence_path"] == str(root)
        receipt = json.loads((root / "verification.json").read_bytes())
        chrome = json.loads((root / "chrome-input.json").read_bytes())
        raw = json.loads((root / "dom/raw.json").read_bytes())
        command = json.loads((root / "probe-command.json").read_bytes())
        host = json.loads((root / "native-host.json").read_bytes())
        binding = handoff(Path(__file__).resolve().parent)
        assert receipt["source_commit"] == SOURCE and receipt["source_tree"] == TREE
        assert receipt["probe_sha256"] == binding["probe_sha256"]
        assert receipt["raw_receipt_sha256"] == digest(root / "dom/raw.json")
        assert receipt["archive_sha256"] == chrome["download"]["sha256"]
        assert receipt["binary_sha256"] == chrome["extracted"]["binary_sha256"]
        summary.update({
            "native_receipt_status": receipt["status"],
            "verification_sha256": digest(root / "verification.json"),
            "raw_receipt_sha256": digest(root / "dom/raw.json"),
            "probe_sha256": binding["probe_sha256"],
            "archive_sha256": receipt["archive_sha256"],
            "binary_sha256": receipt["binary_sha256"],
            "observed_browser_version": raw.get("browserVersion"),
            "observed_measured": raw.get("measured"),
        })
        assert exit_code == 0, "native_step_failed"
        assert receipt["status"] == "PASS_NATIVE_LINUX_COMMON_CHROME_OWNED_FIXTURE"
        validate(raw, chrome, command, host)
        assert digest(root / "dom/fixture.html") == raw["fixtureSha256"]
        cleanup = json.loads((root / "runtime-cleanup.json").read_bytes())
        assert cleanup["profile_remaining"] is False
        summary["status"] = "VERIFIED_NATIVE_PROOF_READY_FOR_UPLOAD"
    except Exception as error:
        summary["proof_error"] = type(error).__name__ + ": " + str(error)
    files = []
    try:
        for path in sorted(root.rglob("*")):
            assert not path.is_symlink(), "evidence_symlink"
            if path.is_file():
                assert path.suffix not in (".zip", ".exe"), "large_package_in_evidence"
                assert path.stat().st_size < 64 * 1024 * 1024, "oversized_evidence_file"
                assert path.name not in ("chrome", "chrome_crashpad_handler"), "binary_in_evidence"
                if path.name not in ("evidence-status.json", "SHA256SUMS"):
                    files.append(path)
        summary["evidence_file_count"] = len(files) + 2
    except Exception as error:
        summary["status"] = "INCOMPLETE_NATIVE_PROOF"
        summary["packaging_error"] = type(error).__name__ + ": " + str(error)
    status = root / "evidence-status.json"
    status.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
    inventory = root / "SHA256SUMS"
    inventory.write_text("".join(digest(p) + "  " + str(p.relative_to(root)) + "\n"
                                 for p in sorted(files + [status])))
    output = dict(summary, evidence_status_sha256=digest(status),
                  inventory_sha256=digest(inventory))
    print("T19_EVIDENCE_FINAL " + json.dumps(output, sort_keys=True), flush=True)
    return 0 if summary["status"] == "VERIFIED_NATIVE_PROOF_READY_FOR_UPLOAD" else 1


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", type=Path, required=True)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--initialize", action="store_true")
    group.add_argument("--exit-code", type=int)
    args = parser.parse_args()
    if args.initialize:
        initialize(args.workspace)
        return 0
    return seal(args.workspace, args.exit_code)


if __name__ == "__main__":
    sys.exit(main())
