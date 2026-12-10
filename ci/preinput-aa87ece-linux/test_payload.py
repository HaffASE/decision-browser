"""Offline checks for the single before-input cancellation case."""
import argparse
from copy import deepcopy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


VALIDATE = load("validate_receipt")
FETCH = load("fetch_t17")


def fixture():
    proposal = {"run_id": "run-offline", "action_ordinal": 1, "proposal_id": "proposal-offline",
                "target": "e1", "expires_at": 100.0}
    proof = {"version": 1, "snapshot": 1, "operation": "click", "input_phase": "before_input",
             "input_completion": "not_dispatched", "proposal_binding": "sha256",
             "proposal_correlation": hashlib.sha256(proposal["proposal_id"].encode()).hexdigest(),
             "target_fingerprint": hashlib.sha256(proposal["target"].encode()).hexdigest(),
             "released_controls": "unknown", "cdp": "unknown", "origin_guard": "unknown",
             "effect_correlation": "unknown", "route_basis": "none",
             "failure_code": "cancelled", "failure_stage": "task_lifecycle"}
    return {"status": "PASS_CODEX_CALENDAR_FORM_DELIVERY_AND_CANCEL_BEFORE_INPUT",
            "source_commit": VALIDATE.SOURCE, "archive_sha256": VALIDATE.ARCHIVE_SHA,
            "registered_binary_sha256": VALIDATE.BINARY_SHA, "codex_version": "codex-cli 0.175.0",
            "host": {"system": "Linux", "machine": "x86_64", "ubuntu": "22.04"},
            "github_run_attempt": 1, "credential_present": False, "external_provider_calls": 0,
            "human_T16": "PENDING", "start_task_calls": 1, "cancel_task_calls": 1, "forms_received": 1,
            "startup_forms": 0, "model_turns_started": 0, "form_responses_sent": 0,
            "unexpected_app_server_requests": [], "owned_browser_and_profile_closed": True,
            "cancel_before_expiry": True, "physical_cdp_input_command_count": None,
            "input_evidence_scope": "product step counter and independent fixture event oracle",
            "run_id": proposal["run_id"], "proposal": proposal,
            "form_received_at": 10.0, "cancel_sent_at": 11.0,
            "original_presentation_reply": {"result": {"isError": True, "structuredContent": {"error": "cancelled"}}},
            "stale_presentation": {"error": "presentation_resolved"},
            "independent_fixture_oracle": {"observed": [], "success": False},
            "final_snapshot": {"pending_proposal": None, "result": {
                "run_id": proposal["run_id"], "terminal": "cancelled", "reason": "cancelled",
                "usage": {"steps": 0}, "artifact_ids": [], "timings": {"total": 1.0},
                "recovery": {"run_id": proposal["run_id"], "action_ordinal": 1, "dispatch": "not_dispatched",
                             "continuation_available": False, "proof": proof}}}}


