"""Pure checks for malformed archives and exact transport scope."""
import copy
import hashlib
import json
from pathlib import Path
import unittest

import prepare_linux
import prepare_macos
from contract import CORPUS_SHA, DRIVER, SOURCE, TREE
from validate_source import validate_paths

HERE = Path(__file__).resolve().parent


class PayloadTests(unittest.TestCase):
    def test_complete_sealed_files_and_exact_corpus(self):
        manifest = json.loads((HERE / "payload-pins.json").read_bytes())
        root = HERE.parents[1]
        for name, pin in manifest["files"].items():
            data = (root / name).read_bytes()
            self.assertEqual(len(data), pin["bytes"])
            self.assertEqual(hashlib.sha256(data).hexdigest(), pin["sha256"])
        self.assertEqual(hashlib.sha256((HERE / "probe/public-tasks.json").read_bytes()).hexdigest(), CORPUS_SHA)

    def test_source_mismatch_rejected(self):
        manifest = {"source_commit": "0" * 40, "source_tree": TREE, "files": {}}
        with self.assertRaises(AssertionError):
            validate_paths(manifest, {DRIVER + "/payload-pins.json"})

    def test_unexpected_transport_path_rejected(self):
        manifest = {"source_commit": SOURCE, "source_tree": TREE, "files": {}}
        with self.assertRaises(AssertionError):
            validate_paths(manifest, {DRIVER + "/payload-pins.json", "src/browser.rs"})

    def test_executable_transport_file_rejected(self):
        manifest = {"source_commit": SOURCE, "source_tree": TREE,
                    "files": {"ci/example.py": {"mode": "100755"}}}
        with self.assertRaises(AssertionError):
            validate_paths(manifest, {"ci/example.py", DRIVER + "/payload-pins.json"})

    def test_parent_absolute_backslash_and_foreign_archive_roots_rejected(self):
        for module in (prepare_linux, prepare_macos):
            for name in ("/escape", module.ROOT + "/../escape", module.ROOT + "\\escape", "other/chrome"):
                with self.subTest(module=module.__name__, name=name), self.assertRaises(AssertionError):
                    module.member_path(name)

    def test_exact_official_archives_and_version(self):
        self.assertEqual(prepare_linux.VERSION, "160.0.8195.19")
        self.assertEqual(prepare_macos.VERSION, prepare_linux.VERSION)
        self.assertEqual(prepare_linux.EXPECTED_BYTES, 216166618)
        self.assertEqual(prepare_macos.EXPECTED_BYTES, 201738660)
        self.assertTrue(prepare_linux.URL.startswith("https://storage.googleapis.com/chrome-for-testing-public/"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
