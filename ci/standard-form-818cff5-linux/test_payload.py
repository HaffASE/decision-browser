"""Offline payload and result checks; no provider or browser starts."""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

import mac_case_verifier
import fetch_t17
import run_installed
import validate_payload
import validate_receipt

ROOT = Path(__file__).resolve().parent


class PayloadTests(unittest.TestCase):
    def scratch_payload(self):
        directory = tempfile.TemporaryDirectory(prefix="db-standard-payload-")
        self.addCleanup(directory.cleanup)
        target = Path(directory.name) / "payload"
        shutil.copytree(ROOT, target)
        return target

    def test_original_payload_and_handoff_are_exact(self):
        self.assertTrue(validate_payload.verify_pins(ROOT)["files"])

    def test_modified_helper_is_rejected(self):
        target = self.scratch_payload()
        with (target / "priorities.py").open("a") as output:
            output.write("\n# mutation\n")
        with self.assertRaises(AssertionError):
            validate_payload.verify_pins(target)

    def test_missing_file_is_rejected(self):
        target = self.scratch_payload()
        (target / "harness/Cargo.lock").unlink()
        with self.assertRaises(AssertionError):
            validate_payload.verify_pins(target)

    def test_extra_file_is_rejected(self):
        target = self.scratch_payload()
        (target / "unreviewed.py").write_text("pass\n")
        with self.assertRaises(AssertionError):
            validate_payload.verify_pins(target)

    def test_symlink_with_matching_content_is_rejected(self):
        target = self.scratch_payload()
        helper = target / "priorities.py"
        helper.unlink()
        helper.symlink_to(ROOT / "priorities.py")
        with self.assertRaises(AssertionError):
            validate_payload.verify_pins(target)

    def test_handoff_with_recomputed_payload_pin_is_rejected(self):
        target = self.scratch_payload()
        file = target / "mac-handoff.json"
        handoff = json.loads(file.read_bytes())
        handoff["verification_sha256"] = "0" * 64
        file.write_text(json.dumps(handoff))
        pins_path = target / "payload-pins.json"
        pins = json.loads(pins_path.read_bytes())
        pins["files"][file.name] = {"bytes": file.stat().st_size,
                                    "sha256": hashlib.sha256(file.read_bytes()).hexdigest()}
        pins_path.write_text(json.dumps(pins))
        with self.assertRaises(AssertionError):
            validate_payload.verify_pins(target)

    def test_path_escape_is_rejected(self):
        target = self.scratch_payload()
        pins_path = target / "payload-pins.json"
        pins = json.loads(pins_path.read_bytes())
        pins["files"]["../outside"] = {"bytes": 0, "sha256": "0" * 64}
        pins_path.write_text(json.dumps(pins))
        with self.assertRaises(AssertionError):
            validate_payload.verify_pins(target)

    def test_only_established_legacy_hotel_diagnostic_is_allowed(self):
        cases = [{"case": name, "legacy_confirmed_flag": name != "hotel"} for name in validate_receipt.CASES]
        summary = {"checked": 7, "passed": 6,
                   "results": [{"case": name, "qualification": "standard_approve",
                                **({"error": "legacy confirmed predicate"} if name == "hotel" else {})}
                               for name in validate_receipt.CASES]}
        execution = {"exit_code": 1}
        self.assertEqual(validate_receipt.verify_driver_diagnostics(summary, execution, cases), ["hotel"])
        bad = copy.deepcopy(summary)
        bad["results"][0]["error"] = "calendar failed"
        with self.assertRaises(AssertionError):
            validate_receipt.verify_driver_diagnostics(bad, execution, cases)
        bad = copy.deepcopy(cases)
        bad[0]["legacy_confirmed_flag"] = False
        with self.assertRaises(AssertionError):
            validate_receipt.verify_driver_diagnostics(summary, execution, bad)

    def test_zero_provider_call_requires_original_positive_oracle(self):
        observed = [{"name": "search", "data": {}}, {"name": "open", "data": {"hotel": "casa-flora"}}]
        self.assertTrue(mac_case_verifier.events_match("hotel", observed, observed))
        self.assertFalse(mac_case_verifier.events_match("hotel", observed + observed[:1], observed))
        self.assertFalse(mac_case_verifier.events_match("hotel", observed[::-1], observed))

    def test_identity_string_cannot_use_float_tolerance(self):
        scope = {"run_id": "original", "deadline": 1000.0, "expires_at": 1000.0}
        changed = dict(scope, run_id="replacement")
        self.assertFalse(mac_case_verifier.scopes_match(changed, scope))

    def test_driver_has_only_the_two_portability_changes(self):
        driver = (ROOT / "driver.py").read_text()
        linux_pids = '''    return [int(line.split(None, 1)[0]) for line in process_table.splitlines()
            if marker in line and " --type=" not in line
            and Path(line.split(None, 2)[1]).name in {"chrome", "chromium", "google-chrome", "google-chrome-stable"}]'''
        mac_pids = '''    return [int(line.split(None, 1)[0]) for line in process_table.splitlines()
            if marker in line and "/Google Chrome.app/Contents/MacOS/Google Chrome" in line
            and " --type=" not in line]'''
        linux_path = '''    private_root = Path(os.environ["STANDARD_FORM_PRIVATE_ROOT"]).resolve(strict=True)
    assert private_root.parent == Path("/tmp") and private_root.name.startswith("dbsf.")
    assert sha256(private_root / ".job-owner.json") == os.environ["STANDARD_FORM_OWNER_SHA256"]
    assert args.runtime_root == private_root / "runtime"'''
        mac_path = '    assert str(args.runtime_root).startswith("/private/tmp/db-aa87-standard-macos-")'
        assert driver.count(linux_pids) == driver.count(linux_path) == 1
        original = driver.replace(linux_pids, mac_pids).replace(linux_path, mac_path).encode()
        handoff = json.loads((ROOT / "mac-handoff.json").read_bytes())
        self.assertEqual(hashlib.sha256(original).hexdigest(), handoff["portable_files"]["driver.py"]["sha256"])

    def test_provider_and_native_package_pins_remain_exact(self):
        self.assertEqual(fetch_t17.RUN_ID, 48656446694)
        self.assertEqual(fetch_t17.ARTIFACT_ID, 16460998340)
        self.assertEqual(fetch_t17.ZIP_SHA, "2e313482804ca245187a76f69cb9565fccb05438893ece772c6be9f664dd1a8e")
        self.assertEqual(fetch_t17.SPECS[run_installed.BUNDLE + ".tar.gz"][1], run_installed.ARCHIVE_SHA)
        self.assertEqual(run_installed.BINARY_SHA, validate_receipt.BINARY_SHA)
        self.assertEqual(run_installed.CASES, validate_receipt.CASES)

    def test_short_root_keeps_every_case_socket_under_linux_capacity(self):
        suffix = run_installed.SOCKET_SUFFIX
        old = "/home/runner/work/_temp/standard-form-818cff5-work/runtime/autocomplete" + suffix
        maximum = max(len(("/tmp/dbsf.XXXXXXXX/runtime/" + case + suffix).encode())
                      for case in run_installed.CASES)
        self.assertEqual(len(old.encode()), 112)
        self.assertEqual(maximum, 80)
        self.assertLessEqual(maximum + 1, 108)

    def test_wrong_job_cannot_create_or_reuse_short_root(self):
        environment = {
            "GITHUB_JOB": "another-job", "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_REPOSITORY": "HaffASE/decision-browser",
            "GITHUB_REF": "refs/heads/codex/standard-form-818cff5-linux-keyless-20261211",
            "GITHUB_RUN_ID": "123", "GITHUB_SHA": "e" * 40,
        }
        with self.assertRaises(AssertionError):
            run_installed.create_scratch(environment)

    def test_short_root_cleanup_rejects_changed_identity(self):
        environment = {
            "GITHUB_JOB": "standard-form-linux-amd64", "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_REPOSITORY": "HaffASE/decision-browser",
            "GITHUB_REF": "refs/heads/codex/standard-form-818cff5-linux-keyless-20261211",
            "GITHUB_RUN_ID": "123", "GITHUB_SHA": "e" * 40,
        }
        root, owner = run_installed.create_scratch(environment)
        self.addCleanup(lambda: shutil.rmtree(root) if root.exists() else None)
        (root / "runtime").mkdir()
        changed = dict(owner, inode=owner["inode"] + 1)
        with self.assertRaises(AssertionError):
            run_installed.remove_owned_scratch(root, changed)
        self.assertTrue(root.is_dir())
        with mock.patch.object(run_installed.subprocess, "check_output", return_value="123 chrome --user-data-dir=" + str(root)):
            with self.assertRaises(AssertionError):
                run_installed.remove_owned_scratch(root, owner)
        self.assertTrue(root.is_dir())
        with mock.patch.object(run_installed.subprocess, "check_output", return_value=""):
            run_installed.remove_owned_scratch(root, owner)
        self.assertFalse(root.exists())


