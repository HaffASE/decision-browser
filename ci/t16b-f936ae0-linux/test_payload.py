"""Offline checks for exact archive selection and receipt/proof rejection."""
import argparse
from copy import deepcopy
import hashlib
import importlib.util
import json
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


FETCH = load("fetch_t17")
VALIDATOR = load("validate_receipts")
INPUTS = None


class PayloadTests(unittest.TestCase):
    def test_exact_original_t17_zip_selects_only_both_pinned_archives(self):
        if INPUTS is None:
            self.skipTest("original ZIP path required")
        with tempfile.TemporaryDirectory() as temp:
            receipt = FETCH.extract_zip(INPUTS, Path(temp) / "selected")
            self.assertEqual(receipt["github_run_id"], 48878540252)
            self.assertEqual(receipt["artifact_id"], 16572381046)
            self.assertEqual(set(receipt["selected_archives"]), set(FETCH.SPECS))
            self.assertEqual(receipt["source_commit"], VALIDATOR.SOURCE)
            self.assertFalse(receipt["authorization_or_redirect_data_saved"])

    def test_modified_zip_is_rejected_before_output_creation(self):
        if INPUTS is None:
            self.skipTest("original ZIP path required")
        with tempfile.TemporaryDirectory() as temp:
            archive = Path(temp) / "changed.zip"
            shutil.copyfile(INPUTS, archive)
            with archive.open("ab") as output:
                output.write(b"changed")
            target = Path(temp) / "selected"
            with self.assertRaises(AssertionError):
                FETCH.extract_zip(archive, target)
            self.assertFalse(target.exists())

    def test_redirect_host_and_scheme_are_bounded(self):
        for value in ("http://productionresults1.blob.core.windows.net/path", "https://api.github.com/path",
                      "https://user:secret@productionresults1.blob.core.windows.net/path",
                      "https://productionresults1.blob.core.windows.net:8443/path"):
            with self.subTest(value=value), self.assertRaises(AssertionError):
                FETCH.validate_redirect(value)
        self.assertEqual(FETCH.validate_redirect("https://productionresults1.blob.core.windows.net/path?opaque=1"),
                         "https://productionresults1.blob.core.windows.net/path?opaque=1")

    def test_shell_and_python_interfaces_are_inert_on_import(self):
        self.assertEqual(FETCH.RUN_ID, 48878540252)
        self.assertEqual(FETCH.ARTIFACT_ID, 16572381046)
        self.assertEqual(FETCH.ZIP_SHA, "0cc4e36cd55dd54d55c89dc694dc640c23987b2a203c921d38effe2383dad252")
        self.assertEqual(VALIDATOR.SOURCE, "f936ae02488c2540cd3931f57ba6a176701bfa30")
        shell = (HERE / "run.sh").read_text()
        self.assertIn("refs/heads/codex/t16b-f936ae0-ubuntu-20261212", shell)
        self.assertIn('test "$after_status" -eq 0', shell)
        self.assertIn('test "$expiry_status" -eq 0', shell)
        self.assertIn('test "$cancel_status" -eq 0', shell)
        self.assertIn('test "$validation_status" -eq 0', shell)
        self.assertIn('> "$evidence/after-dispatch.json" 2> "$evidence/after-dispatch.stderr"', shell)
        self.assertIn('> "$evidence/expiry.json" 2> "$evidence/expiry.stderr"', shell)


def main():
    global INPUTS
    parser = argparse.ArgumentParser()
    parser.add_argument("--zip", type=Path)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--mac-receipts", type=Path)
    args = parser.parse_args()
    INPUTS = args.zip
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(PayloadTests)
    if args.source and args.mac_receipts:
        definitions = json.loads(subprocess.check_output(
            ["git", "show", f"{VALIDATOR.SOURCE}:contracts/generated-tools.json"], cwd=args.source))
        source = args.mac_receipts
        after = json.loads((source / "after-dispatch-verification.json").read_text())
        expiry = json.loads((source / "calendar-expiry-verification.json").read_text())
        # Only host/provenance metadata is normalized for an offline validator replay.
        for receipt in (after, expiry):
            receipt.update(source_commit=VALIDATOR.SOURCE, archive_sha256=VALIDATOR.ARCHIVE_SHA,
                           registered_binary_sha256=VALIDATOR.BINARY_SHA,
                           host={"system": "Linux", "machine": "x86_64"},
                           github_run_id=1, github_run_attempt=1, github_sha="a" * 40)

        class ReceiptReplayTests(unittest.TestCase):
            def check(self, left, right):
                with tempfile.TemporaryDirectory() as temp:
                    output = Path(temp)
                    for name, value in (("after-dispatch.json", left), ("expiry.json", right),
                                        ("codex-input.json", {}), ("t17-inputs.json", {})):
                        (output / name).write_text(json.dumps(value))
                    return VALIDATOR.validate(output, definitions)

            def test_original_proof_shapes_validate_on_all_four_schemas(self):
                result = self.check(after, expiry)
                self.assertEqual(len(result["run_ids"]), 3)
                self.assertEqual(len(result["proof_schemas_checked"]), 4)

            def test_wrong_source_and_reused_run_are_rejected(self):
                for mutation in ("source", "run"):
                    left, right = deepcopy(after), deepcopy(expiry)
                    if mutation == "source":
                        right["source_commit"] = "b" * 40
                    else:
                        repeated = left["cases"][0]["run_id"]
                        right["run_id"] = right["final_snapshot"]["result"]["run_id"] = repeated
                        right["final_snapshot"]["result"]["recovery"]["run_id"] = repeated
                    with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                        self.check(left, right)

            def test_unknown_or_missing_proof_fields_are_rejected(self):
                for mutation in ("field", "digest", "missing"):
                    left = deepcopy(after)
                    proof = left["cases"][0]["final_snapshot"]["result"]["recovery"]["proof"]
                    if mutation == "field":
                        proof["unpublished"] = True
                    elif mutation == "digest":
                        proof["target_fingerprint"] = "raw target"
                    else:
                        del proof["released_controls"]
                    with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                        self.check(left, expiry)

            def test_extra_effect_or_present_credential_is_rejected(self):
                for mutation in ("effect", "credential"):
                    left = deepcopy(after)
                    row = left["cases"][0]
                    if mutation == "effect":
                        row["effect_events"].append(deepcopy(row["effect_events"][0]))
                    else:
                        row["credential_present"] = True
                    with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                        self.check(left, expiry)

        suite.addTests(unittest.defaultTestLoader.loadTestsFromTestCase(ReceiptReplayTests))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    raise SystemExit(not result.wasSuccessful())


if __name__ == "__main__":
    main()
