"""Validate the original three installed-Codex control outcomes and proof schemas."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess

SOURCE = "f936ae02488c2540cd3931f57ba6a176701bfa30"
TREE = "c5dbaafb63655e339c0dab0fecfec4a82d377547"
ARCHIVE_SHA = "48226d0211dc77eb5ba8f56d33a210128576e457def85a98a511d7077e0a9855"
BINARY_SHA = "056c1d258e62b3021da56f5fec37a4316bbdaf0387a0c4f59ce594fdc93bbf5f"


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


def validate(evidence, definitions):
    after = json.loads((evidence / "after-dispatch.json").read_text())
    expiry = json.loads((evidence / "expiry.json").read_text())
    assert after["status"] == "PASS_CODEX_CANCEL_AND_EXPIRY_AFTER_NATIVE_SUBMISSION"
    assert expiry["status"] == "PASS_CODEX_CALENDAR_EXPIRY_BEFORE_INPUT"
    assert [case["scenario"] for case in after["cases"]] == ["cancel", "deadline"]
    schemas = {tool["name"]: tool["outputSchema"]["$defs"]["RecoveryProof"]
               for tool in definitions if "RecoveryProof" in tool["outputSchema"].get("$defs", {})}
    assert set(schemas) == {"start_task", "get_task", "cancel_task", "present_admission"}
    assert len({json.dumps(schema, sort_keys=True) for schema in schemas.values()}) == 1
    rows = [*after["cases"], expiry]
    ids = []
    for parent in (after, expiry):
        assert parent["source_commit"] == SOURCE
        assert parent["archive_sha256"] == ARCHIVE_SHA and parent["registered_binary_sha256"] == BINARY_SHA
        assert parent["codex_version"] == "codex-cli 0.175.0"
        assert parent["external_provider_calls"] == 0 and parent["human_T16"] == "PENDING"
        assert parent["host"]["system"] == "Linux" and parent["host"]["machine"] == "x86_64"
        assert parent["github_run_attempt"] == 1
    assert after["codex_binary_sha256"] == expiry["codex_binary_sha256"]
    for row in rows:
        assert row["credential_present"] is False
        assert row["start_task_calls"] == 1 and row["model_turns_started"] == row["form_responses_sent"] == 0
        assert row["unexpected_app_server_requests"] == []
        result = row["final_snapshot"]["result"]
        recovery = result["recovery"]
        assert result["run_id"] == recovery["run_id"] == row["run_id"]
        assert recovery["continuation_available"] is False
        assert result["artifact_ids"] == []
        assert len(result["evidence"]) <= 32
        for schema in schemas.values():
            validate_proof(recovery["proof"], schema)
        ids.append(row["run_id"])
    assert len(set(ids)) == 3
    for row in after["cases"]:
        result = row["final_snapshot"]["result"]
        assert result["terminal"] == "outcome_unknown" and result["reason"] == "action_outcome_unknown"
        assert result["usage"]["steps"] == result["usage"]["calls"] == len(row["effect_events"]) == 1
        assert row["chrome_and_profile_closed"] and row["stable_after_response_release"]
        assert row["no_response_until_final_result"] and row["recovery_proof_contract_checked"]
    assert expiry["startup_forms"] == expiry["form_responses_sent"] == 0 and expiry["forms_received"] == 1
    assert expiry["owned_browser_and_profile_closed"] and expiry["recovery_proof_contract_checked"]
    assert expiry["final_snapshot"]["result"]["usage"]["steps"] == 0
    assert expiry["independent_fixture_oracle"]["observed"] == []
    assert expiry["stale_presentation"]["error"] == "presentation_resolved"
    before=json.loads((evidence/"before-cancel.json").read_text())
    assert before["status"]=="PASS_CODEX_CALENDAR_CANCEL_BEFORE_INPUT"
    assert before["source_commit"]==SOURCE and before["archive_sha256"]==ARCHIVE_SHA and before["registered_binary_sha256"]==BINARY_SHA
    assert before["codex_version"]=="codex-cli 0.175.0" and before["codex_binary_sha256"]==expiry["codex_binary_sha256"]
    assert before["external_provider_calls"]==0 and before["human_T16"]=="PENDING"
    assert before["host"]["system"]=="Linux" and before["host"]["machine"]=="x86_64" and before["host"]["ubuntu"]=="22.04"
    assert before["credential_present"] is False and before["start_task_calls"]==1 and before["model_turns_started"]==0
    assert before["forms_received"]==before["form_responses_sent"]==before["startup_forms"]==0
    assert before["unexpected_app_server_requests"]==[] and before["owned_browser_and_profile_closed"]
    assert before["independent_fixture_oracle"]["observed"]==[]
    assert before["tools_used"].count("start_task")==before["tools_used"].count("cancel_task")==1 and "present_admission" not in before["tools_used"]
    result=before["final_snapshot"]["result"];recovery=result["recovery"]
    assert result["terminal"]==result["reason"]=="cancelled" and result["usage"]["steps"]==0 and result["artifact_ids"]==[]
    assert result["run_id"]==recovery["run_id"]==before["run_id"] and recovery["continuation_available"] is False
    assert recovery["dispatch"]=="not_dispatched" and recovery["reconciliation"]=="not_attempted"
    for schema in schemas.values():validate_proof(recovery["proof"],schema)
    ids.append(before["run_id"]);assert len(set(ids))==4
    return {"status":"PASS_NATIVE_LINUX_INSTALLED_CODEX_FOUR_BOUNDARIES","source_commit":SOURCE,"source_tree":TREE,
            "run_ids":ids,"proof_schemas_checked":sorted(schemas),
            "cases":["cancel_after_dispatch","deadline_after_dispatch","calendar_expiry_before_input","calendar_cancel_before_input"],
            "archive_sha256":ARCHIVE_SHA,"registered_binary_sha256":BINARY_SHA,"external_provider_calls":0,"paid_calls":0,
            "model_turns_started":0,"human_T16":"PENDING","github_run_id":expiry["github_run_id"],"github_sha":expiry["github_sha"],"github_run_attempt":1}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    args = parser.parse_args()
    definitions = json.loads(subprocess.check_output(["git", "show", f"{SOURCE}:contracts/generated-tools.json"], cwd=args.source))
    print(json.dumps(validate(args.evidence, definitions), indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