def replay_mac(source):
    receipt = json.loads((source / "verification.json").read_bytes())
    assert hashlib.sha256((source / "verification.json").read_bytes()).hexdigest() == validate_payload.MAC_VERIFY_SHA
    handoff = json.loads((ROOT / "mac-handoff.json").read_bytes())
    for name, spec in handoff["current_mac_files"].items():
        raw = (source / name).read_bytes()
        assert len(raw) == spec["bytes"] and hashlib.sha256(raw).hexdigest() == spec["sha256"]
    corpus = {row["name"]: row for row in json.loads((ROOT / "harness/frozen/fixtures/cases.json").read_bytes())["cases"]}
    rows = [mac_case_verifier.verify_case(name, corpus[name], receipt["registered_binary_sha256"],
            receipt["harness_sha256"], root=source) for name in validate_receipt.CASES]
    assert rows == receipt["cases"]
    assert validate_receipt.verify_driver_diagnostics(
        json.loads((source / "first-attempts/summary.json").read_bytes()),
        json.loads((source / "execution.json").read_bytes()), rows) == ["hotel"]
    print(json.dumps({"mac_raw_replay_cases": len(rows), "linux_native_runs": 0,
                      "status": "PASS_OFFLINE_MAC_SEMANTIC_REPLAY"}))


def replay_archive(archive):
    with tempfile.TemporaryDirectory(prefix="db-standard-archive-") as temporary:
        root = Path(temporary)
        fetched = root / "official-inputs"
        evidence = fetch_t17.extract_zip(archive, fetched)
        assert evidence["official_zip_sha256"] == fetch_t17.ZIP_SHA
        unpacked = root / "package"
        unpacked.mkdir()
        binary = run_installed.extract_package(fetched / (run_installed.BUNDLE + ".tar.gz"), unpacked)
        assert hashlib.sha256(binary.read_bytes()).hexdigest() == validate_receipt.BINARY_SHA
    print(json.dumps({"status": "PASS_OFFLINE_OFFICIAL_LINUX_PACKAGE_REPLAY", "linux_binary_executed": False}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--mac-source", type=Path)
    parser.add_argument("--t17-zip", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(PayloadTests)
    outcome = unittest.TextTestRunner(verbosity=2).run(suite)
    if not outcome.wasSuccessful():
        raise SystemExit(1)
    if args.mac_source:
        replay_mac(args.mac_source.resolve(strict=True))
    if args.t17_zip:
        replay_archive(args.t17_zip.resolve(strict=True))
