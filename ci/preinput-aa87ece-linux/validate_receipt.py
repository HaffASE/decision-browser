"""Validate before-input cancellation and fixture-only synthetic decline."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess

SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
ARCHIVE_SHA = "9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005"
BINARY_SHA = "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf"


def validate_proof(proof, schema):
    assert isinstance(proof, dict) and schema["additionalProperties"] is False
    assert set(proof) == set(schema["required"]) == set(schema["properties"])
    for name, value in proof.items():
        field = schema["properties"][name]
        if "anyOf" in field:
            if value is None:
                assert any(option.get("type") == "null" for option in field["anyOf"])
                continue
            field, = [option for option in field["anyOf"] if option.get("type") != "null"]
        kind = field["type"]
        assert kind in ("string", "integer")
        assert (isinstance(value, str) if kind == "string" else type(value) is int), name
        if "const" in field:
            assert value == field["const"], name
        if "enum" in field:
            assert value in field["enum"], name
        if "pattern" in field:
            assert re.fullmatch(field["pattern"], value), name
        if "minimum" in field:
            assert value >= field["minimum"], name


def validate_receipt(receipt, definitions):
    assert receipt["status"] == "PASS_CODEX_CALENDAR_FORM_DELIVERY_AND_CANCEL_BEFORE_INPUT"
    assert receipt["source_commit"] == SOURCE
    assert receipt["archive_sha256"] == ARCHIVE_SHA and receipt["registered_binary_sha256"] == BINARY_SHA
    assert receipt["codex_version"] == "codex-cli 0.175.0"
    assert receipt["host"]["system"] == "Linux" and receipt["host"]["machine"] == "x86_64"
    assert receipt["host"]["ubuntu"] == "22.04" and receipt["github_run_attempt"] == 1
    assert receipt["credential_present"] is False and receipt["external_provider_calls"] == 0
    assert receipt["human_T16"] == "PENDING"
    assert receipt["start_task_calls"] == receipt["cancel_task_calls"] == receipt["forms_received"] == 1
    assert receipt["startup_forms"] == receipt["model_turns_started"] == receipt["form_responses_sent"] == 0
    assert receipt["unexpected_app_server_requests"] == []
    assert receipt["owned_browser_and_profile_closed"] and receipt["cancel_before_expiry"]
    assert receipt["physical_cdp_input_command_count"] is None
    assert receipt["input_evidence_scope"] == "product step counter and independent fixture event oracle"
    result = receipt["final_snapshot"]["result"]
    proposal = receipt["proposal"]
    recovery = result["recovery"]
    proof = recovery["proof"]
    assert result["run_id"] == proposal["run_id"] == recovery["run_id"] == receipt["run_id"]
    assert result["terminal"] == result["reason"] == "cancelled"
    assert result["usage"]["steps"] == 0 and result["artifact_ids"] == [] and "total" in result["timings"]
    assert receipt["final_snapshot"]["pending_proposal"] is None
    assert receipt["independent_fixture_oracle"]["observed"] == []
    assert receipt["independent_fixture_oracle"]["success"] is False
    assert recovery["dispatch"] == "not_dispatched" and recovery["continuation_available"] is False
    assert recovery["action_ordinal"] == proposal["action_ordinal"] == 1
    assert proof["version"] == proof["snapshot"] == 1 and proof["operation"] == "click"
    assert proof["input_phase"] == "before_input" and proof["input_completion"] == "not_dispatched"
    assert proof["proposal_binding"] == "sha256"
    assert proof["proposal_correlation"] == hashlib.sha256(proposal["proposal_id"].encode()).hexdigest()
    assert proof["target_fingerprint"] == hashlib.sha256(proposal["target"].encode()).hexdigest()
    assert proof["released_controls"] == proof["cdp"] == proof["origin_guard"] == proof["effect_correlation"] == "unknown"
    assert proof["route_basis"] == "none" and proof["failure_code"] == "cancelled" and proof["failure_stage"] == "task_lifecycle"
    assert receipt["form_received_at"] <= receipt["cancel_sent_at"] < proposal["expires_at"]
    assert receipt["original_presentation_reply"]["result"]["isError"] is True
    assert receipt["original_presentation_reply"]["result"]["structuredContent"] == {"error": "cancelled"}
    assert receipt["stale_presentation"] == {"error": "presentation_resolved"}
    schemas = {tool["name"]: tool["outputSchema"]["$defs"]["RecoveryProof"]
               for tool in definitions if "RecoveryProof" in tool["outputSchema"].get("$defs", {})}
    assert set(schemas) == {"start_task", "get_task", "cancel_task", "present_admission"}
    assert len({json.dumps(schema, sort_keys=True) for schema in schemas.values()}) == 1
    for schema in schemas.values():
        validate_proof(proof, schema)
    return schemas


def validate_decline(receipt, definitions):
    assert receipt["status"] == "PASS_NATIVE_CODEX_FIXTURE_SYNTHETIC_DECLINE_BEFORE_INPUT"
    assert receipt["source_commit"] == SOURCE
    assert receipt["archive_sha256"] == ARCHIVE_SHA and receipt["registered_binary_sha256"] == BINARY_SHA
    assert receipt["codex_version"] == "codex-cli 0.175.0"
    assert receipt["host"]["system"] == "Linux" and receipt["host"]["machine"] == "x86_64"
    assert receipt["host"]["ubuntu"] == "22.04" and receipt["github_run_attempt"] == 1
    assert receipt["credential_present"] is False and receipt["external_provider_calls"] == receipt["paid_calls"] == 0
    assert receipt["human_T16"] == "PENDING" and receipt["answer_source"] == "AUTOMATED_NEGATIVE_CONTROL"
    assert receipt["synthetic_decline_responses_sent"] == receipt["forms_received"] == receipt["start_task_calls"] == 1
    assert receipt["human_responses_sent"] == receipt["cancel_task_calls"] == receipt["startup_forms"] == receipt["model_turns_started"] == 0
    assert receipt["unexpected_app_server_requests"] == [] and receipt["owned_browser_and_profile_closed"]
    assert receipt["physical_cdp_input_command_count"] is None
    assert receipt["input_evidence_scope"] == "product step counter and independent fixture event oracle"
    result = receipt["final_snapshot"]["result"]
    proposal = receipt["proposal"]
    recovery = result["recovery"]
    proof = recovery["proof"]
    assert result["run_id"] == proposal["run_id"] == recovery["run_id"] == receipt["run_id"]
    assert result["terminal"] == "blocked" and result["reason"] == "admission_declined"
    assert result["usage"]["steps"] == 0 and result["artifact_ids"] == [] and "total" in result["timings"]
    assert receipt["final_snapshot"]["pending_proposal"] is None
    assert receipt["independent_fixture_oracle"]["observed"] == [] and receipt["independent_fixture_oracle"]["success"] is False
    assert recovery["action_ordinal"] == proposal["action_ordinal"] == 1
    assert recovery["dispatch"] == "not_dispatched" and recovery["continuation_available"] is False
    assert proof["version"] == proof["snapshot"] == 1 and proof["operation"] == "click"
    assert proof["input_phase"] == "before_input" and proof["input_completion"] == "not_dispatched"
    assert proof["proposal_binding"] == "sha256"
    assert proof["proposal_correlation"] == hashlib.sha256(proposal["proposal_id"].encode()).hexdigest()
    assert proof["target_fingerprint"] == hashlib.sha256(proposal["target"].encode()).hexdigest()
    assert proof["released_controls"] == proof["cdp"] == proof["origin_guard"] == proof["effect_correlation"] == "unknown"
    assert proof["route_basis"] == "none" and proof["failure_code"] == "admission_declined" and proof["failure_stage"] == "task_lifecycle"
    assert receipt["answer_before_expiry"] and receipt["answer_sent_at"] < proposal["expires_at"]
    request = receipt["form_request"]
    assert request["method"] == "mcpServer/elicitation/request"
    assert receipt["synthetic_answer"] == {"id": request["id"], "result": {"action": "decline"}}
    original = receipt["original_presentation_reply"]["result"]
    assert original["isError"] is False and original["structuredContent"]["result"]["reason"] == "admission_declined"
    assert original["structuredContent"]["result"]["run_id"] == receipt["run_id"]
    assert receipt["stale_presentation"] == {"error": "presentation_resolved"}
    schemas = {tool["name"]: tool["outputSchema"]["$defs"]["RecoveryProof"]
               for tool in definitions if "RecoveryProof" in tool["outputSchema"].get("$defs", {})}
    assert set(schemas) == {"start_task", "get_task", "cancel_task", "present_admission"}
    assert len({json.dumps(schema, sort_keys=True) for schema in schemas.values()}) == 1
    for schema in schemas.values():
        validate_proof(proof, schema)
    return schemas


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    args = parser.parse_args()
    definitions = json.loads(subprocess.check_output(["git", "show", f"{SOURCE}:contracts/generated-tools.json"], cwd=args.source))
    raw = (args.evidence / "cancel.json").read_bytes()
    receipt = json.loads(raw)
    schemas = validate_receipt(receipt, definitions)
    decline_raw = (args.evidence / "decline.json").read_bytes()
    decline = json.loads(decline_raw)
    assert validate_decline(decline, definitions) == schemas
    assert receipt["run_id"] != decline["run_id"]
    assert receipt["github_run_id"] == decline["github_run_id"] and receipt["github_sha"] == decline["github_sha"]
    codex = json.loads((args.evidence / "codex-input.json").read_text())
    assert codex["archive_sha256"] == "9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42"
    assert codex["release"] == "openai/codex@rust-v0.175.0"
    assert codex["binary_sha256"] == receipt["codex_binary_sha256"]
    assert decline["codex_binary_sha256"] == receipt["codex_binary_sha256"]
    inputs = json.loads((args.evidence / "t17-inputs.json").read_text())
    assert inputs["github_run_id"] == 48551865811 and inputs["artifact_id"] == 16408782587
    assert inputs["source_commit"] == SOURCE and inputs["source_tree"] == TREE
    assert inputs["official_zip_sha256"] == "421c71a748031c1ac0c04cce2dc8f67ae119da82307679f3b4d9eb06c7e3fef9"
    print(json.dumps({
        "status": "PASS_NATIVE_LINUX_INSTALLED_CODEX_PREINPUT_CONTROLS",
        "source_commit": SOURCE, "source_tree": TREE, "run_ids": [receipt["run_id"], decline["run_id"]],
        "codex_version": receipt["codex_version"], "host": receipt["host"],
        "github_run_id": receipt["github_run_id"], "github_sha": receipt["github_sha"], "github_run_attempt": 1,
        "proof_schemas_checked": sorted(schemas), "start_task_calls": 1, "cancel_task_calls": 1,
        "forms_received": 2, "human_responses_sent": 0, "synthetic_decline_responses_sent": 1, "input_steps": 0,
        "fixture_effects": 0, "physical_cdp_input_command_count": None,
        "input_evidence_scope": receipt["input_evidence_scope"], "human_T16": "PENDING",
        "external_provider_calls": 0, "paid_calls": 0, "model_turns_started": 0,
        "cancel_receipt_sha256": hashlib.sha256(raw).hexdigest(),
        "decline_receipt_sha256": hashlib.sha256(decline_raw).hexdigest(),
        "decline_answer_source": "AUTOMATED_NEGATIVE_CONTROL",
    }, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
