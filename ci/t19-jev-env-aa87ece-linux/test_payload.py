"""Offline payload, evidence and failure-preservation tests. No runtime launch."""
from contextlib import redirect_stdout
import copy
import ast
from urllib.parse import urlsplit
import io
import json
import re
from pathlib import Path
import shutil
import tempfile
import unittest

import seal_evidence
import validate


HERE = Path(__file__).resolve().parent


class PayloadTests(unittest.TestCase):
    def test_exact_payload_and_portable_requirement_provenance(self):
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

    def test_payload_uses_portable_hash_only_lock_provenance(self):
        self.assertFalse((HERE / "requirements-frozen.txt").exists())
        provenance = json.loads((HERE / "requirements-source.json").read_bytes())
        self.assertEqual(provenance["status"], "HASH_ONLY_ORIGINAL_LOCK_PROVENANCE")
        self.assertTrue(provenance["original_bytes_private"])
        for path in HERE.rglob("*"):
            if path.is_file():
                self.assertNotIn(b"/" + b"Users/", path.read_bytes())

    def test_launch_contract_matches_exact_owned_chrome_source(self):
        manifest = json.loads((HERE / "manifest.json").read_bytes())
        repo = Path(__file__).resolve().parents[6]
        source = repo / "src/browser.rs"
        if source.is_file():
            raw = source.read_bytes()
            self.assertEqual(validate.sha(raw), manifest["owned_chrome_source_sha256"])
            launch = raw.decode().split("fn launch_with_headless(headless: bool)", 1)[1].split(".stdin(Stdio::null())", 1)[0]
            actual = re.findall(r'"(--[^"]+|about:blank)"', launch)
            self.assertEqual(actual, validate.chrome_arguments("owned-chrome", "{}")[1:])
        self.assertEqual(len(validate.chrome_arguments("owned-chrome", "owned-profile")), 13)

    def test_fixture_bytes_remain_the_verified_inert_page(self):
        tree = ast.parse((HERE / "probe.py").read_text())
        page, = [ast.literal_eval(node.value) for node in tree.body if isinstance(node, ast.Assign)
                 and any(isinstance(name, ast.Name) and name.id == "PAGE" for name in node.targets)]
        self.assertEqual(validate.sha(page), "eb60867572128d102007bd7cd49b0ac0398d98402ee51b7d6894afdb34501d97")

    def test_viewport_is_configured_only_on_the_mcp_child(self):
        tree = ast.parse((HERE / "probe.py").read_text())
        calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)
                 and isinstance(node.func, ast.Name) and node.func.id == "owned"]
        configured = [node for node in calls if any(item.arg == "child_environment" for item in node.keywords)]
        self.assertEqual(len(configured), 1)
        self.assertEqual(ast.literal_eval(configured[0].args[1]), "mcp")
        setting, = [item.value for item in configured[0].keywords if item.arg == "child_environment"]
        self.assertEqual(setting.func.id, "dict")
        self.assertEqual([(item.arg, ast.literal_eval(item.value)) for item in setting.keywords],
                         [("JEV_RA_VIEWPORT", "900x557")])

    def test_observation_methods_are_read_only_and_return_actual_values(self):
        tree = ast.parse((HERE / "probe.py").read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in ("page_witness", "browser_version_witness")]
        self.assertEqual(len(functions), 2)
        sent = []
        returned = {"value": "observed-only"}

        class Socket:
            def __enter__(self):
                return self

            def __exit__(self, *_args):
                return False

            def send(self, message):
                sent.append(json.loads(message))

            def recv(self, timeout):
                self.assert_timeout = timeout
                if sent[-1]["method"] == "Browser.getVersion":
                    return json.dumps({"id": 1, "result": returned})
                return json.dumps({"id": 1, "result": {"result": {"value": returned}}})

        endpoint = "ws://127.0.0.1:12345/devtools/page/owned"
        namespace = {"json": json, "urlsplit": urlsplit, "connect": lambda *_args, **_kwargs: Socket(),
                     "read_json": lambda _port, path: [{"url": "http://127.0.0.1:1/toy/", "webSocketDebuggerUrl": endpoint}]
                     if path == "/json/list" else {"webSocketDebuggerUrl": endpoint}}
        exec(compile(ast.Module(body=functions, type_ignores=[]), "observer-functions", "exec"), namespace)
        self.assertEqual(namespace["page_witness"](12345, "http://127.0.0.1:1/toy/"), returned)
        self.assertEqual(sent[-1]["method"], "Runtime.evaluate")
        expression = sent[-1]["params"]["expression"]
        for field in ("innerWidth", "innerHeight", "outerWidth", "outerHeight", "devicePixelRatio",
                      "navigator.language", "navigator.languages", "timeZone"):
            self.assertIn(field, expression)
        self.assertEqual(namespace["browser_version_witness"](12345), returned)
        self.assertEqual(sent[-1], {"id": 1, "method": "Browser.getVersion", "params": {}})

    def test_early_marker_has_fixed_visible_upload_location(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            workspace = Path(temp).resolve()
            with redirect_stdout(io.StringIO()):
                root = seal_evidence.initialize(workspace)
            self.assertEqual(root, workspace / "t19-jev-env-linux-evidence")
            marker = json.loads((root / "run-started.json").read_bytes())
            self.assertEqual(marker["source_commit"], validate.SOURCE)
            self.assertEqual(marker["status"], "STARTED_NATIVE_JEV_PROOF_PENDING")
            with self.assertRaises(FileExistsError), redirect_stdout(io.StringIO()):
                seal_evidence.initialize(workspace)

    def test_symlinked_upload_directory_is_rejected(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            workspace = Path(temp).resolve()
            (workspace / "elsewhere").mkdir()
            (workspace / "t19-jev-env-linux-evidence").symlink_to(workspace / "elsewhere")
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
        binary = "/tmp/jl.UNIT/extracted/chrome-linux64/chrome"
        raw = b'{"model":"unit-owned"}'
        request_hash = validate.sha(raw)
        files = {
            "run-started.json": {"evidence_path": str(root)},
            "native-host.json": {"system": "Linux", "machine": "x86_64", "ubuntu": "22.04", "uid": 1001,
                "github_run_attempt": 1, "github_job": validate.JOB, "source_commit": validate.SOURCE,
                "source_tree": validate.TREE, "github_run_id": 1, "github_sha": "unit"},
            "chrome-input.json": {"version": "160.0.8195.19", "sandbox_disabled": False,
                "download": {"sha256": validate.CHROME_ARCHIVE_SHA},
                "extracted": {"binary_sha256": validate.CHROME_BINARY_SHA, "binary": binary},
                "sha256_pins_checked_before_execution": True},
            "dependency-verification.json": {"status": "VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES",
                "jev_ra_wheel_sha256": validate.WHEEL_SHA,
                "installed": {"jev-ra": {"version": "0.2.8", "verified_python_files": 27, "sources_sha256": {
                    "jev_ra/config.py": "a19546e8e253f0ea2488e0c6774daf7cf698248fe568151661f2d8b45529369a",
                    "jev_ra/browser/session.py": "937d50f9533e9e97b9466d7fb594729fc702fba0a966c010265525b08b237045"}},
                              "browser-harness": {"version": "0.1.13", "verified_python_files": 10}}},
            "runtime-cleanup.json": {"runtime": "/tmp/jl.UNIT", "remaining_owned_processes": [],
                "runtime_removed": True, "user_registry_paths_read_or_written": False},
            "probe-command.json": {"exit_code": 0},
            "native-result.json": {"status": "PASS_ONE_NATIVE_JEV_MCP_OWNED_READ_ONLY_GOAL", "native_attempts": 1,
                "browser_version": "Chrome/160.0.8195.19", "chrome_binary_sha256": validate.CHROME_BINARY_SHA,
                "normal_sandbox": True, "chrome_args": validate.chrome_arguments(binary,"/tmp/jl.UNIT/c"),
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
        environment = {
            "schema_version": 1,
            "capture_phase": "after_browser_run_before_browser_close",
            "read_only_cdp_methods": ["Runtime.evaluate", "Browser.getVersion"],
            "settings_overrides_applied": True,
            "comparator_configuration": {"JEV_RA_VIEWPORT": "900x557", "scope": "mcp_child_only"},
            "diagnostic_launch_flags": [],
            "browser_get_version": {"protocolVersion": "1.3", "product": "Chrome/160.0.8195.19",
                                    "revision": "@unit", "userAgent": "unit-browser", "jsVersion": "unit-js"},
            "renderer": {"status": "Ready", "title": "Owned Jev readiness fixture",
                         "url": "http://127.0.0.1:1/toy/", "innerWidth": 900, "innerHeight": 557,
                         "outerWidth": 900, "outerHeight": 700, "devicePixelRatio": 1,
                         "language": "en-US", "languages": ["en-US", "en"], "timeZone": "UTC"},
            "unmeasured_effective_settings": ["fonts", "graphics_backend", "color_profile"],
        }
        environment["browser_get_version"] = json.loads((HERE / "db-environment-reference.json").read_bytes())["browser_get_version"]
        environment["reference_comparison"] = validate.compare_environment(environment)
        files["native-result.json"]["processes"] = [
            {"role": "chrome", "viewport_configuration": None},
            {"role": "daemon", "viewport_configuration": None},
            {"role": "mcp", "viewport_configuration": "900x557"}]
        files["browser-environment.json"] = environment
        files["native-result.json"]["browser_environment"] = copy.deepcopy(environment)
        tree = ast.parse((HERE / "probe.py").read_text())
        page, = [ast.literal_eval(node.value) for node in tree.body if isinstance(node, ast.Assign)
                 and any(isinstance(name, ast.Name) and name.id == "PAGE" for name in node.targets)]
        (root / "fixture.html").write_bytes(page)
        (root / "provider-request-1.json").write_bytes(raw)
        for name, value in files.items():
            (root / name).write_text(json.dumps(value) + "\n")
        return files

    def test_native_validator_checks_the_full_local_read_only_shape(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            root = Path(temp).resolve()
            self.synthetic_native_evidence(root)
            result = validate.validate(root)
            self.assertEqual(result["status"], "PASS_NATIVE_UBUNTU_JEV_MCP_COMPARATOR_READINESS")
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

    def test_native_validator_rejects_missing_or_changed_environment(self):
        for field, value in (("devicePixelRatio", True), ("innerWidth", -1),
                             ("timeZone", None), ("languages", [])):
            with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
                root = Path(temp).resolve()
                files = self.synthetic_native_evidence(root)
                files["browser-environment.json"]["renderer"][field] = value
                files["native-result.json"]["browser_environment"] = files["browser-environment.json"]
                for name in ("browser-environment.json", "native-result.json"):
                    (root / name).write_text(json.dumps(files[name]))
                with self.assertRaises(AssertionError):
                    validate.validate(root)
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            root = Path(temp).resolve()
            self.synthetic_native_evidence(root)
            (root / "browser-environment.json").unlink()
            with self.assertRaises(FileNotFoundError):
                validate.validate(root)

    def test_measured_mismatch_is_retained_and_rejected(self):
        with tempfile.TemporaryDirectory(prefix="jev-test-") as temp:
            root = Path(temp).resolve()
            files = self.synthetic_native_evidence(root)
            files["browser-environment.json"]["renderer"].update(innerWidth=880, innerHeight=612, devicePixelRatio=2)
            comparison = validate.compare_environment(files["browser-environment.json"])
            files["browser-environment.json"]["reference_comparison"] = comparison
            files["native-result.json"]["browser_environment"] = files["browser-environment.json"]
            for name in ("browser-environment.json", "native-result.json"):
                (root / name).write_text(json.dumps(files[name]))
            self.assertFalse(comparison["matches"])
            self.assertIn("innerWidth", comparison["mismatched_fields"])
            with self.assertRaisesRegex(AssertionError, "measured_environment_mismatch_retained"):
                validate.validate(root)
            self.assertEqual(json.loads((root / "browser-environment.json").read_text())["renderer"]["innerWidth"], 880)


if __name__ == "__main__":
    unittest.main()
