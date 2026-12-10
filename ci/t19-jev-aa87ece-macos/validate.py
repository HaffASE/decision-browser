"""Offline payload and actual native evidence validation for the Jev smoke."""
import argparse
import hashlib
import json
from pathlib import Path
import re


SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
CHROME_ARCHIVE_SHA = "37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b"
CHROME_BINARY_SHA = "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"
WHEEL_SHA = "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
FROZEN_REQUIREMENTS_SHA = "100f243ba45a5339eb0c9757d2c37d2ebe70817a4feefe455fd1ad8301c89b7a"
NORMALIZED_REQUIREMENTS_SHA = "9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835"
REF = "refs/heads/codex/t19-jev-aa87ece-macos-home-contrast-keyless-20261210"
JOB = "t19-jev-macos-arm64"
EVIDENCE_NAME = "t19-jev-macos-evidence"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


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


def normalize_direct_reference(original):
    lines = original.decode().splitlines(keepends=True)
    direct, = [line for line in lines if line.startswith("jev-ra @ file://")]
    assert direct.endswith(" \\\n")
    token = direct[:-3]
    assert token and original.count(token.encode()) == 1
    return original.replace(token.encode(), b"jev-ra==0.2.8", 1)


def handoff(payload):
    manifest = read(payload / "manifest.json")
    assert manifest["source_commit"] == SOURCE and manifest["source_tree"] == TREE
    assert manifest["chrome"]["archive_sha256"] == CHROME_ARCHIVE_SHA
    assert manifest["chrome"]["binary_sha256"] == CHROME_BINARY_SHA
    assert manifest["chrome"]["version"] == "160.0.8195.19"
    assert manifest["jev_ra_wheel_sha256"] == WHEEL_SHA
    assert manifest["jev_ra_version"] == "0.2.8" and manifest["browser_harness_version"] == "0.1.13"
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
    assert host["system"] == "Darwin" and host["machine"] == "arm64" and host["macos"]
    assert host["runner_os"] == "macOS" and host["runner_arch"] == "ARM64"
    assert host["runner_environment"] == "github-hosted"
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
    result = read(root / "native-result.json")
    assert result["status"] == "PASS_ONE_NATIVE_JEV_MCP_OWNED_READ_ONLY_GOAL"
    assert result["native_attempts"] == 1 and result["browser_version"] == "Chrome/160.0.8195.19"
    assert result["chrome_binary_sha256"] == CHROME_BINARY_SHA and result["normal_sandbox"] is True
    arguments = result["chrome_args"]
    assert len(arguments) == 10 and arguments[0] == chrome["extracted"]["binary"]
    assert arguments[1:6] == ["--headless=new", "--disable-background-networking", "--no-first-run",
                             "--no-default-browser-check",
                             "--remote-debugging-address=127.0.0.1"]
    assert arguments[6] == "--remote-debugging-port=0"
    cleanup = read(root / "runtime-cleanup.json")
    assert arguments[7] == "--user-data-dir=" + str(Path(cleanup["runtime"]) / "c")
    started = read(root / "run-started.json")
    assert arguments[8] == "--log-net-log=" + str(Path(started["evidence_path"]) / "chrome-netlog.json")
    assert arguments[-1] == "about:blank"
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
    return {"status": "PASS_NATIVE_MACOS_JEV_MCP_COMPARATOR_READINESS", "source_commit": SOURCE,
            "source_tree": TREE, "github_run_id": host["github_run_id"], "github_sha": host["github_sha"],
            "native_attempts": 1, "chrome_version": "160.0.8195.19", "jev_ra_version": "0.2.8",
            "browser_harness_version": "0.1.13", "fixture_get_count": len(result["fixture_gets"]),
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
