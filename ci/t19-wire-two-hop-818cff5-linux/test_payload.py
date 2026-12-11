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

from contract import ARCHIVE_SHA, BINARY_SHA, BRANCH, CHROME_ARCHIVE_SHA, CHROME_BINARY_SHA
from contract import DRIVER, JOB, LIMITS, LOCK_SHA, PACKAGE, SOURCE, TREE, WHEEL_SHA, requirements
from validate_source import validate_paths

ROOT = Path(__file__).resolve().parent


class PayloadTests(unittest.TestCase):
    def test_exact_locked_dependencies(self):
        raw = (ROOT / "requirements-linux.txt").read_bytes()
        self.assertEqual(hashlib.sha256(raw).hexdigest(), LOCK_SHA)
        declared = requirements(raw)
        self.assertEqual(declared["jev-ra"], {"version": "0.2.8", "sha256": [WHEEL_SHA]})
        self.assertEqual(declared["browser-harness"]["version"], "0.1.13")
        self.assertEqual(declared["websockets"]["version"], "15.0.1")

    def test_first_creation_workflow_and_only_scoped_token(self):
        workflow = ROOT.parents[1] / ".github/workflows/t19-wire-two-hop-818cff5-linux-keyless-v3.yml"
        text = workflow.read_text()
        self.assertIn("refs/heads/" + BRANCH, text)
        self.assertIn("github.event.before == '" + "0" * 40 + "'", text)
        self.assertIn("github.run_attempt == 1", text)
        self.assertIn("runs-on: ubuntu-22.04", text)
        self.assertIn("include-hidden-files: true", text)
        self.assertEqual(text.count("GH_TOKEN:"), 1)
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

    def test_exact_public_input_pins(self):
        import fetch_t17
        self.assertEqual(fetch_t17.ARTIFACT_ID, 16460998340)
        self.assertEqual(fetch_t17.RUN_ID, 48656446694)
        self.assertEqual(fetch_t17.ZIP_SHA, "2e313482804ca245187a76f69cb9565fccb05438893ece772c6be9f664dd1a8e")
        self.assertEqual(fetch_t17.SPECS[PACKAGE], (2948384, ARCHIVE_SHA))
        self.assertEqual(CHROME_ARCHIVE_SHA, "ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88")
        self.assertEqual(CHROME_BINARY_SHA, "eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9")
        self.assertEqual(LIMITS, {"max_steps": 24, "max_provider_calls": 12, "max_seconds": 75, "max_input_bytes": 131072})

    def test_original_four_case_invocations_preserve_clock_and_policy(self):
        text = (ROOT / "run.py").read_text()
        self.assertIn('for engine in ("db", "jev"):', text)
        self.assertIn('for mode in ("attempts", "bytes"):', text)
        self.assertIn('"--platform", "linux"', text)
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
