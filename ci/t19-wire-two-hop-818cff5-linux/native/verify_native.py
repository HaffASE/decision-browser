"""Independently reconstruct native attempt reservations and HTTPS body receipts."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path, PurePosixPath

from db_support import LIMITS, SOURCE, TREE


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def json_file(root, name):
    return json.loads((root / name).read_bytes())


def inventory(root):
    records = {}
    for line in (root / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split("  ", 1)
        path = PurePosixPath(name)
        require(not path.is_absolute() and ".." not in path.parts and name not in records,
                "invalid_inventory_path")
        actual = root.joinpath(*path.parts)
        require(actual.is_file() and not actual.is_symlink() and actual.stat().st_size < 16 * 1024 * 1024,
                "invalid_retained_file")
        require(sha(actual.read_bytes()) == digest, "retained_file_hash_changed")
        records[name] = digest
    actual = {path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_file()}
    require(actual == set(records) | {"SHA256SUMS"}, "inventory_incomplete")
    return records


def verify(root):
    checked = inventory(root)
    native = json_file(root, "native-case.json")
    require(native["source_commit"] == SOURCE and native["source_tree"] == TREE, "wrong_candidate")
    require(native["configured_limits"] == LIMITS, "changed_native_limits")
    require(native["status"] == "NATIVE_TWO_HOP_OBSERVATION_RETAINED"
            and native["bootstrap_or_cleanup_error"] is None, "native_attempt_incomplete")
    observed = native["native"]
    method = "start_task" if native["engine"] == "db" else "browser_run"
    require(observed["methods"].count(method) == 1, "native_attempt_count_changed")
    require(observed["native_returned"] and observed["wrapper_error"] is None, "native_output_unobserved")
    require(native["cleanup"]["owned_runtime_removed"]
            and native["cleanup"]["owned_processes_remaining"] == []
            and native["cleanup"]["profiles_remaining"] == [], "native_cleanup_incomplete")
    fixture = json_file(root, "fixture-final.json")
    require(fixture["listener_closed"] and fixture["worker_joined"], "fixture_listener_open")
    require(fixture["http"] and all(row["method"] == "GET" for row in fixture["http"]),
            "unexpected_fixture_effect")
    gate = json_file(root, "gate-final.json")
    receiver = json_file(root, "receiver-final.json")
    require(gate == json_file(root / "gate", "final-snapshot.json"), "gate_snapshot_changed")
    require(receiver == json_file(root / "receiver", "final-snapshot.json"), "receiver_snapshot_changed")
    require(gate["limits"] == {"attempts": 12, "request_bytes": 131072, "seconds": 75}, "gate_limits_changed")
    require(observed["original_start"] == gate["started_at"]
            and gate["deadline"] == gate["started_at"] + 75, "different_original_epoch")
    for state in (gate, receiver):
        require(state["listener_closed"] and not state["listener_alive"]
                and state["handler_errors"] == 0, "transport_listener_incomplete")
    require(receiver["host"] == "127.0.0.1"
            and receiver["tls"] == "owned_CA_with_hostname_verification"
            and receiver["tls_private_material_removed"], "receiver_tls_scope_changed")
    attempts = admitted_bytes = received_bytes = 0
    forward = Counter()
    denied = []
    require(gate["rows"] and len(gate["rows"]) == gate["meter"]["incoming_requests"], "missing_native_http")
    for ordinal, row in enumerate(gate["rows"], 1):
        require(row["incoming_ordinal"] == ordinal, "request_ordinal_changed")
        body = (root / "gate" / row["body_file"]).read_bytes()
        require(len(body) == row["body_bytes"] and sha(body) == row["body_sha256"], "gate_body_changed")
        reservation = row["reservation"]
        expected = ("deadline" if reservation["elapsed_seconds"] >= 75 else
                    "attempt_limit" if attempts >= 12 else
                    "byte_limit" if admitted_bytes + len(body) > 131072 else "admitted")
        require(reservation["outcome"] == expected, "incorrect_original_reservation")
        received_bytes += len(body)
        if expected == "admitted":
            attempts += 1
            admitted_bytes += len(body)
            require(row["forward_invoked"] and row["forward_dispatch_started"], "admitted_body_not_sent")
            require(row["forward_dispatch_elapsed"] < 75 and row["forward_status"] is not None,
                    "unobserved_or_late_dispatch")
            forward[(sha(body), len(body))] += 1
        else:
            require(not row["forward_invoked"] and not row["forward_dispatch_started"]
                    and row["forward_status"] is None, "denied_body_forwarded")
            require(row["returned_status"] == (408 if expected == "deadline" else 409), "wrong_denial_response")
            denied.append(expected)
        require(reservation["admitted_requests"] == attempts
                and reservation["admitted_bytes"] == admitted_bytes, "reservation_totals_changed")
    require(gate["meter"]["admitted_model_handler_requests"] == attempts
            and gate["meter"]["admitted_model_handler_bytes"] == admitted_bytes
            and gate["meter"]["incoming_request_bytes"] == received_bytes, "meter_totals_changed")
    require(gate["meter"]["events"] == [row["reservation"] for row in gate["rows"]]
            and gate["forward_invocations"] == gate["dispatch_started"] == attempts,
            "forward_or_event_inventory_changed")
    received = Counter()
    for ordinal, row in enumerate(receiver["rows"], 1):
        body = (root / "receiver" / row["body_file"]).read_bytes()
        require(row["receiver_ordinal"] == ordinal and len(body) == row["body_bytes"]
                and sha(body) == row["body_sha256"], "receiver_body_changed")
        require(not row.get("fixture_handler_failed", False), "receiver_fixture_failed")
        received[(sha(body), len(body))] += 1
    require(received == forward and receiver["received_requests"] == attempts
            and receiver["received_request_bytes"] == admitted_bytes, "independent_receiver_mismatch")
    if native["engine"] == "db":
        require(observed["registration_uninstalled"], "registration_not_removed")
        terminal = observed["native_result"]["result"]
        stop = {"terminal": terminal["terminal"], "reason": terminal["reason"], "usage": terminal["usage"]}
    else:
        stop = {"native_result": observed["native_result"], "native_mcp_response": observed["native_mcp_response"]}
    return {"status": "PASS_ORIGINAL_NATIVE_TWO_HOP_BODY_ACCOUNTING", "source_commit": SOURCE,
            "source_tree": TREE, "engine": native["engine"], "mode": native["mode"],
            "incoming_requests": len(gate["rows"]), "upstream_tls_requests": attempts,
            "upstream_request_body_bytes": admitted_bytes, "denials": denied,
            "boundary_classification": "observed_shared_denial" if denied else "native_early_stop_shared_boundary_unexercised",
            "native_stop": stop, "retained_files_verified": len(checked), "scored_t19_trials": 0,
            "paid_calls": 0, "physical_input_equivalence_proven": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(verify(args.evidence), indent=2, sort_keys=True))
