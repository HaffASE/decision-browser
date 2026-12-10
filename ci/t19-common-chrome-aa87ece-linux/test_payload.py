"""Offline archive, official-header and shared-probe readiness checks."""
import base64
import contextlib
from email.message import Message
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import stat
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("prepare_chrome", HERE / "prepare_chrome.py")
PREPARE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PREPARE)
from validate_probe import SOURCE, validate
import seal_evidence as SEAL


class Response(io.BytesIO):
    status = 200

    def __init__(self, body):
        super().__init__(body)
        self.url = PREPARE.URL
        self.headers = Message()
        self.headers["Content-Length"] = str(len(body))
        self.headers["Content-Type"] = "application/zip"
        self.headers["x-goog-generation"] = PREPARE.EXPECTED_GENERATION
        self.headers["ETag"] = PREPARE.EXPECTED_ETAG
        self.headers["x-goog-hash"] = "crc32c=" + PREPARE.EXPECTED_CRC32C
        self.headers["x-goog-hash"] = "md5=" + base64.b64encode(hashlib.md5(body, usedforsecurity=False).digest()).decode()

    def geturl(self):
        return self.url


class Opener:
    def __init__(self, response):
        self.response = response
        self.requests = []

    def open(self, request, timeout):
        self.requests.append(request)
        return self.response


def elf():
    data = bytearray(64)
    data[:6] = b"\x7fELF\x02\x01"
    data[18:20] = b"\x3e\x00"
    return bytes(data)


def archive(path, members=None):
    if members is None:
        members = [("chrome-linux64/chrome", elf(), stat.S_IFREG | 0o755)]
    with zipfile.ZipFile(path, "w") as output:
        for name, data, mode in members:
            entry = zipfile.ZipInfo(name)
            entry.external_attr = mode << 16
            output.writestr(entry, data)


