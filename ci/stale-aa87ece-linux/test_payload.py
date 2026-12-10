"""Offline checks for pending handoff and rejection of incomplete stale proof."""
from copy import deepcopy
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from validate_handoff import SOURCE, TREE, load_handoff
from validate_receipt import validate


def receipt():
    return {
        "status": "PASS_NATIVE_CODEX_STALE_FIXTURE_TARGET_REJECTED", "source_commit": SOURCE, "source_tree": TREE,
        "archive_sha256": "9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005",
        "registered_binary_sha256": "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf",
        "codex_version": "codex-cli 0.175.0",
        "github_run_attempt": 1, "credential_present": False, "external_provider_calls": 0, "paid_calls": 0,
        "human_T16": "PENDING", "consent_source": "AUTOMATED_FIXTURE_CONSENT", "model_turns_started": 0,
        "human_form_responses_sent": 0, "start_task_calls": 1, "physical_cdp_input_command_count": None,
        "owned_browser_and_profile_closed": True, "stale_confirmation_rejected": True, "fixture_oracle": {"effects": []},
        "run_id": "run-test", "final_snapshot": {"pending_proposal": None, "result": {
            "run_id": "run-test", "usage": {"steps": 0}, "artifact_ids": [], "timings": {"total": 1},
            "terminal": "blocked"}},
    }


