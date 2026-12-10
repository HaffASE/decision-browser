"""Offline shared-readiness acceptance and independent failure controls."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch

import seal_evidence
import shared_runner
import validate_shared as validate


HERE = Path(__file__).resolve().parent


def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value) + "\n")


class SharedTests(unittest.TestCase):
    def fixture(self, root):
        host = {"system": "Darwin", "machine": "arm64", "python": "3.13.5", "uid": 501,
                "runner_os": "macOS", "runner_arch": "ARM64", "runner_environment": "github-hosted",
                "github_run_id": 123, "github_sha": "a" * 40, "github_job": validate.JOB,
                "ref": validate.REF, "run_attempt": 1, "source_commit": validate.SOURCE, "source_tree": validate.TREE}
        save(root / "runner-host.json", host)
        save(root / "run-started.json", {"github_run_id": 123, "github_sha": "a" * 40})
        names = ["build", "chrome", "db-observer-venv", "db-observer-install", "decision-browser", "jev-ra"]
        save(root / "commands.json", [{"stage": name, "attempts": 1, "exit_code": 0, "state": "completed", "pid": index + 100}
                                      for index, name in enumerate(names)])
        build = {"status": "PASS", "smoke_pass": True, "source_commit": validate.SOURCE, "source_tree": validate.TREE,
                 "source_worktree_clean": True, "private_paths_absent": True,
                 "archive_filename": "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz",
                 "binary_sha256": "b" * 64, "archive_sha256": "c" * 64,
                 "bundle_manifest": {"sha256": "b" * 64, "target": "aarch64-apple-darwin", "version": "0.4.0"}}
        save(root / "build/build.json", build)
        save(root / "chrome/chrome-input.json", {"version": validate.CHROME_VERSION, "sandbox_disabled": False,
             "download": {"sha256": validate.CHROME_ARCHIVE_SHA},
             "extracted": {"binary_sha256": validate.CHROME_BINARY_SHA}, "sha256_pins_checked_before_execution": True})
        lock = (HERE / "db_websockets_requirements.txt").read_text()
        digest = re.findall(r"--hash=sha256:([a-f0-9]{64})", lock)[0]
        save(root / "db-observer-install.json", {"install": [{"metadata": {"name": "websockets", "version": "15.0.1"},
             "download_info": {"archive_info": {"hashes": {"sha256": digest}}}}]})
        for engine in ("decision-browser", "jev-ra"):
            realm = {"engine": engine, "status": "PASS_NATIVE_REALM", "chrome_version": validate.CHROME_VERSION,
                     "chrome_sha256": validate.CHROME_BINARY_SHA,
                     "viewport": {"inner_width": 900, "inner_height": 557, "device_pixel_ratio": 1},
                     "navigator_language": "en-US", "navigator_languages": ["en-US", "en"], "timezone": "UTC",
                     "fixture_gets": 1, "fixture_sha256": validate.FIXTURE_SHA, "fixture_ready": True,
                     "cleanup_verified": True, "github_run_id": "123", "github_job": validate.JOB}
            if engine == "decision-browser":
                realm.update(binary_sha256=build["binary_sha256"], build_proof_sha256=validate.sha(root / "build/build.json"))
            save(root / engine / "realm.json", realm)
        save(root / "shared-cleanup.json", {"owner_identity_verified": True, "remaining_owned_processes": [],
             "runtime_removed": True, "candidate_removed": True})

    def test_fixture_bytes_and_payload_pins(self):
        self.assertEqual(validate.sha(HERE / "shared-fixture.html"), validate.FIXTURE_SHA)
        self.assertIn(b'<main id="status">Ready</main>', (HERE / "shared-fixture.html").read_bytes())
        if (HERE / "payload-pins.json").is_file():
            validate.handoff(HERE)

    def test_matching_original_realms_and_build_pass(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.fixture(root)
            result = validate.assess(root)
            self.assertEqual(result["status"], "PASS_SHARED_MACOS_READINESS_ENVIRONMENT", result)
            self.assertEqual(result["actual_paired_trials"], 0)
            self.assertFalse(result["full_T17"])

    def test_one_original_arm_failed_remains_incomplete(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.fixture(root)
            realm = validate.read(root / "decision-browser/realm.json")
            realm["status"] = "INCOMPLETE_NATIVE_REALM"
            save(root / "decision-browser/realm.json", realm)
            result = validate.assess(root)
            self.assertEqual(result["status"], "INCOMPLETE_SHARED_MACOS_READINESS")
            self.assertEqual(result["reported_realm_statuses"]["decision-browser"], "INCOMPLETE_NATIVE_REALM")
            self.assertEqual(result["realm_statuses"]["jev-ra"], "PASS_NATIVE_REALM")

    def test_layout_locale_and_build_mismatches_are_rejected(self):
        mutations = [("viewport", {"inner_width": 1280, "inner_height": 900, "device_pixel_ratio": 1}),
                     ("navigator_languages", ["en-GB"]), ("navigator_language", "en-GB"),
                     ("chrome_sha256", "d" * 64), ("fixture_sha256", "d" * 64),
                     ("cleanup_verified", False), ("github_run_id", "other"), ("timezone", "Europe/London")]
        for field, value in mutations:
            with self.subTest(field=field), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary).resolve()
                self.fixture(root)
                realm = validate.read(root / "jev-ra/realm.json")
                realm[field] = value
                save(root / "jev-ra/realm.json", realm)
                self.assertEqual(validate.assess(root)["status"], "INCOMPLETE_SHARED_MACOS_READINESS")
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.fixture(root)
            build = validate.read(root / "build/build.json")
            build["binary_sha256"] = "e" * 64
            save(root / "build/build.json", build)
            self.assertEqual(validate.assess(root)["status"], "INCOMPLETE_SHARED_MACOS_READINESS")

    def test_missing_and_symlinked_native_evidence_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.fixture(root)
            original = root / "jev-ra/realm.json"
            other = root / "elsewhere.json"
            original.rename(other)
            original.symlink_to(other)
            self.assertEqual(validate.assess(root)["status"], "INCOMPLETE_SHARED_MACOS_READINESS")

    def test_observer_install_hash_mismatch_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.fixture(root)
            report = validate.read(root / "db-observer-install.json")
            report["install"][0]["download_info"]["archive_info"]["hashes"]["sha256"] = "0" * 64
            save(root / "db-observer-install.json", report)
            self.assertEqual(validate.assess(root)["status"], "INCOMPLETE_SHARED_MACOS_READINESS")

    def fake_stages(self, fail):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            evidence, runtime = root / "evidence", root / "runtime"
            evidence.mkdir()
            runtime.mkdir()
            calls = []

            def invoke(stage, command, _evidence, _environment, _workspace, _timeout):
                calls.append(stage)
                if stage == "chrome" and stage != fail:
                    binary = runtime / "chrome"
                    binary.write_bytes(b"mock-only")
                    save(evidence / "chrome/chrome-input.json", {"extracted": {"binary": str(binary)}})
                return {"stage": stage, "state": "completed", "attempts": 1,
                        "exit_code": 1 if stage == fail else 0, "pid": 100 + len(calls)}

            actual_sha = shared_runner.sha
            with patch.object(shared_runner, "sha", side_effect=lambda path: validate.CHROME_BINARY_SHA if path.name == "chrome" else actual_sha(path)):
                result = shared_runner.stages(HERE, evidence, root, runtime, {}, invoke)
            self.assertEqual(len(calls), len(set(calls)))
            self.assertEqual(result[-1]["stage"], "jev-ra")
            return calls, result

    def test_db_failure_does_not_suppress_independent_jev(self):
        for failure in ("build", "db-observer-install", "decision-browser"):
            with self.subTest(failure=failure):
                calls, records = self.fake_stages(failure)
                self.assertIn("jev-ra", calls)
                self.assertEqual(records[-1]["exit_code"], 0)
                self.assertIn(failure, calls)

    def test_shared_chrome_failure_skips_both_native_probes(self):
        calls, records = self.fake_stages("chrome")
        self.assertEqual(calls, ["build", "chrome"])
        self.assertTrue(all(item["state"] == "skipped" for item in records[2:]))

    def test_original_failure_seals_partial_with_fixed_marker(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary).resolve()
            with redirect_stdout(io.StringIO()):
                root = seal_evidence.initialize(workspace)
            (root / "original-error.json").write_text('{"type":"TimeoutError"}\n')
            output = io.StringIO()
            with redirect_stdout(output):
                code = seal_evidence.seal(workspace, HERE, 1)
            self.assertEqual(code, 1)
            self.assertIn("T19_SHARED_MACOS_EVIDENCE_FINAL", output.getvalue())
            self.assertIn("original-error.json", (root / "SHA256SUMS").read_text())

    def test_generated_packages_and_private_paths_are_excluded_or_redacted(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / "forbidden.zip").write_bytes(b"PK\x03\x04payload")
            private = "/" + "Users/PRIVATE/project"
            (root / "trace.log").write_text(private)
            changes = seal_evidence.sanitize(root)
            self.assertFalse((root / "forbidden.zip").exists())
            self.assertNotIn(private, (root / "trace.log").read_text())
            self.assertTrue(changes["private_path_redactions"])
            self.assertTrue(changes["excluded_generated_files"])

    def test_payload_handoff_rejects_modified_bytes_and_symlinks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            fixture = root / "shared-fixture.html"
            fixture.write_bytes((HERE / "shared-fixture.html").read_bytes())
            pins = {"source_commit": validate.SOURCE, "source_tree": validate.TREE,
                    "files": {fixture.name: validate.sha(fixture)}}
            save(root / "payload-pins.json", pins)
            validate.handoff(root)
            fixture.write_text("changed")
            with self.assertRaises(AssertionError):
                validate.handoff(root)

    def test_final_seal_requires_the_replayed_matching_verification(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary).resolve()
            root = workspace / validate.EVIDENCE_NAME
            root.mkdir()
            self.fixture(root)
            save(root / "verification.json", validate.assess(root))
            output = io.StringIO()
            with patch.object(seal_evidence, "handoff"), redirect_stdout(output):
                result = seal_evidence.seal(workspace, HERE, 0)
            self.assertEqual(result, 0)
            status = validate.read(root / "evidence-status.json")
            self.assertEqual(status["status"], "VERIFIED_SHARED_MACOS_READINESS_READY_FOR_UPLOAD")
            for line in (root / "SHA256SUMS").read_text().splitlines():
                expected, relative = line.split("  ", 1)
                self.assertEqual(validate.sha(root / relative), expected)

    def test_cleanup_requires_exact_owned_runtime_marker(self):
        with tempfile.TemporaryDirectory(prefix="jm.", dir="/tmp") as temporary:
            runtime = Path(temporary).resolve()
            current = runtime.stat()
            save(runtime / "owner.json", {"marker": "owned"})
            owner = {"uid": current.st_uid, "device": current.st_dev, "inode": current.st_ino,
                     "marker_sha256": validate.sha(runtime / "owner.json")}
            (runtime / "candidate").mkdir()
            save(runtime / "owner.json", {"marker": "changed"})
            with self.assertRaisesRegex(AssertionError, "shared_runtime_owner_changed"):
                shared_runner.cleanup(runtime, owner)
            self.assertTrue((runtime / "candidate").is_dir())


if __name__ == "__main__":
    unittest.main()
