"""Offline regressions for the exact Ubuntu input and add-only transport."""
import ast
from copy import deepcopy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import tarfile
import unittest
import zipfile

from contract import BRANCH, CHROME_ARCHIVE_SHA, CHROME_BINARY_SHA
from contract import DRIVER, JOB, LIMITS, LOCK_SHA, SOURCE, TREE, WHEEL_SHA, requirements
from validate_source import validate_paths

ROOT = Path(__file__).resolve().parent


class PayloadTests(unittest.TestCase):
    def test_exact_locked_dependencies(self):
        raw = (ROOT / "requirements.txt").read_bytes()
        self.assertEqual(hashlib.sha256(raw).hexdigest(), LOCK_SHA)
        declared = requirements(raw)
        self.assertEqual(declared["jev-ra"], {"version": "0.2.8", "sha256": [WHEEL_SHA]})
        self.assertEqual(declared["browser-harness"]["version"], "0.1.13")
        self.assertEqual(declared["websockets"]["version"], "15.0.1")

    def test_first_creation_workflow_and_only_scoped_token(self):
        workflow = ROOT.parents[1] / ".github/workflows/t19-wire-two-hop-818cff5-macos-jev-keyless.yml"
        text = workflow.read_text()
        self.assertIn("refs/heads/" + BRANCH, text)
        self.assertIn("github.event.before == '" + "0" * 40 + "'", text)
        self.assertIn("github.run_attempt == 1", text)
        self.assertIn("runs-on: macos-15", text)
        self.assertIn("include-hidden-files: true", text)
        self.assertEqual(text.count("GH_TOKEN:"), 0)
        self.assertNotIn("secrets.", text)
        self.assertIn("python-version: '3.13.5'", text)
        self.assertIn("persist-credentials: false", text)

    def test_manifest_paths_and_pin_identity(self):
        path = DRIVER + "/contract.py"
        row = {"bytes": 10, "sha256": "0" * 64, "mode": "100644"}
        manifest = {"source_commit": SOURCE, "source_tree": TREE, "files": {path: row}}
        actual = {path, DRIVER + "/payload-pins.json"}
        self.assertEqual(validate_paths(manifest, actual), manifest["files"])
        for mutation in ("extra", "source", "mode", "relative"):
            with self.subTest(mutation=mutation):
                changed = deepcopy(manifest)
                entries = set(actual)
                if mutation == "extra":
                    entries.add("src/browser.rs")
                elif mutation == "source":
                    changed["source_commit"] = "0" * 40
                elif mutation == "mode":
                    changed["files"][path]["mode"] = "100755"
                else:
                    changed["files"] = {"../escape": row}
                    entries = {"../escape", DRIVER + "/payload-pins.json"}
                with self.assertRaises(AssertionError):
                    validate_paths(changed, entries)

    def test_exact_public_chrome_input_pins(self):
        self.assertEqual(CHROME_ARCHIVE_SHA, "37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b")
        self.assertEqual(CHROME_BINARY_SHA, "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb")
        self.assertEqual(LIMITS, {"max_steps": 24, "max_provider_calls": 12, "max_seconds": 75, "max_input_bytes": 131072})
        import prepare_chrome
        self.assertEqual(prepare_chrome.VERSION, "160.0.8195.19")

    def test_original_two_case_invocations_preserve_clock_and_policy(self):
        text = (ROOT / "run.py").read_text()
        self.assertIn('for engine in ("jev",):', text)
        self.assertIn('for mode in ("attempts", "bytes"):', text)
        self.assertIn('"--platform", "macos"', text)
        self.assertIn('"native_attempts_requested": 1', text)
        self.assertIn('"native/verify_native.py"', text)
        self.assertNotIn("verify=False", text)
        self.assertNotIn("no-sandbox", text)
        self.assertNotIn("CERT_NONE", text)
        self.assertIn('assert not os.environ.get("GH_TOKEN")', text)

    def test_python310_syntax(self):
        paths = list(ROOT.rglob("*.py"))
        self.assertGreaterEqual(len(paths), 7)
        for path in paths:
            with self.subTest(path=path.name):
                ast.parse(path.read_text(), filename=str(path), feature_version=(3, 10))


if __name__ == "__main__":
    unittest.main()