class ReadinessTests(unittest.TestCase):
    def test_missing_native_handoff_refuses_execution(self):
        with tempfile.TemporaryDirectory() as temp:
            with self.assertRaisesRegex(ValueError, "stale_fixture_handoff_pending"):
                load_handoff(Path(temp))

    def test_bound_native_manifest_and_changed_bytes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            files = {}
            for name in ("stale-target-probe.py", "readonly-dom-observer.mjs", "app-server-installed-probe.py", "calendar-form-probe.py"):
                path = root / name
                path.write_text("# inert offline fixture\n")
                files[name] = hashlib.sha256(path.read_bytes()).hexdigest()
            manifest = {"format": 1, "status": "NATIVE_FIXTURE_HANDOFF_VERIFIED", "source_commit": SOURCE,
                        "source_tree": TREE, "human_T16": "PENDING", "paid_calls": 0, "files": files,
                        "native_reference": {"source_commit": SOURCE, "receipt_sha256": "a" * 64,
                                             "run_id": "run-offline", "passed": True}}
            (root / "stale-handoff.json").write_text(json.dumps(manifest))
            self.assertEqual(load_handoff(root)["files"], files)
            (root / "stale-target-probe.py").write_text("changed\n")
            with self.assertRaises(AssertionError):
                load_handoff(root)

    def test_path_escape_and_unverified_reference_are_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            files = {}
            for name in ("stale-target-probe.py", "readonly-dom-observer.mjs", "app-server-installed-probe.py", "calendar-form-probe.py"):
                path = root / name
                path.write_text("# inert offline fixture\n")
                files[name] = hashlib.sha256(path.read_bytes()).hexdigest()
            manifest = {"format": 1, "status": "NATIVE_FIXTURE_HANDOFF_VERIFIED", "source_commit": SOURCE,
                        "source_tree": TREE, "human_T16": "PENDING", "paid_calls": 0,
                        "files": files,
                        "native_reference": {"source_commit": SOURCE, "receipt_sha256": "a" * 64,
                                             "run_id": "run-offline", "passed": True}}
            for mutation in ("path", "reference"):
                candidate = deepcopy(manifest)
                if mutation == "path":
                    candidate["files"]["../foreign.py"] = "a" * 64
                else:
                    candidate["native_reference"]["passed"] = False
                (root / "stale-handoff.json").write_text(json.dumps(candidate))
                with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                    load_handoff(root)

    def test_receipt_delegates_native_semantics(self):
        calls = []
        semantics = {"validate_receipt":lambda value: calls.append(value["run_id"])}
        validate(receipt(), {"native_reference": {"passed": True}}, semantics, {"system":"Linux","machine":"x86_64","ubuntu":"22.04","github_run_attempt":1})
        self.assertEqual(calls, ["run-test"])

    def test_steps_effects_new_run_or_unclosed_browser_rejected(self):
        for variant in ("steps", "effects", "run", "cleanup", "identity", "acceptance"):
            value = receipt()
            if variant == "steps":
                value["final_snapshot"]["result"]["usage"]["steps"] = 1
            elif variant == "effects":
                value["fixture_oracle"]["effects"] = [{"name": "date"}]
            elif variant == "run":
                value["final_snapshot"]["result"]["run_id"] = "different-run"
            elif variant == "cleanup":
                value["owned_browser_and_profile_closed"] = False
            elif variant == "identity":
                value["stale_confirmation_rejected"] = False
            else:
                value["human_T16"] = "PASS"
            with self.subTest(variant=variant), self.assertRaises(AssertionError):
                validate(value, {"native_reference": {"passed": True}}, {"validate_receipt":lambda _: None}, {"system":"Linux","machine":"x86_64","ubuntu":"22.04","github_run_attempt":1})

    def test_run_gate_precedes_download_and_single_probe_is_planned(self):
        source = (HERE / "run.sh").read_text()
        self.assertLess(source.index("validate_handoff.py"), source.index("codex_url="))
        self.assertEqual(source.count('python -B "$driver/stale-target-probe.py"'), 1)
        self.assertNotIn("decline-probe.py", source)
        self.assertNotIn("calendar-expiry-probe.py", source)
        self.assertIn("refs/heads/codex/stale-aa87ece-linux-keyless-20261210", source)

    def test_chrome_socket_path_uses_the_short_owned_root(self):
        installed = (HERE / "app-server-installed-probe.py").read_text()
        runner = (HERE / "run.sh").read_text()
        self.assertIn('prefix="i-", dir=SCRATCH', installed)
        self.assertIn('env["TMPDIR"] = str(root / "t")', installed)
        self.assertIn('mktemp -d /tmp/ds.XXXXXX', runner)
        longest = "/tmp/ds.ABCDEF/i-xxxxxxxx/t/.org.chromium.Chromium.xxxxxx/SingletonSocket"
        self.assertLess(len(longest.encode()), 108)
        self.assertIn('> "$evidence/probe.stdout"', runner)
        self.assertNotIn('> "$evidence/stale.json"', runner)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--native-reference", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReadinessTests)
    if args.native_reference:
        original = json.loads(args.native_reference.read_bytes())
        semantics = runpy.run_path(str(HERE / "stale-target-probe.py"))
        host = {"system":"Linux", "machine":"x86_64", "ubuntu":"22.04", "github_run_attempt":1}
        # This offline replay retains all observed semantic fields; only product
        # archive/native host provenance is normalized to exercise Linux wrapping.
        original["archive_sha256"] = "9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005"
        original["registered_binary_sha256"] = "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf"

        class ActualContractTests(unittest.TestCase):
            def test_actual_native_stale_contract(self):
                validate(original, {"native_reference":{"passed":True}}, semantics, host)

            def test_uncorrelated_identity_change_is_rejected(self):
                value = deepcopy(original)
                value["dom_observer_after"]["backend_node_id"] = value["dom_observer_before"]["backend_node_id"]
                with self.assertRaises(AssertionError):
                    validate(value, {"native_reference":{"passed":True}}, semantics, host)

            def test_second_grant_is_rejected(self):
                value = deepcopy(original)
                value["fixture_consent_responses"] = 2
                with self.assertRaises(AssertionError):
                    validate(value, {"native_reference":{"passed":True}}, semantics, host)

            def test_input_observer_command_is_rejected(self):
                value = deepcopy(original)
                value["dom_observer_after"]["commands"].append("Input.dispatchMouseEvent")
                with self.assertRaises(AssertionError):
                    validate(value, {"native_reference":{"passed":True}}, semantics, host)

            def test_grant_before_observed_mutation_is_rejected(self):
                value = deepcopy(original)
                value["grant_sent_at"] = value["dom_observer_before"]["observed_at"] - 1
                with self.assertRaises(AssertionError):
                    validate(value, {"native_reference":{"passed":True}}, semantics, host)

        suite.addTests(unittest.defaultTestLoader.loadTestsFromTestCase(ActualContractTests))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    raise SystemExit(not result.wasSuccessful())


if __name__ == "__main__":
    main()
