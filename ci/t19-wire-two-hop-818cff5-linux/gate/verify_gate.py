"""Recompute original relay reservations and join independent HTTPS body witnesses."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path


def read(path):
    assert path.is_file() and not path.is_symlink() and path.stat().st_size <= 8 * 1024 * 1024
    return json.loads(path.read_bytes())


def body(root, name, expected_size, expected_hash):
    assert isinstance(name, str) and Path(name).name == name
    path = root / name
    assert path.is_file() and not path.is_symlink() and path.stat().st_size == expected_size <= 131073
    raw = path.read_bytes()
    assert hashlib.sha256(raw).hexdigest() == expected_hash
    return expected_hash, expected_size


def verify(gate_dir, receiver_dir):
    gate = read(gate_dir / "final-snapshot.json")
    receiver = read(receiver_dir / "final-snapshot.json")
    for snapshot in (gate, receiver):
        assert snapshot["listener_closed"] is True and snapshot["listener_alive"] is False
        assert snapshot["handler_errors"] == 0
    assert receiver["host"] == "127.0.0.1" and receiver["tls"] == "owned_CA_with_hostname_verification"
    assert receiver["tls_private_material_removed"] is True
    assert all(not (receiver_dir / "tls" / name).exists()
               for name in ("ca.key", "server.key", "server.csr", "ca.srl"))
    rows = gate["rows"]
    meter = gate["meter"]
    assert meter is not None and len(meter["events"]) == len(rows)
    assert gate["deadline"] == gate["started_at"] + gate["limits"]["seconds"]
    allowed = 0
    allowed_bytes = 0
    total_bytes = 0
    dispatched = Counter()
    admitted = Counter()
    rejected = []
    for ordinal, (row, event) in enumerate(zip(rows, meter["events"]), 1):
        assert row["incoming_ordinal"] == event["incoming_ordinal"] == ordinal
        assert row["reservation"] == event and row["body_bytes"] == event["request_bytes"]
        identity = body(gate_dir, row["body_file"], row["body_bytes"], row["body_sha256"])
        total_bytes += row["body_bytes"]
        if event["elapsed_seconds"] >= gate["limits"]["seconds"]:
            outcome = "deadline"
        elif allowed >= gate["limits"]["attempts"]:
            outcome = "attempt_limit"
        elif allowed_bytes + row["body_bytes"] > gate["limits"]["request_bytes"]:
            outcome = "byte_limit"
        else:
            outcome = "admitted"
            allowed += 1
            allowed_bytes += row["body_bytes"]
            admitted[identity] += 1
        assert event["outcome"] == outcome
        assert event["admitted_requests"] == allowed and event["admitted_bytes"] == allowed_bytes
        if outcome == "admitted":
            assert row["forward_invoked"] is True
            if row["forward_dispatch_started"]:
                assert 0 <= row["forward_dispatch_elapsed"] < gate["limits"]["seconds"]
                dispatched[identity] += 1
        else:
            assert row["forward_invoked"] is row["forward_dispatch_started"] is False
            assert row["forward_status"] is None
            assert row["returned_status"] == (408 if outcome == "deadline" else 409)
            rejected.append(ordinal)
        if row["returned_status"] == 200:
            assert row["finished_elapsed"] < gate["limits"]["seconds"]
    assert allowed <= gate["limits"]["attempts"] and allowed_bytes <= gate["limits"]["request_bytes"]
    assert meter["incoming_requests"] == len(rows) and meter["incoming_request_bytes"] == total_bytes
    assert meter["admitted_model_handler_requests"] == allowed
    assert meter["admitted_model_handler_bytes"] == allowed_bytes
    assert meter["denied_requests"] == len(rows) - allowed
    sink = Counter()
    for ordinal, row in enumerate(receiver["rows"], 1):
        assert row["receiver_ordinal"] == ordinal
        assert row["observed_at"] >= gate["started_at"]
        identity = body(receiver_dir, row["body_file"], row["body_bytes"], row["body_sha256"])
        assert not row.get("fixture_handler_failed", False)
        sink[identity] += 1
    assert not sink - dispatched and not dispatched - admitted
    assert receiver["received_requests"] == sum(sink.values())
    assert receiver["received_request_bytes"] == sum(size * count for (_, size), count in sink.items())
    assert gate["forward_invocations"] == sum(row["forward_invoked"] for row in rows)
    assert gate["dispatch_started"] == sum(dispatched.values())
    return {"status": "PASS_RECOMPUTED_TWO_HOP_RESERVATIONS_AND_HTTPS_WITNESSES",
            "incoming_requests": len(rows), "admitted_requests": allowed,
            "admitted_request_bytes": allowed_bytes, "forward_dispatch_started": sum(dispatched.values()),
            "independent_receiver_requests": sum(sink.values()),
            "independent_receiver_request_bytes": receiver["received_request_bytes"],
            "all_dispatched_bodies_observed": sink == dispatched, "denied_ordinals": rejected,
            "private_tls_keys_removed": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--gate", type=Path, required=True)
    parser.add_argument("--receiver", type=Path, required=True)
    options = parser.parse_args()
    print(json.dumps(verify(options.gate, options.receiver), indent=2, sort_keys=True))
