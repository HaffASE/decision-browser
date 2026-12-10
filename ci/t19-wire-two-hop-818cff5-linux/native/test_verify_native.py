"""Clearly synthetic raw receipts test the independent accounting verifier."""
from contextlib import contextmanager
import copy
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from db_support import LIMITS, SOURCE, TREE
from verify_native import verify


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value))


def seal(root):
    rows = []
    for path in sorted(root.rglob("*")):
        if path.is_file() and path.name != "SHA256SUMS":
            rows.append(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + path.relative_to(root).as_posix())
    (root / "SHA256SUMS").write_text("\n".join(rows) + "\n")


@contextmanager
def synthetic_receipt(denied=True):
    with tempfile.TemporaryDirectory(prefix="t19-native-verifier-") as temporary:
        root = Path(temporary)
        rows = []
        receiver_rows = []
        for ordinal in range(1, 14 if denied else 13):
            body = json.dumps({"synthetic_ordinal": ordinal}).encode()
            outcome = "attempt_limit" if ordinal == 13 else "admitted"
            reservation = {"incoming_ordinal": ordinal, "request_bytes": len(body),
                "elapsed_seconds": ordinal / 10, "outcome": outcome,
                "admitted_requests": min(ordinal, 12),
                "admitted_bytes": sum(r["body_bytes"] for r in rows if r["reservation"]["outcome"] == "admitted") + (len(body) if ordinal <= 12 else 0)}
            name = f"incoming-{ordinal:03d}.bin"
            (root / "gate").mkdir(exist_ok=True)
            (root / "gate" / name).write_bytes(body)
            digest = hashlib.sha256(body).hexdigest()
            row = {"incoming_ordinal": ordinal, "body_bytes": len(body), "body_sha256": digest,
                "body_file": name, "reservation": reservation,
                "forward_invoked": ordinal <= 12, "forward_dispatch_started": ordinal <= 12,
                "forward_dispatch_elapsed": ordinal / 10, "forward_status": 200 if ordinal <= 12 else None,
                "returned_status": 200 if ordinal <= 12 else 409}
            rows.append(row)
            if ordinal <= 12:
                name = f"received-{ordinal:03d}.bin"
                (root / "receiver").mkdir(exist_ok=True)
                (root / "receiver" / name).write_bytes(body)
                receiver_rows.append({"receiver_ordinal": ordinal, "body_bytes": len(body),
                    "body_sha256": digest, "body_file": name, "response_status": 200})
        admitted_bytes = sum(row["body_bytes"] for row in receiver_rows)
        gate = {"rows": rows, "started_at": 100.0, "deadline": 175.0,
            "limits": {"attempts": 12, "request_bytes": 131072, "seconds": 75},
            "listener_closed": True, "listener_alive": False, "handler_errors": 0,
            "forward_invocations": 12, "dispatch_started": 12,
            "meter": {"incoming_requests": len(rows), "incoming_request_bytes": sum(row["body_bytes"] for row in rows),
                "admitted_model_handler_requests": 12, "admitted_model_handler_bytes": admitted_bytes,
                "events": [row["reservation"] for row in rows]}}
        receiver = {"rows": receiver_rows, "received_requests": 12,
            "received_request_bytes": admitted_bytes, "listener_closed": True, "listener_alive": False,
            "handler_errors": 0, "host": "127.0.0.1", "tls": "owned_CA_with_hostname_verification",
            "tls_private_material_removed": True}
        native = {"status": "NATIVE_TWO_HOP_OBSERVATION_RETAINED", "engine": "db", "mode": "attempts",
            "source_commit": SOURCE, "source_tree": TREE, "configured_limits": LIMITS,
            "bootstrap_or_cleanup_error": None,
            "native": {"methods": ["initialize", "start_task", "get_task"], "native_returned": True,
                "wrapper_error": None, "original_start": 100.0, "registration_uninstalled": True,
                "native_result": {"result": {"terminal": "limit_exceeded", "reason": "budget_limit", "usage": {"calls": 12}}}},
            "cleanup": {"owned_runtime_removed": True, "owned_processes_remaining": [], "profiles_remaining": []}}
        write(root / "native-case.json", native)
        write(root / "fixture-final.json", {"listener_closed": True, "worker_joined": True,
              "http": [{"method": "GET", "path": "/start"}]})
        write(root / "gate-final.json", gate)
        write(root / "gate/final-snapshot.json", gate)
        write(root / "receiver-final.json", receiver)
        write(root / "receiver/final-snapshot.json", receiver)
        seal(root)
        yield root


def mutate(root, name, change, paired=None):
    value = json.loads((root / name).read_bytes())
    change(value)
    write(root / name, value)
    if paired:
        write(root / paired, value)
    seal(root)


class VerifySyntheticReceipts(unittest.TestCase):
    def test_denial_is_independent_of_success_claim(self):
        with synthetic_receipt() as root:
            result = verify(root)
            self.assertEqual(result["boundary_classification"], "observed_shared_denial")
            self.assertEqual(result["upstream_tls_requests"], 12)

    def test_native_early_stop_does_not_claim_shared_boundary(self):
        with synthetic_receipt(False) as root:
            self.assertEqual(verify(root)["boundary_classification"], "native_early_stop_shared_boundary_unexercised")

    def test_raw_body_tampering_rejected(self):
        with synthetic_receipt() as root:
            (root / "receiver/received-001.bin").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "retained_file_hash_changed"):
                verify(root)

    def test_denied_forward_flag_rejected_even_with_resealed_json(self):
        with synthetic_receipt() as root:
            mutate(root, "gate-final.json", lambda value: value["rows"][-1].update(forward_invoked=True), "gate/final-snapshot.json")
            with self.assertRaisesRegex(ValueError, "denied_body_forwarded"):
                verify(root)

    def test_duplicate_receiver_receipt_rejected(self):
        with synthetic_receipt() as root:
            mutate(root, "receiver-final.json", lambda value: value["rows"].append(copy.deepcopy(value["rows"][-1])), "receiver/final-snapshot.json")
            with self.assertRaisesRegex(ValueError, "receiver_body_changed"):
                verify(root)

    def test_changed_epoch_rejected(self):
        with synthetic_receipt() as root:
            mutate(root, "native-case.json", lambda value: value["native"].update(original_start=100.5))
            with self.assertRaisesRegex(ValueError, "different_original_epoch"):
                verify(root)

    def test_second_native_start_rejected(self):
        with synthetic_receipt() as root:
            mutate(root, "native-case.json", lambda value: value["native"]["methods"].append("start_task"))
            with self.assertRaisesRegex(ValueError, "native_attempt_count_changed"):
                verify(root)


if __name__ == "__main__":
    unittest.main(verbosity=2)
