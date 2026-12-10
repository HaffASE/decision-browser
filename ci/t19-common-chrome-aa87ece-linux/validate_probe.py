"""Check exact shared probe binding and native Linux Chrome observations."""
import argparse
import hashlib
import json
from pathlib import Path
import re
from urllib.parse import urlsplit

from prepare_chrome import EXPECTED_BYTES, EXPECTED_ETAG, EXPECTED_GENERATION, ROOT, URL, VERSION

SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"


def handoff(payload):
    manifest = payload / "probe-manifest.json"
    if not manifest.is_file() or manifest.is_symlink():
        raise ValueError("shared_dom_probe_handoff_pending")
    value = json.loads(manifest.read_bytes())
    assert value["status"] == "SHARED_PROBE_FROZEN" and value["source_commit"] == SOURCE
    assert value["source_tree"] == TREE and value["browser_version"] == VERSION
    script = payload / "owned-fixture-probe.mjs"
    assert script.is_file() and not script.is_symlink() and script.stat().st_size <= 256 * 1024
    assert hashlib.sha256(script.read_bytes()).hexdigest() == value["probe_sha256"]
    return value


def validate(raw, chrome, command, host):
    assert raw["status"] == "PASS_NATIVE_OWNED_CFT160_FIXTURE"
    assert raw["source_commit"] == SOURCE and raw["browserRequestedVersion"] == VERSION
    assert host["system"] == "Linux" and host["machine"] == "x86_64" and host["ubuntu"] == "22.04"
    assert host["uid"] != 0 and host["github_run_attempt"] == 1
    assert raw["host"] == {"system": "linux", "architecture": "x64"}
    assert chrome["status"] == "VERIFIED_OFFICIAL_LINUX_CHROME" and chrome["version"] == VERSION
    assert chrome["actual_version"] == "Google Chrome for Testing " + VERSION
    downloaded = chrome["download"]
    assert downloaded["url"] == URL and downloaded["bytes"] == EXPECTED_BYTES and downloaded["redirects"] == 0
    assert downloaded["google_md5_matches"] is True and downloaded["tls"] == "default_https_validation"
    assert re.fullmatch(r"[a-f0-9]{64}", downloaded["sha256"])
    assert downloaded["headers"]["x-goog-generation"] == EXPECTED_GENERATION
    assert downloaded["headers"]["etag"] == EXPECTED_ETAG
    extracted = chrome["extracted"]
    header = bytes.fromhex(extracted["elf_header_hex"])
    assert len(header) == 64 and header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\x3e\x00"
    assert raw["chromeExecutableSha256"] == extracted["binary_sha256"] == extracted["files"][ROOT + "/chrome"]["sha256"]
    assert raw["browserVersion"]["product"].endswith("/" + VERSION)
    assert command["exit_code"] == 0
    assert raw["childEnvironmentKeys"] == ["HOME", "LANG", "PATH", "TMPDIR", "TZ"]
    assert raw["settings"] == {"processLocalTimezone": "UTC", "languageFlag": "en-US", "outerWindow": {"width": 900, "height": 700}}
    assert raw["chromeExited"] and raw["profileRemoved"] and raw["preexistingChromePreserved"]
    assert raw["ownedProfileProcessPidsRemaining"] == []
    assert raw["modelCalls"] == raw["providerCalls"] == raw["paidCalls"] == raw["pairedScoredRuns"] == raw["addedInputCommands"] == 0
    assert raw["loopbackDiagnosticBeforeChrome"] is True
    forbidden = ("--no-sandbox", "--disable-setuid-sandbox", "--ignore-certificate-errors", "--disable-web-security")
    assert not any(flag.startswith(forbidden) for flag in raw["chromeArgs"])
    assert "--net-log-capture-mode=Default" in raw["chromeArgs"]
    assert set(raw["commands"]) <= {"Browser.getVersion", "Page.enable", "Network.enable", "Page.navigate", "Runtime.evaluate", "Browser.close"}
    target = urlsplit(raw["fixtureUrl"])
    assert target.scheme == "http" and target.hostname == "127.0.0.1" and target.path == "/fixture/"
    browser_requests = [request for request in raw["fixtureRequests"] if request["source"] == "browser"]
    assert any(request["method"] == "GET" and request["path"] == "/fixture/" and request["status"] == 200 for request in browser_requests)
    for request in raw["observedTargetRequests"]:
        parsed = urlsplit(request["url"])
        assert request["method"] == "GET" and (parsed.scheme, parsed.netloc) == (target.scheme, target.netloc)
    measured = raw["measured"]
    assert measured["url"] == raw["fixtureUrl"] and measured["readyState"] == "complete"
    assert measured["marker"] == "owned-cft160-t19-readiness" and measured["headingVisible"]
    assert isinstance(measured["navigatorLanguage"], str) and measured["navigatorLanguage"]
    assert isinstance(measured["languages"], list) and measured["languages"]
    assert isinstance(measured["timezone"], str) and measured["timezone"]
    viewport = measured["viewport"]
    assert type(viewport["innerWidth"]) is int and type(viewport["innerHeight"]) is int
    assert viewport["innerWidth"] > 0 and viewport["innerHeight"] > 0
    assert raw["draftEnvironmentMatch"] == {
        "navigatorLanguage": measured["navigatorLanguage"] == "en-US",
        "timezone": measured["timezone"] == "UTC",
        "innerViewport": viewport["innerWidth"] == 900 and viewport["innerHeight"] == 700,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", type=Path, required=True)
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--handoff-only", action="store_true")
    args = parser.parse_args()
    binding = handoff(args.payload)
    if args.handoff_only:
        print(json.dumps({"status": "VERIFIED_SHARED_DOM_PROBE_HANDOFF", "probe_sha256": binding["probe_sha256"]}))
        return
    assert args.evidence is not None
    root = args.evidence
    raw = json.loads((root / "dom/raw.json").read_bytes())
    chrome = json.loads((root / "chrome-input.json").read_bytes())
    command = json.loads((root / "probe-command.json").read_bytes())
    host = json.loads((root / "native-host.json").read_bytes())
    if raw.get("status") != "PASS_NATIVE_OWNED_CFT160_FIXTURE" or command["exit_code"] != 0:
        print(json.dumps({"status": "INCOMPLETE_NATIVE_LINUX_COMMON_CHROME_OWNED_FIXTURE",
                          "source_commit": SOURCE, "source_tree": TREE, "requested_version": VERSION,
                          "raw_status": raw.get("status"), "error": raw.get("error"),
                          "probe_exit_code": command["exit_code"], "browser_version": raw.get("browserVersion"),
                          "measured": raw.get("measured"), "host": host,
                          "chrome_exited": raw.get("chromeExited"), "profile_removed": raw.get("profileRemoved"),
                          "archive_sha256": chrome["download"]["sha256"],
                          "binary_sha256": chrome["extracted"]["binary_sha256"],
                          "raw_receipt_sha256": hashlib.sha256((root / "dom/raw.json").read_bytes()).hexdigest(),
                          "probe_sha256": binding["probe_sha256"], "paid_calls": 0, "scored_runs": 0},
                         indent=2, sort_keys=True))
        raise SystemExit(1)
    validate(raw, chrome, command, host)
    assert hashlib.sha256((root / "dom/fixture.html").read_bytes()).hexdigest() == raw["fixtureSha256"]
    print(json.dumps({"status": "PASS_NATIVE_LINUX_COMMON_CHROME_OWNED_FIXTURE",
                      "source_commit": SOURCE, "source_tree": TREE, "version": VERSION,
                      "actual_browser_version": raw["browserVersion"], "measured": raw["measured"],
                      "draft_environment_match": raw["draftEnvironmentMatch"], "host": host,
                      "archive_sha256": chrome["download"]["sha256"], "archive_bytes": chrome["download"]["bytes"],
                      "binary_sha256": chrome["extracted"]["binary_sha256"],
                      "raw_receipt_sha256": hashlib.sha256((root / "dom/raw.json").read_bytes()).hexdigest(),
                      "probe_sha256": binding["probe_sha256"], "paid_calls": 0, "scored_runs": 0},
                     indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
