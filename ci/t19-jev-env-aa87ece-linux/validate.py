"""Offline payload and actual native evidence validation for the Jev smoke."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re


SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
CHROME_ARCHIVE_SHA = "ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88"
CHROME_BINARY_SHA = "eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9"
WHEEL_SHA = "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
FROZEN_REQUIREMENTS_SHA = "100f243ba45a5339eb0c9757d2c37d2ebe70817a4feefe455fd1ad8301c89b7a"
NORMALIZED_REQUIREMENTS_SHA = "9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835"
REF = "refs/heads/codex/t19-jev-env-aa87ece-linux-viewport-match-keyless-20261210"
JOB = "t19-jev-env-linux-amd64"
EVIDENCE_NAME = "t19-jev-env-linux-evidence"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def chrome_arguments(binary, profile):
    return [str(binary), "--headless=new", "--remote-debugging-port=0",
            "--remote-debugging-address=127.0.0.1", "--user-data-dir=" + str(profile),
            "--no-first-run", "--no-default-browser-check", "--disable-background-networking",
            "--disable-component-update", "--disable-sync", "--metrics-recording-only",
            "--window-size=900,700", "about:blank"]


def compare_environment(environment):
    path = Path(__file__).resolve().parent / "db-environment-reference.json"
    reference = read(path)
    mismatches = [name for name, expected in reference["renderer"].items()
                  if environment["renderer"].get(name) != expected]
    mismatches.extend("browser_get_version." + name for name, expected in reference["browser_get_version"].items()
                      if environment["browser_get_version"].get(name) != expected)
    return {"reference_run_id": reference["github_run_id"], "reference_sha256": sha(path.read_bytes()),
            "matches": not mismatches, "mismatched_fields": mismatches,
            "uncompared_renderer_fields": reference["uncompared_renderer_fields"]}


def validate_environment(environment, fixture_url):
    assert environment["schema_version"] == 1
    assert environment["capture_phase"] == "after_browser_run_before_browser_close"
    assert environment["read_only_cdp_methods"] == ["Runtime.evaluate", "Browser.getVersion"]
    assert environment["settings_overrides_applied"] is True
    assert environment["comparator_configuration"] == {"JEV_RA_VIEWPORT": "900x557", "scope": "mcp_child_only"}
    assert environment["diagnostic_launch_flags"] == []
    browser = environment["browser_get_version"]
    assert set(browser) == {"protocolVersion", "product", "revision", "userAgent", "jsVersion"}
    assert browser["product"] == "Chrome/160.0.8195.19"
    assert all(isinstance(value, str) and 0 < len(value) <= 1024 for value in browser.values())
    renderer = environment["renderer"]
    assert set(renderer) == {"url", "title", "status", "innerWidth", "innerHeight", "outerWidth",
                             "outerHeight", "devicePixelRatio", "language", "languages", "timeZone"}
    assert renderer["url"] == fixture_url and renderer["status"] == "Ready"
    assert renderer["title"] == "Owned Jev readiness fixture"
    for name in ("innerWidth", "innerHeight", "outerWidth", "outerHeight"):
        assert type(renderer[name]) is int and 0 <= renderer[name] <= 16384
    assert type(renderer["devicePixelRatio"]) in (int, float)
    assert math.isfinite(renderer["devicePixelRatio"]) and renderer["devicePixelRatio"] > 0
    for name in ("language", "timeZone"):
        assert isinstance(renderer[name], str) and 0 < len(renderer[name]) <= 128
    languages = renderer["languages"]
    assert isinstance(languages, list) and 0 < len(languages) <= 32
    assert all(isinstance(value, str) and 0 < len(value) <= 128 for value in languages)
    assert environment["unmeasured_effective_settings"] == ["fonts", "graphics_backend", "color_profile"]
    assert environment["reference_comparison"] == compare_environment(environment)
    assert environment["reference_comparison"]["matches"] is True, "measured_environment_mismatch_retained"


def requirements(data):
    declarations = {}
    current = None
    for line in data.decode().splitlines():
        if not line:
            continue
        head = re.fullmatch(r"([A-Za-z0-9_-]+)==([A-Za-z0-9_.+-]+) \\", line)
        if head:
            name, version = head.groups()
            name = name.replace("_", "-").lower()
            assert name not in declarations
            declarations[name] = {"version": version, "sha256": []}
            current = name
            continue
        digest = re.fullmatch(r"    --hash=sha256:([a-f0-9]{64})(?: \\)?", line)
        assert digest and current is not None, "unpinned_requirement"
        declarations[current]["sha256"].append(digest.group(1))
    assert declarations and all(row["sha256"] for row in declarations.values())
    return declarations


def handoff(payload):
    manifest = read(payload / "manifest.json")
    assert manifest["source_commit"] == SOURCE and manifest["source_tree"] == TREE
    assert manifest["chrome"]["archive_sha256"] == CHROME_ARCHIVE_SHA
    assert manifest["chrome"]["binary_sha256"] == CHROME_BINARY_SHA
    assert manifest["chrome"]["version"] == "160.0.8195.19"
    assert manifest["jev_ra_wheel_sha256"] == WHEEL_SHA
    assert manifest["jev_ra_version"] == "0.2.8" and manifest["browser_harness_version"] == "0.1.13"
    assert manifest["owned_chrome_source_sha256"] == "88919b52b72bf9c8fdc807b5501adc9c5e805e969d7c6d13234999921958a83d"
    assert manifest["fixture_page_sha256"] == "eb60867572128d102007bd7cd49b0ac0398d98402ee51b7d6894afdb34501d97"
    assert manifest["runtime_contract"]["ref"] == REF and manifest["runtime_contract"]["job"] == JOB
    assert manifest["runtime_contract"]["output"] == "$GITHUB_WORKSPACE/" + EVIDENCE_NAME + "/"
    assert manifest["db_reference_file"] == "db-environment-reference.json"
    assert sha((payload / manifest["db_reference_file"]).read_bytes()) == manifest["db_reference_sha256"] == "54c3d183620100ff53e9f43702085f38b6e4974a2b5377c185d6b3bb8aa3ce8f"
    reference = read(payload / manifest["db_reference_file"])
    assert reference["source_commit"] == SOURCE and reference["source_tree"] == TREE
    assert reference["github_run_id"] == 48597515439
    assert reference["official_verification_sha256"] == "0ca116a912f21e51d720f543960bcd5cd8de901468c4ab629ca1009f8c2595eb"
    assert manifest["original_requirements_sha256"] == FROZEN_REQUIREMENTS_SHA
    assert manifest["requirements_source_receipt"] == "requirements-source.json"
    source = read(payload / "requirements-source.json")
    assert source["status"] == "HASH_ONLY_ORIGINAL_LOCK_PROVENANCE"
    assert source["original_lock_sha256"] == FROZEN_REQUIREMENTS_SHA
    assert source["normalized_lock_sha256"] == NORMALIZED_REQUIREMENTS_SHA
    assert source["distribution"] == "jev-ra" and source["version"] == "0.2.8"
    assert source["wheel_sha256"] == WHEEL_SHA and source["replaced_tokens"] == 1
    assert source["original_bytes_private"] is True
    normalized = (payload / "requirements-linux.txt").read_bytes()
    assert sha(normalized) == manifest["requirements_linux_sha256"] == NORMALIZED_REQUIREMENTS_SHA
    packages = requirements(normalized)
    assert packages["jev-ra"] == {"version": "0.2.8", "sha256": [WHEEL_SHA]}
    assert packages["browser-harness"]["version"] == "0.1.13"
    pins = read(payload / "payload-pins.json")
    assert pins["source_commit"] == SOURCE and pins["source_tree"] == TREE
    actual = {str(path.relative_to(payload)) for path in payload.rglob("*") if path.is_file()}
    assert actual == set(pins["files"]) | {"payload-pins.json"}
    for name, digest in pins["files"].items():
        path = payload / name
        assert path.is_file() and not path.is_symlink() and path.resolve().is_relative_to(payload.resolve())
        assert sha(path.read_bytes()) == digest, name
    return manifest


def validate(root):
    host = read(root / "native-host.json")
    assert host["system"] == "Linux" and host["machine"] == "x86_64" and host["ubuntu"] == "22.04"
    assert host["uid"] != 0 and host["github_run_attempt"] == 1 and host["github_job"] == JOB
    assert host["source_commit"] == SOURCE and host["source_tree"] == TREE
    chrome = read(root / "chrome-input.json")
    assert chrome["version"] == "160.0.8195.19" and chrome["sandbox_disabled"] is False
    assert chrome["download"]["sha256"] == CHROME_ARCHIVE_SHA
    assert chrome["extracted"]["binary_sha256"] == CHROME_BINARY_SHA
    assert chrome["sha256_pins_checked_before_execution"] is True
    deps = read(root / "dependency-verification.json")
    assert deps["status"] == "VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES"
    assert deps["jev_ra_wheel_sha256"] == WHEEL_SHA
    assert deps["installed"]["jev-ra"]["version"] == "0.2.8"
    assert deps["installed"]["browser-harness"]["version"] == "0.1.13"
    assert deps["installed"]["jev-ra"]["verified_python_files"] > 0
    assert deps["installed"]["browser-harness"]["verified_python_files"] > 0
    sources = deps["installed"]["jev-ra"]["sources_sha256"]
    assert sources["jev_ra/config.py"] == "a19546e8e253f0ea2488e0c6774daf7cf698248fe568151661f2d8b45529369a"
    assert sources["jev_ra/browser/session.py"] == "937d50f9533e9e97b9466d7fb594729fc702fba0a966c010265525b08b237045"
    result = read(root / "native-result.json")
    assert sha((root / "fixture.html").read_bytes()) == "eb60867572128d102007bd7cd49b0ac0398d98402ee51b7d6894afdb34501d97"
    assert result["status"] == "PASS_ONE_NATIVE_JEV_MCP_OWNED_READ_ONLY_GOAL"
    assert result["native_attempts"] == 1 and result["browser_version"] == "Chrome/160.0.8195.19"
    assert result["chrome_binary_sha256"] == CHROME_BINARY_SHA and result["normal_sandbox"] is True
    arguments = result["chrome_args"]
    cleanup = read(root / "runtime-cleanup.json")
    assert arguments == chrome_arguments(chrome["extracted"]["binary"], str(Path(cleanup["runtime"]) / "c"))
    environment = read(root / "browser-environment.json")
    validate_environment(environment, result["fixture_url"])
    assert environment == result["browser_environment"]
    assert [(item["role"], item["viewport_configuration"]) for item in result["processes"]] == [
        ("chrome", None), ("daemon", None), ("mcp", "900x557")]
    assert result["server_info"] == {"name": "jev-ra", "version": "0.2.8"}
    assert result["methods"] == ["initialize", "tools/list", "browser_open", "browser_run", "browser_close"]
    assert result["original_error"] is None
    assert result["page_witness"]["status"] == "Ready"
    assert result["page_witness"]["title"] == "Owned Jev readiness fixture"
    assert result["page_witness"]["url"] == result["fixture_url"]
    assert result["fixture_gets"] and any(row["path"] == "/toy/" for row in result["fixture_gets"])
    assert all(row["path"] in ("/toy/", "/favicon.ico") for row in result["fixture_gets"])
    assert result["fixture_effect_posts"] == [] and result["provider_errors"] == []
    assert result["browser_run"]["status"] == "done" and result["browser_run"]["reason"] == "goal_achieved"
    assert result["browser_run"]["decisions"] == 1 and result["browser_run"]["steps"] == []
    assert result["browser_close"]["ok"] is True and result["owned_target_closed"] is True
    calls = result["provider_http"]
    assert len(calls) == 1 and calls[0]["response_status"] == 200
    assert calls[0]["operation"] == "DONE" and calls[0]["goal"] == result["goal"]
    assert calls[0]["page_url"] == result["fixture_url"]
    assert calls[0]["sha256"] == sha((root / "provider-request-1.json").read_bytes())
    assert result["external_provider_calls"] == result["paid_calls"] == result["scored_t19_trials"] == 0
    assert result["owned_processes_remaining"] == []
    assert cleanup["remaining_owned_processes"] == [] and cleanup["runtime_removed"] is True
    assert cleanup["user_registry_paths_read_or_written"] is False
    assert read(root / "probe-command.json")["exit_code"] == 0
    return {"status": "PASS_NATIVE_UBUNTU_JEV_MCP_COMPARATOR_READINESS", "source_commit": SOURCE,
            "source_tree": TREE, "github_run_id": host["github_run_id"], "github_sha": host["github_sha"],
            "native_attempts": 1, "chrome_version": "160.0.8195.19", "jev_ra_version": "0.2.8",
            "browser_harness_version": "0.1.13", "environment": environment, "fixture_get_count": len(result["fixture_gets"]),
            "dummy_provider_http_count": len(calls), "external_provider_calls": 0,
            "paid_calls": 0, "scored_t19_trials": 0, "actual_paired_trials": 0}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", type=Path, required=True)
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    handoff(args.payload)
    if args.evidence is not None:
        print(json.dumps(validate(args.evidence), indent=2))


if __name__ == "__main__":
    main()