class ArchiveTests(unittest.TestCase):
    def test_safe_elf_extraction_records_original_digest_and_bounds(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "chrome.zip"
            archive(source)
            receipt = PREPARE.extract(source, root / "runtime")
            self.assertEqual(receipt["format"], "ELF64_LSB_x86_64")
            self.assertEqual(receipt["binary_sha256"], hashlib.sha256(elf()).hexdigest())
            self.assertEqual(receipt["file_count"], 1)
            self.assertEqual(receipt["expanded_bytes"], 64)
            self.assertEqual(bytes.fromhex(receipt["elf_header_hex"]), elf())

    def test_absolute_parent_backslash_and_foreign_root_paths_reject(self):
        for name in ("/chrome-linux64/chrome", "chrome-linux64/../escape", "chrome-linux64\\escape", "other/chrome"):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                source = root / "bad.zip"
                archive(source, [(name, elf(), stat.S_IFREG | 0o755)])
                with self.assertRaises(AssertionError):
                    PREPARE.extract(source, root / "runtime")
                self.assertFalse((root / "runtime").exists())

    def test_symlink_setuid_and_duplicate_paths_reject(self):
        for variant in ("symlink", "setuid", "duplicate"):
            with self.subTest(variant=variant), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                source = root / "bad.zip"
                records = [("chrome-linux64/chrome", elf(), stat.S_IFREG | 0o755)]
                if variant == "symlink":
                    records.append(("chrome-linux64/alias", b"chrome", stat.S_IFLNK | 0o777))
                elif variant == "setuid":
                    records[0] = ("chrome-linux64/chrome", elf(), stat.S_IFREG | 0o4755)
                else:
                    records.append(("chrome-linux64/chrome/", b"", stat.S_IFDIR | 0o755))
                archive(source, records)
                with self.assertRaises(AssertionError):
                    PREPARE.extract(source, root / "runtime")

    def test_wrong_elf_architecture_and_expansion_bound_reject(self):
        for variant in ("architecture", "expansion"):
            with self.subTest(variant=variant), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                source = root / "bad.zip"
                binary = bytearray(elf())
                if variant == "architecture":
                    binary[18:20] = b"\xb7\x00"
                archive(source, [("chrome-linux64/chrome", bytes(binary), stat.S_IFREG | 0o755)])
                with patch.object(PREPARE, "MAX_EXPANDED", 63 if variant == "expansion" else PREPARE.MAX_EXPANDED):
                    with self.assertRaises(AssertionError):
                        PREPARE.extract(source, root / "runtime")


class DownloadTests(unittest.TestCase):
    def test_exact_google_headers_checksum_and_sha_are_recorded(self):
        body = b"owned offline archive fixture"
        expected = base64.b64encode(hashlib.md5(body, usedforsecurity=False).digest()).decode()
        response = Response(body)
        opener = Opener(response)
        with tempfile.TemporaryDirectory() as temp, patch.object(PREPARE, "EXPECTED_BYTES", len(body)), patch.object(PREPARE, "EXPECTED_MD5", expected):
            output = Path(temp) / "original.zip"
            result = PREPARE.download(output, opener)
            self.assertEqual(output.read_bytes(), body)
            self.assertEqual(result["sha256"], hashlib.sha256(body).hexdigest())
            self.assertTrue(result["google_md5_matches"])
            self.assertEqual(result["redirects"], 0)
            self.assertEqual(opener.requests[0].full_url, PREPARE.URL)
            self.assertNotIn("Authorization", dict(opener.requests[0].header_items()))

    def test_changed_generation_length_url_and_md5_reject(self):
        body = b"owned offline archive fixture"
        expected = base64.b64encode(hashlib.md5(body, usedforsecurity=False).digest()).decode()
        for variant in ("generation", "length", "url", "checksum"):
            with self.subTest(variant=variant), tempfile.TemporaryDirectory() as temp:
                response = Response(body)
                if variant == "generation":
                    response.headers.replace_header("x-goog-generation", "different")
                elif variant == "length":
                    response.headers.replace_header("Content-Length", "1")
                elif variant == "url":
                    response.url = "https://outside.invalid/archive.zip"
                else:
                    del response.headers["x-goog-hash"]
                    response.headers["x-goog-hash"] = "crc32c=" + PREPARE.EXPECTED_CRC32C
                    response.headers["x-goog-hash"] = "md5=" + "A" * 24
                with patch.object(PREPARE, "EXPECTED_BYTES", len(body)), patch.object(PREPARE, "EXPECTED_MD5", expected):
                    with self.assertRaises(AssertionError):
                        PREPARE.download(Path(temp) / "output.zip", Opener(response))

    def test_redirects_have_no_follow_path(self):
        self.assertIsNone(PREPARE.NoRedirect().redirect_request(None, None, None, None, None, None))


class MeasurementTests(unittest.TestCase):
    def values(self):
        digest = hashlib.sha256(elf()).hexdigest()
        raw = {"status":"PASS_NATIVE_OWNED_CFT160_FIXTURE", "source_commit":SOURCE,
               "browserRequestedVersion":PREPARE.VERSION, "host":{"system":"linux","architecture":"x64"},
               "chromeExecutableSha256":digest, "browserVersion":{"product":"Chrome/"+PREPARE.VERSION},
               "childEnvironmentKeys":["HOME","LANG","PATH","TMPDIR","TZ"],
               "settings":{"processLocalTimezone":"UTC","languageFlag":"en-US","outerWindow":{"width":900,"height":700}},
               "chromeExited":True, "profileRemoved":True, "preexistingChromePreserved":True,
               "ownedProfileProcessPidsRemaining":[], "modelCalls":0,"providerCalls":0,"paidCalls":0,
               "pairedScoredRuns":0,"addedInputCommands":0,"loopbackDiagnosticBeforeChrome":True,
               "chromeArgs":["--headless=new","--net-log-capture-mode=Default"],
               "commands":["Browser.getVersion","Page.enable","Network.enable","Page.navigate","Runtime.evaluate","Browser.close"],
               "fixtureUrl":"http://127.0.0.1:12345/fixture/",
               "fixtureRequests":[{"source":"browser","method":"GET","path":"/fixture/","status":200}],
               "observedTargetRequests":[{"method":"GET","url":"http://127.0.0.1:12345/fixture/"}],
               "measured":{"url":"http://127.0.0.1:12345/fixture/","readyState":"complete",
                           "marker":"owned-cft160-t19-readiness","headingVisible":True,
                           "navigatorLanguage":"en-US","languages":["en-US"],"timezone":"UTC",
                           "viewport":{"innerWidth":900,"innerHeight":653}},
               "draftEnvironmentMatch":{"navigatorLanguage":True,"timezone":True,"innerViewport":False}}
        chrome = {"status":"VERIFIED_OFFICIAL_LINUX_CHROME","version":PREPARE.VERSION,
                  "actual_version":"Google Chrome for Testing "+PREPARE.VERSION,
                  "download":{"url":PREPARE.URL,"bytes":PREPARE.EXPECTED_BYTES,"redirects":0,
                              "google_md5_matches":True,"tls":"default_https_validation","sha256":"a"*64,
                              "headers":{"x-goog-generation":PREPARE.EXPECTED_GENERATION,"etag":PREPARE.EXPECTED_ETAG}},
                  "extracted":{"elf_header_hex":elf().hex(),"binary_sha256":digest,
                               "files":{"chrome-linux64/chrome":{"sha256":digest}}}}
        host = {"system":"Linux","machine":"x86_64","ubuntu":"22.04","uid":1001,"github_run_attempt":1}
        return raw, chrome, {"exit_code":0}, host

    def test_observed_inner_viewport_is_retained_even_when_draft_differs(self):
        validate(*self.values())

    def test_false_viewport_claim_and_sandbox_flag_are_rejected(self):
        for variant in ("viewport", "sandbox", "input", "cleanup"):
            values = self.values()
            raw = values[0]
            if variant == "viewport":
                raw["draftEnvironmentMatch"]["innerViewport"] = True
            elif variant == "sandbox":
                raw["chromeArgs"].append("--no-sandbox")
            elif variant == "input":
                raw["commands"].append("Input.dispatchMouseEvent")
            else:
                raw["profileRemoved"] = False
            with self.subTest(variant=variant), self.assertRaises(AssertionError):
                validate(*values)

    def test_incomplete_native_result_stays_nonpassing_and_has_receipt(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "dom").mkdir()
            raw, chrome, command, host = self.values()
            raw.update(status="INCOMPLETE",error="CDP_TIMEOUT_Page.navigate")
            del raw["measured"]
            command["exit_code"] = 1
            for name,value in (("dom/raw.json",raw),("chrome-input.json",chrome),
                               ("probe-command.json",command),("native-host.json",host)):
                (root / name).write_text(json.dumps(value))
            output = subprocess.run([sys.executable,"-B",str(HERE/"validate_probe.py"),"--payload",str(HERE),"--evidence",str(root)],
                                    stdin=subprocess.DEVNULL,capture_output=True,text=True,timeout=10)
            self.assertEqual(output.returncode,1,output.stderr)
            receipt = json.loads(output.stdout)
            self.assertEqual(receipt["status"],"INCOMPLETE_NATIVE_LINUX_COMMON_CHROME_OWNED_FIXTURE")
            self.assertEqual(receipt["error"],"CDP_TIMEOUT_Page.navigate")
            self.assertIsNone(receipt["measured"])


class PackagingTests(unittest.TestCase):
    def complete(self, workspace):
        with contextlib.redirect_stdout(io.StringIO()):
            root = SEAL.initialize(workspace)
        (root / "dom").mkdir()
        (root / "dom/fixture.html").write_bytes(b"offline fixture")
        raw, chrome, command, host = MeasurementTests().values()
        raw["fixtureSha256"] = SEAL.digest(root / "dom/fixture.html")
        for name, value in (("dom/raw.json",raw),("chrome-input.json",chrome),
                            ("probe-command.json",command),("native-host.json",host),
                            ("node-runtime.json",{"node":"offline"}),
                            ("runtime-cleanup.json",{"profile_remaining":False})):
            (root / name).write_text(json.dumps(value))
        binding = json.loads((HERE / "probe-manifest.json").read_bytes())
        receipt = {"status":"PASS_NATIVE_LINUX_COMMON_CHROME_OWNED_FIXTURE",
                   "source_commit":SOURCE,"source_tree":SEAL.TREE,
                   "probe_sha256":binding["probe_sha256"],
                   "raw_receipt_sha256":SEAL.digest(root / "dom/raw.json"),
                   "archive_sha256":chrome["download"]["sha256"],
                   "binary_sha256":chrome["extracted"]["binary_sha256"]}
        (root / "verification.json").write_text(json.dumps(receipt))
        for name in ("probe.stdout", "probe.stderr", "runner.stderr"):
            (root / name).write_bytes(b"")
        return root

    def test_fixed_nonhidden_path_initial_marker_and_no_reuse(self):
        with tempfile.TemporaryDirectory() as temp, contextlib.redirect_stdout(io.StringIO()):
            workspace = Path(temp)
            root = SEAL.initialize(workspace)
            self.assertEqual(root, workspace.resolve() / "t19-native-evidence")
            self.assertEqual(json.loads((root / "run-started.json").read_text())["status"], "STARTED_NATIVE_PROOF_PENDING")
            with self.assertRaises(FileExistsError):
                SEAL.initialize(workspace)

    def test_full_offline_proof_seals_hashes_count_and_actual_measurement(self):
        with tempfile.TemporaryDirectory() as temp:
            root = self.complete(Path(temp))
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                self.assertEqual(SEAL.seal(Path(temp), 0), 0)
            receipt = json.loads((root / "evidence-status.json").read_text())
            self.assertEqual(receipt["status"], "VERIFIED_NATIVE_PROOF_READY_FOR_UPLOAD")
            self.assertEqual(receipt["evidence_file_count"], len([p for p in root.rglob("*") if p.is_file()]))
            self.assertEqual(receipt["observed_measured"]["viewport"]["innerHeight"], 653)
            stdout = json.loads(output.getvalue().split("T19_EVIDENCE_FINAL ")[1])
            self.assertEqual(stdout["inventory_sha256"],SEAL.digest(root / "SHA256SUMS"))
            for line in (root / "SHA256SUMS").read_text().splitlines():
                expected, name = line.split("  ", 1)
                self.assertEqual(expected,SEAL.digest(root / name))

    def test_missing_changed_or_failed_proof_cannot_turn_green(self):
        for variant in ("missing", "changed", "exit", "cleanup", "sandbox"):
            with self.subTest(variant=variant), tempfile.TemporaryDirectory() as temp:
                root = self.complete(Path(temp))
                if variant == "missing":
                    (root / "verification.json").unlink()
                elif variant == "changed":
                    (root / "dom/raw.json").write_text("{}")
                elif variant == "cleanup":
                    (root / "runtime-cleanup.json").write_text('{"profile_remaining":true}')
                elif variant == "sandbox":
                    raw = json.loads((root / "dom/raw.json").read_text())
                    raw["chromeArgs"].append("--no-sandbox")
                    (root / "dom/raw.json").write_text(json.dumps(raw))
                    receipt = json.loads((root / "verification.json").read_text())
                    receipt["raw_receipt_sha256"] = SEAL.digest(root / "dom/raw.json")
                    (root / "verification.json").write_text(json.dumps(receipt))
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(SEAL.seal(Path(temp), 1 if variant == "exit" else 0), 1)
                self.assertEqual(json.loads((root / "evidence-status.json").read_text())["status"], "INCOMPLETE_NATIVE_PROOF")

    def test_real_runner_early_host_failure_retains_marker_stderr_and_nonzero(self):
        with tempfile.TemporaryDirectory() as temp:
            workspace = Path(temp)
            driver = workspace / "ci/t19-common-chrome-aa87ece-linux"
            shutil.copytree(HERE,driver)
            event = workspace / "event.json"
            event.write_text("{}")
            tools = workspace / "tools"
            tools.mkdir()
            (tools / "python").symlink_to(sys.executable)
            environment = {"PATH":str(tools)+os.pathsep+os.environ["PATH"],"GITHUB_WORKSPACE":str(workspace),
                           "GITHUB_EVENT_PATH":str(event),"GITHUB_REPOSITORY":"offline-host-guard-reject"}
            output = subprocess.run(["bash",str(driver / "run.sh")],cwd=workspace,env=environment,
                                    capture_output=True,text=True,timeout=15)
            self.assertNotEqual(output.returncode,0)
            root = workspace / "t19-native-evidence"
            self.assertTrue((root / "run-started.json").is_file())
            self.assertIn("AssertionError",(root / "runner.stderr").read_text())
            self.assertIn("T19_EVIDENCE_FINAL",output.stdout)
            self.assertEqual(json.loads((root / "evidence-status.json").read_text())["status"], "INCOMPLETE_NATIVE_PROOF")
            self.assertFalse((root / "chrome-input.json").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