def decline_fixture():
    receipt = fixture()
    receipt.update(status="PASS_NATIVE_CODEX_FIXTURE_SYNTHETIC_DECLINE_BEFORE_INPUT",
                   answer_source="AUTOMATED_NEGATIVE_CONTROL", paid_calls=0,
                   synthetic_decline_responses_sent=1, human_responses_sent=0, cancel_task_calls=0,
                   answer_before_expiry=True, answer_sent_at=11.0,
                   form_request={"id": 9, "method": "mcpServer/elicitation/request"},
                   synthetic_answer={"id": 9, "result": {"action": "decline"}})
    result = receipt["final_snapshot"]["result"]
    result["terminal"] = "blocked"
    result["reason"] = result["recovery"]["proof"]["failure_code"] = "admission_declined"
    receipt["original_presentation_reply"] = {"result": {"isError": False, "structuredContent": {"result": deepcopy(result)}}}
    return receipt


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, default=Path(os.environ.get("GITHUB_WORKSPACE", ".")))
    parser.add_argument("--zip", type=Path)
    parser.add_argument("--mac-receipt", type=Path)
    parser.add_argument("--mac-decline", type=Path)
    args = parser.parse_args()
    definitions = json.loads(subprocess.check_output(
        ["git", "show", f"{VALIDATE.SOURCE}:contracts/generated-tools.json"], cwd=args.source))

    class PayloadTests(unittest.TestCase):
        def test_single_cancel_shape_matches_all_four_proof_schemas(self):
            self.assertEqual(len(VALIDATE.validate_receipt(fixture(), definitions)), 4)

        def test_input_or_fixture_effect_is_rejected(self):
            for variant in ("step", "effect"):
                receipt = fixture()
                if variant == "step":
                    receipt["final_snapshot"]["result"]["usage"]["steps"] = 1
                else:
                    receipt["independent_fixture_oracle"]["observed"] = [{"name": "date"}]
                with self.subTest(variant=variant), self.assertRaises(AssertionError):
                    VALIDATE.validate_receipt(receipt, definitions)

        def test_other_run_or_source_is_rejected(self):
            for variant in ("run", "source"):
                receipt = fixture()
                if variant == "run":
                    receipt["final_snapshot"]["result"]["run_id"] = "another-run"
                else:
                    receipt["source_commit"] = "b" * 40
                with self.subTest(variant=variant), self.assertRaises(AssertionError):
                    VALIDATE.validate_receipt(receipt, definitions)

        def test_successful_original_presentation_or_late_cancel_is_rejected(self):
            for variant in ("reply", "time"):
                receipt = fixture()
                if variant == "reply":
                    receipt["original_presentation_reply"]["result"]["isError"] = False
                else:
                    receipt["cancel_sent_at"] = receipt["proposal"]["expires_at"]
                with self.subTest(variant=variant), self.assertRaises(AssertionError):
                    VALIDATE.validate_receipt(receipt, definitions)

        def test_unavailable_cleanup_or_form_response_is_rejected(self):
            for field, value in (("owned_browser_and_profile_closed", False), ("form_responses_sent", 1),
                                 ("credential_present", True), ("physical_cdp_input_command_count", 0)):
                receipt = fixture()
                receipt[field] = value
                with self.subTest(field=field), self.assertRaises(AssertionError):
                    VALIDATE.validate_receipt(receipt, definitions)

        def test_missing_unknown_or_unpublished_proof_fields_are_rejected(self):
            for variant in ("missing", "extra", "correlation", "guard"):
                receipt = fixture()
                proof = receipt["final_snapshot"]["result"]["recovery"]["proof"]
                if variant == "missing":
                    del proof["released_controls"]
                elif variant == "extra":
                    proof["unpublished"] = True
                elif variant == "correlation":
                    proof["proposal_correlation"] = "c" * 64
                else:
                    proof["origin_guard"] = "verified_at_reconciliation"
                with self.subTest(variant=variant), self.assertRaises((AssertionError, KeyError)):
                    VALIDATE.validate_receipt(receipt, definitions)

        def test_fetch_pins_match_official_t17_inputs(self):
            self.assertEqual(FETCH.RUN_ID, 48551865811)
            self.assertEqual(FETCH.ARTIFACT_ID, 16408782587)
            self.assertEqual(FETCH.ZIP_SHA, "421c71a748031c1ac0c04cce2dc8f67ae119da82307679f3b4d9eb06c7e3fef9")
            self.assertEqual(FETCH.SPECS["decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"][1], VALIDATE.ARCHIVE_SHA)

        def test_runner_calls_only_one_original_cancel_trial(self):
            source = (HERE / "run.sh").read_text()
            self.assertEqual(source.count('python -B "$driver/calendar-form-probe.py"'), 1)
            self.assertEqual(source.count('python -B "$driver/decline-probe.py"'), 1)
            self.assertLess(source.index('python -B "$driver/calendar-form-probe.py"'), source.index('python -B "$driver/decline-probe.py"'))
            self.assertNotIn("calendar-expiry-probe.py", source)
            self.assertNotIn("after-dispatch-probe.py", source)
            self.assertIn("refs/heads/codex/preinput-aa87ece-linux-keyless-20261210", source)

        def test_synthetic_decline_shape_matches_all_four_proof_schemas(self):
            self.assertEqual(len(VALIDATE.validate_decline(decline_fixture(), definitions)), 4)

        def test_decline_rejects_accept_content_another_id_and_human_source(self):
            for variant in ("accept", "content", "id", "human", "effect"):
                receipt = decline_fixture()
                if variant == "accept":
                    receipt["synthetic_answer"]["result"]["action"] = "accept"
                elif variant == "content":
                    receipt["synthetic_answer"]["result"]["content"] = {"reviewed": True}
                elif variant == "id":
                    receipt["synthetic_answer"]["id"] = 10
                elif variant == "human":
                    receipt["answer_source"] = "HUMAN"
                else:
                    receipt["independent_fixture_oracle"]["observed"] = [{"name": "date"}]
                with self.subTest(variant=variant), self.assertRaises(AssertionError):
                    VALIDATE.validate_decline(receipt, definitions)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(PayloadTests)
    if args.zip:
        class OriginalArchiveTests(unittest.TestCase):
            def test_original_archive_and_modified_copy(self):
                with tempfile.TemporaryDirectory() as temp:
                    selected = Path(temp) / "selected"
                    self.assertEqual(FETCH.extract_zip(args.zip, selected)["artifact_id"], 16408782587)
                    changed = Path(temp) / "changed.zip"
                    shutil.copyfile(args.zip, changed)
                    with changed.open("ab") as output:
                        output.write(b"changed")
                    with self.assertRaises(AssertionError):
                        FETCH.extract_zip(changed, Path(temp) / "rejected")
        suite.addTests(unittest.defaultTestLoader.loadTestsFromTestCase(OriginalArchiveTests))
    if args.mac_receipt:
        class NativeReferenceReplay(unittest.TestCase):
            def test_actual_mac_before_input_cancel_proof(self):
                receipt = json.loads(args.mac_receipt.read_bytes())
                receipt.update(archive_sha256=VALIDATE.ARCHIVE_SHA, registered_binary_sha256=VALIDATE.BINARY_SHA,
                               host={"system": "Linux", "machine": "x86_64", "ubuntu": "22.04"},
                               codex_version="codex-cli 0.175.0", github_run_attempt=1)
                self.assertEqual(len(VALIDATE.validate_receipt(receipt, definitions)), 4)
        suite.addTests(unittest.defaultTestLoader.loadTestsFromTestCase(NativeReferenceReplay))
    if args.mac_decline:
        class NativeDeclineReferenceReplay(unittest.TestCase):
            def test_actual_mac_before_input_synthetic_decline(self):
                receipt = json.loads(args.mac_decline.read_bytes())
                receipt.update(archive_sha256=VALIDATE.ARCHIVE_SHA, registered_binary_sha256=VALIDATE.BINARY_SHA,
                               host={"system": "Linux", "machine": "x86_64", "ubuntu": "22.04"},
                               codex_version="codex-cli 0.175.0", github_run_attempt=1)
                self.assertEqual(len(VALIDATE.validate_decline(receipt, definitions)), 4)
        suite.addTests(unittest.defaultTestLoader.loadTestsFromTestCase(NativeDeclineReferenceReplay))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    raise SystemExit(not result.wasSuccessful())


if __name__ == "__main__":
    main()
