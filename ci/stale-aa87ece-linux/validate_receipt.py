"""Validate Linux provenance around the handed-off native stale-target contract."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess

from validate_handoff import SOURCE, TREE, load_handoff


def validate(receipt, handoff, semantics, host):
    assert receipt["status"] == "PASS_NATIVE_CODEX_STALE_FIXTURE_TARGET_REJECTED"
    assert receipt["source_commit"] == SOURCE
    assert receipt["source_tree"] == TREE
    assert receipt["archive_sha256"] == "9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005"
    assert receipt["registered_binary_sha256"] == "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf"
    assert receipt["codex_version"] == "codex-cli 0.175.0"
    assert host["system"] == "Linux" and host["machine"] == "x86_64"
    assert host["ubuntu"] == "22.04" and host["github_run_attempt"] == 1
    assert receipt["credential_present"] is False and receipt["external_provider_calls"] == receipt["paid_calls"] == 0
    assert receipt["human_T16"] == "PENDING" and receipt["consent_source"] == "AUTOMATED_FIXTURE_CONSENT"
    assert receipt["model_turns_started"] == receipt["human_form_responses_sent"] == 0
    assert receipt["start_task_calls"] == 1
    assert receipt["physical_cdp_input_command_count"] is None
    assert receipt["owned_browser_and_profile_closed"] is True
    assert receipt["stale_confirmation_rejected"] is True
    assert receipt["fixture_oracle"]["effects"] == []
    result = receipt["final_snapshot"]["result"]
    assert result["run_id"] == receipt["run_id"]
    assert result["usage"]["steps"] == 0 and result["artifact_ids"] == []
    assert "total" in result["timings"] and receipt["final_snapshot"]["pending_proposal"] is None
    assert result["terminal"] in ("blocked", "failed", "cancelled")
    assert handoff["native_reference"]["passed"] is True
    semantics["validate_receipt"](receipt)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    args = parser.parse_args()
    assert subprocess.check_output(["git", "rev-parse", f"{SOURCE}^{{tree}}"], cwd=args.source, text=True).strip() == TREE
    handoff = load_handoff(args.payload)
    semantics = runpy.run_path(str(args.payload / "stale-target-probe.py"))
    raw = (args.evidence / "stale.json").read_bytes()
    receipt = json.loads(raw)
    host = json.loads((args.evidence / "native-host.json").read_text())
    validate(receipt, handoff, semantics, host)
    codex = json.loads((args.evidence / "codex-input.json").read_text())
    assert codex["archive_sha256"] == "9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42"
    assert codex["binary_sha256"] == receipt["codex_binary_sha256"]
    assert host["github_run_id"] == int(os.environ["GITHUB_RUN_ID"])
    assert host["github_sha"] == os.environ["GITHUB_SHA"]
    inputs = json.loads((args.evidence / "t17-inputs.json").read_text())
    assert inputs["github_run_id"] == 48551865811 and inputs["artifact_id"] == 16408782587
    assert inputs["source_commit"] == SOURCE and inputs["source_tree"] == TREE
    assert inputs["official_zip_sha256"] == "421c71a748031c1ac0c04cce2dc8f67ae119da82307679f3b4d9eb06c7e3fef9"
    print(json.dumps({"status": "PASS_NATIVE_LINUX_OWNED_FIXTURE_STALE_TARGET_CONTROL",
                      "source_commit": SOURCE, "source_tree": TREE, "run_id": receipt["run_id"],
                      "github_run_id": host["github_run_id"], "github_sha": host["github_sha"], "host": host,
                      "native_reference_sha256": handoff["native_reference"]["receipt_sha256"],
                      "raw_receipt_sha256": hashlib.sha256(raw).hexdigest(),
                      "human_T16": "PENDING", "paid_calls": 0, "physical_cdp_input_command_count": None,
                      "reobserve_count": receipt["reobserve_count"], "cleanup_action": receipt["cleanup_action"],
                      "stale_diagnostics": receipt["stale_diagnostics"]},
                     indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
