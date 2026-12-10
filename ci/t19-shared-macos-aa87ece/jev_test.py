"""Offline checks only: no browser, daemon, provider, installation or network."""
import copy
import hashlib
from pathlib import Path
import unittest
from unittest.mock import patch

import jev_probe
import jev_run
from jev_support import REQUIREMENTS_SHA, WHEEL_SHA, requirements


class JevContractTests(unittest.TestCase):
    def test_complete_frozen_lock_and_provider_versions(self):
        data = Path(__file__).with_name("jev_requirements.txt").read_bytes()
        self.assertEqual(hashlib.sha256(data).hexdigest(), REQUIREMENTS_SHA)
        pins = requirements(data)
        self.assertEqual(pins["jev-ra"], {"version": "0.2.8", "sha256": [WHEEL_SHA]})
        self.assertEqual(pins["browser-harness"]["version"], "0.1.13")
        self.assertGreater(len(pins), 20)

    def test_reject_unpinned_or_duplicate_dependency(self):
        for data in (b"jev-ra>=0.2.8\n", b"jev-ra==0.2.8 \\\n",
                     b"x==1 \\\n    --hash=sha256:" + b"a" * 64 + b"\nx==1 \\\n    --hash=sha256:" + b"a" * 64 + b"\n"):
            with self.subTest(data=data), self.assertRaises(AssertionError):
                requirements(data)

    def test_home_omission_is_chrome_scoped(self):
        parent = {"HOME": "/tmp/owned/h", "TMPDIR": "/tmp/owned/t", "TZ": "UTC", "PATH": "/bin"}
        before = dict(parent)
        self.assertEqual(jev_probe.chrome_environment(parent), {key: value for key, value in parent.items() if key != "HOME"})
        self.assertEqual(parent, before)

    def test_actual_shared_fixture_is_static_and_ready(self):
        jev_probe.validate_fixture(Path(__file__).with_name("shared-fixture.html").read_bytes())

    def test_reject_missing_ready_and_active_fixture(self):
        fixture = b'<title>Owned shared fixture</title><main id="status">Ready</main>'
        for data in (fixture.replace(b"Ready", b"Pending"), fixture + b"<script>1</script>",
                     fixture + b'<meta http-equiv="refresh" content="0;url=https://example.org">'):
            with self.subTest(data=data), self.assertRaises(AssertionError):
                jev_probe.validate_fixture(data)

    def test_measurements_require_actual_complete_visible_page(self):
        url = "http://127.0.0.1:9001/toy/"
        complete = {"url": url, "title": "Owned shared fixture", "status": "Ready", "visible": True,
                    "readyState": "complete", "navigator_language": "en-US", "navigator_languages": ["en-US", "en"],
                    "intl_locale": "en-US", "timezone": "UTC",
                    "viewport": {"inner_width": 900, "inner_height": 557, "device_pixel_ratio": 1}}
        jev_probe.validate_witness(complete, url)
        for key, value in (("url", "about:blank"), ("status", "Pending"), ("visible", False),
                           ("readyState", "loading"), ("navigator_languages", []), ("timezone", ""),
                           ("viewport", {"inner_width": 0, "inner_height": 557, "device_pixel_ratio": 1})):
            invalid = copy.deepcopy(complete)
            invalid[key] = value
            with self.subTest(key=key), self.assertRaises(AssertionError):
                jev_probe.validate_witness(invalid, url)

    def test_host_gate_accepts_exact_hosted_job_only(self):
        environment = {"RUNNER_OS": "macOS", "RUNNER_ARCH": "ARM64", "RUNNER_ENVIRONMENT": "github-hosted",
                       "GITHUB_REF": "refs/heads/codex/t19-shared-aa87ece-macos-keyless-20261210",
                       "GITHUB_JOB": "t19-shared-macos-arm64", "GITHUB_RUN_ATTEMPT": "1", "GITHUB_RUN_ID": "123"}
        with patch.object(jev_run.platform, "system", return_value="Darwin"), \
             patch.object(jev_run.platform, "machine", return_value="arm64"), \
             patch.object(jev_run.os, "getuid", return_value=501), \
             patch.object(jev_run.sys, "version_info", (3, 13, 5)):
            jev_run.host_gate(environment)
            for key, value in (("GITHUB_REF", "refs/heads/main"), ("GITHUB_JOB", "other"),
                               ("GITHUB_RUN_ATTEMPT", "2"), ("RUNNER_ENVIRONMENT", "self-hosted")):
                invalid = dict(environment, **{key: value})
                with self.subTest(key=key), self.assertRaises(AssertionError):
                    jev_run.host_gate(invalid)


if __name__ == "__main__":
    unittest.main()
