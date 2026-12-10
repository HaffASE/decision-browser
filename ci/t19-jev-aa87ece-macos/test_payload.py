"""Offline payload, evidence and failure-preservation tests. No runtime launch."""
from contextlib import redirect_stdout
import ast
import copy
import io
import json
from pathlib import Path
import shutil
import stat
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import prepare_chrome
import seal_evidence
import validate


HERE = Path(__file__).resolve().parent


class PayloadTests(unittest.TestCase):
    def test_only_chrome_home_is_removed_from_explicit_environment(self):
        source = ast.parse((HERE / "probe.py").read_text())
        functions = [node for node in source.body
                     if isinstance(node, ast.FunctionDef) and node.name == "spawn_environment"]
        self.assertEqual(len(functions), 1)
        namespace = {}
        exec(compile(ast.Module(body=functions, type_ignores=[]), "probe-environment", "exec"), namespace)
        environment = {"PATH": "/usr/bin", "LANG": "C", "HOME": "/tmp/owned-home",
                       "TMPDIR": "/tmp/owned-tmp", "XDG_CONFIG_HOME": "/tmp/owned-xdg",
                       "JEV_RA_API_KEY": "owned-dummy"}
        original = dict(environment)
        with patch.dict("os.environ", {"UNFORWARDED_AMBIENT": "not-forwarded"}):
            chrome = namespace["spawn_environment"](environment, "chrome")
            self.assertEqual(chrome, {key: value for key, value in original.items() if key != "HOME"})
            for role in ("daemon", "mcp"):
                self.assertEqual(namespace["spawn_environment"](environment, role), original)
            self.assertEqual(namespace["spawn_environment"](chrome, "chrome"), chrome)
        self.assertEqual(environment, original)

    def test_environment_transform_is_used_by_the_actual_owned_spawn(self):
        source = ast.parse((HERE / "probe.py").read_text())
        spawns = [node for node in ast.walk(source)
                  if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)
                  and isinstance(node.func.value, ast.Name) and node.func.value.id == "subprocess"
                  and node.func.attr == "Popen"]
        self.assertEqual(len(spawns), 1)
        environment = next(item.value for item in spawns[0].keywords if item.arg == "env")
        self.assertEqual(ast.dump(environment), ast.dump(ast.parse("spawn_environment(environment, role)", mode="eval").body))

    def test_exact_payload_and_single_requirement_change(self):
        manifest = validate.handoff(HERE)
        self.assertEqual(manifest["python"], "3.13.5")
        parsed = validate.requirements((HERE / "requirements-linux.txt").read_bytes())
        self.assertEqual(parsed["jev-ra"]["sha256"], [validate.WHEEL_SHA])
        self.assertEqual(parsed["browser-harness"]["version"], "0.1.13")

    def test_modified_payload_is_rejected(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            copied = Path(temp).resolve() / "payload"
            shutil.copytree(HERE, copied)
            with (copied / "probe.py").open("a") as output:
                output.write("# changed\n")
            with self.assertRaises(AssertionError):
                validate.handoff(copied)

    def test_extra_payload_is_rejected(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            copied = Path(temp).resolve() / "payload"
            shutil.copytree(HERE, copied)
            (copied / "extra.py").write_text("pass\n")
            with self.assertRaises(AssertionError):
                validate.handoff(copied)

    def test_symlink_is_rejected_even_with_expected_content(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            copied = Path(temp).resolve() / "payload"
            shutil.copytree(HERE, copied)
            source = copied / "probe.py"
            other = Path(temp).resolve() / "probe.py"
            source.rename(other)
            source.symlink_to(other)
            with self.assertRaises(AssertionError):
                validate.handoff(copied)

    def test_unpinned_or_other_index_requirement_is_rejected(self):
        for suffix in (b"x==1\n", b"--extra-index-url https://example.invalid/simple\n",
                       b"x @ file:///tmp/another.whl\n", b"-r other.txt\n"):
            with self.assertRaises(AssertionError):
                validate.requirements((HERE / "requirements-linux.txt").read_bytes() + suffix)

    def test_runtime_requires_public_hashes_and_binary_wheels(self):
        source = (HERE / "install_dependencies.py").read_text()
        self.assertIn('"--index-url", "https://pypi.org/simple"', source)
        self.assertIn('"--require-hashes"', source)
        self.assertIn('"--only-binary=:all:"', source)
        self.assertIn('"--no-index", "--find-links"', source)
        self.assertIn('"--isolated"', source)
        self.assertNotIn('"--trusted-host"', source)
        self.assertNotIn('"--extra-index-url"', source)

    def test_early_marker_has_fixed_visible_upload_location(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            workspace = Path(temp).resolve()
            with redirect_stdout(io.StringIO()):
                root = seal_evidence.initialize(workspace)
            self.assertEqual(root, workspace / "t19-jev-macos-evidence")
            marker = json.loads((root / "run-started.json").read_bytes())
            self.assertEqual(marker["source_commit"], validate.SOURCE)
            self.assertEqual(marker["status"], "STARTED_NATIVE_JEV_PROOF_PENDING")
            with self.assertRaises(FileExistsError), redirect_stdout(io.StringIO()):
                seal_evidence.initialize(workspace)

    def test_symlinked_upload_directory_is_rejected(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            workspace = Path(temp).resolve()
            (workspace / "elsewhere").mkdir()
            (workspace / "t19-jev-macos-evidence").symlink_to(workspace / "elsewhere")
            with self.assertRaises(AssertionError):
                seal_evidence.evidence_path(workspace)

    def test_missing_native_proof_fails_even_with_success_exit(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            workspace = Path(temp).resolve()
            with redirect_stdout(io.StringIO()):
                root = seal_evidence.initialize(workspace)
                status = seal_evidence.seal(workspace, 0)
            self.assertEqual(status, 1)
            result = json.loads((root / "evidence-status.json").read_bytes())
            self.assertEqual(result["status"], "INCOMPLETE_ORIGINAL_NATIVE_JEV_PROOF")
            self.assertTrue((root / "SHA256SUMS").is_file())

    def test_original_failure_remains_failure_and_raw_is_hashed(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            workspace = Path(temp).resolve()
            with redirect_stdout(io.StringIO()):
                root = seal_evidence.initialize(workspace)
                (root / "original-error-before-cleanup.json").write_text('{"type":"TimeoutError"}\n')
                status = seal_evidence.seal(workspace, 1)
            self.assertEqual(status, 1)
            self.assertIn("original-error-before-cleanup.json", (root / "SHA256SUMS").read_text())

    def test_probe_contains_one_read_only_goal_and_no_disabled_sandbox(self):
        source = (HERE / "probe.py").read_text()
        self.assertEqual(source.count('mcp.tool("browser_open"'), 1)
        self.assertEqual(source.count('mcp.tool("browser_run"'), 1)
        self.assertEqual(source.count('mcp.tool("browser_close"'), 1)
        self.assertNotIn("--no-sandbox", source)
        self.assertNotIn("--disable-setuid-sandbox", source)
        self.assertNotIn("--ignore-certificate-errors", source)
        self.assertNotIn("--disable-web-security", source)
        self.assertIn('mcp.call("tools/list"', source)

    def test_runner_initializes_evidence_before_host_and_download(self):
        runner = (HERE / "run.sh").read_text()
        self.assertLess(runner.index("--initialize"), runner.index('trap finish EXIT'))
        self.assertLess(runner.index('trap finish EXIT'), runner.index('run_native.py'))
        native = (HERE / "run_native.py").read_text()
        self.assertIn('env["GITHUB_JOB"] == JOB', native)
        self.assertIn('event["before"] == "0" * 40', native)
        self.assertIn('event["forced"] is False', native)
        self.assertNotIn("GH_TOKEN:", runner)

    def synthetic_native_evidence(self, root):
        binary = "/tmp/jm.UNIT/extracted/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
        raw = b'{"model":"unit-owned"}'
        request_hash = validate.sha(raw)
        files = {
            "run-started.json": {"evidence_path": str(root)},
            "native-host.json": {"system": "Darwin", "machine": "arm64", "macos": "15.0", "uid": 1001,
                "runner_os": "macOS", "runner_arch": "ARM64", "runner_environment": "github-hosted",
                "github_run_attempt": 1, "github_job": validate.JOB, "source_commit": validate.SOURCE,
                "source_tree": validate.TREE, "github_run_id": 1, "github_sha": "unit"},
            "chrome-input.json": {"version": "160.0.8195.19", "sandbox_disabled": False,
                "download": {"sha256": validate.CHROME_ARCHIVE_SHA},
                "extracted": {"binary_sha256": validate.CHROME_BINARY_SHA, "binary": binary},
                "sha256_pins_checked_before_execution": True},
            "dependency-verification.json": {"status": "VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES",
                "jev_ra_wheel_sha256": validate.WHEEL_SHA,
                "installed": {"jev-ra": {"version": "0.2.8", "verified_python_files": 27},
                              "browser-harness": {"version": "0.1.13", "verified_python_files": 10}}},
            "runtime-cleanup.json": {"runtime": "/tmp/jm.UNIT", "remaining_owned_processes": [],
                "runtime_removed": True, "user_registry_paths_read_or_written": False},
            "probe-command.json": {"exit_code": 0},
            "native-result.json": {"status": "PASS_ONE_NATIVE_JEV_MCP_OWNED_READ_ONLY_GOAL", "native_attempts": 1,
                "browser_version": "Chrome/160.0.8195.19", "chrome_binary_sha256": validate.CHROME_BINARY_SHA,
                "normal_sandbox": True, "chrome_args": [binary, "--headless=new", "--disable-background-networking",
                "--no-first-run", "--no-default-browser-check",
                "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0", "--user-data-dir=/tmp/jm.UNIT/c",
                "--log-net-log=" + str(root / "chrome-netlog.json"), "about:blank"],
                "server_info": {"name": "jev-ra", "version": "0.2.8"},
                "methods": ["initialize", "tools/list", "browser_open", "browser_run", "browser_close"],
                "original_error": None, "page_witness": {"status": "Ready", "title": "Owned Jev readiness fixture",
                "url": "http://127.0.0.1:1/toy/"}, "fixture_url": "http://127.0.0.1:1/toy/",
                "fixture_gets": [{"path": "/toy/"}], "fixture_effect_posts": [], "provider_errors": [],
                "browser_run": {"status": "done", "reason": "goal_achieved", "decisions": 1, "steps": []},
                "browser_close": {"ok": True}, "owned_target_closed": True,
                "provider_http": [{"response_status": 200, "operation": "DONE", "goal": "owned", "page_url": "http://127.0.0.1:1/toy/", "sha256": request_hash}],
                "goal": "owned", "external_provider_calls": 0, "paid_calls": 0, "scored_t19_trials": 0,
                "owned_processes_remaining": []},
        }
        (root / "provider-request-1.json").write_bytes(raw)
        for name, value in files.items():
            (root / name).write_text(json.dumps(value) + "\n")
        return files

    def test_native_validator_checks_the_full_local_read_only_shape(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            root = Path(temp).resolve()
            self.synthetic_native_evidence(root)
            result = validate.validate(root)
            self.assertEqual(result["status"], "PASS_NATIVE_MACOS_JEV_MCP_COMPARATOR_READINESS")
            self.assertEqual(result["actual_paired_trials"], 0)

    def test_native_validator_rejects_missing_get_or_extra_input(self):
        for field, value in (("fixture_gets", []), ("fixture_effect_posts", [{"path": "/effect"}]),
                             ("original_error", {"type": "TimeoutError"})):
            with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
                root = Path(temp).resolve()
                files = self.synthetic_native_evidence(root)
                result = files["native-result.json"]
                result[field] = value
                (root / "native-result.json").write_text(json.dumps(result))
                with self.assertRaises(AssertionError):
                    validate.validate(root)

    def test_native_validator_rejects_sandbox_flags_or_wrong_artifact(self):
        for change in ("flag", "archive", "body"):
            with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
                root = Path(temp).resolve()
                files = self.synthetic_native_evidence(root)
                if change == "flag":
                    files["native-result.json"]["chrome_args"][1] = "--no-sandbox"
                    (root / "native-result.json").write_text(json.dumps(files["native-result.json"]))
                elif change == "archive":
                    files["chrome-input.json"]["download"]["sha256"] = "0" * 64
                    (root / "chrome-input.json").write_text(json.dumps(files["chrome-input.json"]))
                else:
                    (root / "provider-request-1.json").write_text("{}")
                with self.assertRaises(AssertionError):
                    validate.validate(root)

    def test_macos_archive_path_validation_rejects_escape(self):
        for name in ("/chrome-mac-arm64/evil", "chrome-mac-arm64/../evil", "elsewhere/chrome",
                     "chrome-mac-arm64/./evil", "chrome-mac-arm64/bad\\evil"):
            with self.assertRaises(AssertionError):
                prepare_chrome.member_path(name)
        self.assertEqual(prepare_chrome.member_path("chrome-mac-arm64/Google Chrome for Testing.app/Contents/"),
                         Path("chrome-mac-arm64/Google Chrome for Testing.app/Contents"))

    def test_macos_archive_symlink_escape_rejected_before_ditto(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            root = Path(temp).resolve()
            archive = root / "malformed.zip"
            with zipfile.ZipFile(archive, "w") as source:
                entry = zipfile.ZipInfo("chrome-mac-arm64/link")
                entry.create_system = 3
                entry.external_attr = (stat.S_IFLNK | 0o777) << 16
                source.writestr(entry, "../../outside")
            with patch.object(prepare_chrome.subprocess, "run") as ditto:
                with self.assertRaises(AssertionError):
                    prepare_chrome.extract(archive, root / "extracted")
                ditto.assert_not_called()

    def test_native_validator_rejects_hosted_intel(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            root = Path(temp).resolve()
            files = self.synthetic_native_evidence(root)
            files["native-host.json"]["machine"] = "x86_64"
            files["native-host.json"]["runner_arch"] = "X64"
            (root / "native-host.json").write_text(json.dumps(files["native-host.json"]))
            with self.assertRaises(AssertionError):
                validate.validate(root)

    def test_direct_reference_normalization_preserves_other_bytes(self):
        original = (b"example==1 \\\n    --hash=sha256:" + b"1" * 64 + b"\n"
                    b"jev-ra @ file:///tmp/owned-wheel.whl \\\n    --hash=sha256:" + validate.WHEEL_SHA.encode() + b"\n")
        expected = original.replace(b"jev-ra @ file:///tmp/owned-wheel.whl", b"jev-ra==0.2.8")
        self.assertEqual(validate.normalize_direct_reference(original), expected)
        with self.assertRaises(ValueError):
            validate.normalize_direct_reference(original + original)

    def test_public_payload_has_no_workstation_path_or_original_lock(self):
        import re
        self.assertFalse((HERE / "requirements-frozen.txt").exists())
        for path in HERE.rglob("*"):
            if path.is_file():
                self.assertIsNone(re.search(rb"/(?:Users|home)/[A-Za-z0-9._-]+/", path.read_bytes()), path.name)
        self.assertEqual(validate.sha((HERE / "requirements-linux.txt").read_bytes()),
                         validate.NORMALIZED_REQUIREMENTS_SHA)


if __name__ == "__main__":
    unittest.main()
