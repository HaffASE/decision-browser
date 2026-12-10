"""Pure checks for malformed archives and exact transport scope."""
import copy
import hashlib
import json
from pathlib import Path
import unittest
import os
import stat
import tempfile
import zipfile
from types import SimpleNamespace

import prepare_linux
import prepare_macos
from run import expected_macos_signature, verify_macos_members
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

    def test_pinned_macos_signature_diagnostics_and_unexpected_states(self):
        diagnostic = b"/owned/Chrome.app: code has no resources but signature indicates they must be present\n"
        details = b"Identifier=Google Chrome for Testing\nFormat=app bundle with Mach-O thin (arm64)\nCodeDirectory v=20400 size=408 flags=0x20002(adhoc,linker-signed) hashes=9+0 location=embedded\nSignature=adhoc\nTeamIdentifier=not set\nSealed Resources=none\n"
        strict = SimpleNamespace(returncode=1, stderr=diagnostic)
        meta = SimpleNamespace(returncode=0, stderr=details)
        self.assertFalse(expected_macos_signature(strict, meta)["strict_signature_verified"])
        for bad_strict, bad_meta in (
            (SimpleNamespace(returncode=0, stderr=diagnostic), meta),
            (SimpleNamespace(returncode=1, stderr=b"invalid signature"), meta),
            (strict, SimpleNamespace(returncode=0, stderr=details.replace(b"Signature=adhoc", b"Signature=unknown"))),
        ):
            with self.assertRaises(AssertionError):
                expected_macos_signature(bad_strict, bad_meta)

    def test_exact_extracted_member_bytes_and_symlink_targets(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = root / "input.zip"
            extracted = root / "extracted"
            (extracted / "chrome").mkdir(parents=True)
            file = extracted / "chrome/program"
            file.write_bytes(b"original")
            link = extracted / "chrome/alias"
            link.symlink_to("program")
            with zipfile.ZipFile(archive, "w") as stream:
                stream.writestr("chrome/program", b"original")
                info = zipfile.ZipInfo("chrome/alias")
                info.external_attr = (stat.S_IFLNK | 0o777) << 16
                stream.writestr(info, b"program")
            self.assertEqual(verify_macos_members(archive, extracted)["regular_files_checked"], 1)
            file.write_bytes(b"modified")
            with self.assertRaises(AssertionError):
                verify_macos_members(archive, extracted)
            file.write_bytes(b"original")
            link.unlink()
            link.symlink_to("different")
            with self.assertRaises(AssertionError):
                verify_macos_members(archive, extracted)

    def test_exact_official_archives_and_version(self):
        self.assertEqual(prepare_linux.VERSION, "160.0.8195.19")
        self.assertEqual(prepare_macos.VERSION, prepare_linux.VERSION)
        self.assertEqual(prepare_linux.EXPECTED_BYTES, 216166618)
        self.assertEqual(prepare_macos.EXPECTED_BYTES, 201738660)
        self.assertTrue(prepare_linux.URL.startswith("https://storage.googleapis.com/chrome-for-testing-public/"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
