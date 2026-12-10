"""Replay shared-host, build, fixture and measured browser-environment evidence."""

import argparse
import hashlib
import json
from pathlib import Path
import re


SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
REF = "refs/heads/codex/t19-shared-aa87ece-macos-keyless-20261210"
JOB = "t19-shared-macos-arm64"
EVIDENCE_NAME = "t19-shared-macos-evidence"
CHROME_VERSION = "160.0.8195.19"
CHROME_ARCHIVE_SHA = "37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b"
CHROME_BINARY_SHA = "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"
FIXTURE_SHA = "78e86135ab1f8047737eef6a76ecd1401b5274cb9f964cf4094c2124cc5c6fac"


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def read(path):
    assert path.is_file() and not path.is_symlink() and path.resolve(strict=True) == path.absolute()
    assert path.stat().st_size <= 8 * 1024 * 1024
    return json.loads(path.read_bytes())


def require(condition, code):
    if not condition:
        raise AssertionError(code)


def handoff(payload):
    require(not payload.is_symlink(), "payload_root_symlink")
    payload = payload.resolve(strict=True)
    pins = read(payload / "payload-pins.json")
    require(pins["source_commit"] == SOURCE and pins["source_tree"] == TREE, "payload_source_mismatch")
    paths = {str(path.relative_to(payload)) for path in payload.rglob("*") if path.is_file()}
    require(all(not path.is_symlink() for path in payload.rglob("*")), "payload_symlink")
    require(paths == set(pins["files"]) | {"payload-pins.json"}, "payload_inventory_mismatch")
    for name, expected in pins["files"].items():
        path = payload / name
        require(path.resolve(strict=True).is_relative_to(payload), "payload_path_escape")
        require(not path.is_symlink() and path.is_file() and sha(path) == expected, "payload_file_mismatch")
    require(sha(payload / "shared-fixture.html") == FIXTURE_SHA, "fixture_bytes_changed")
    return pins


def assess(root):
    """Return a failure record when one arm or its measured environment is incomplete."""
    receipt = {"status": "INCOMPLETE_SHARED_MACOS_READINESS", "source_commit": SOURCE, "source_tree": TREE,
               "actual_paired_trials": 0, "scored_t19_trials": 0, "full_T17": False,
               "paid_calls": 0, "external_provider_calls": 0, "checks": [], "errors": []}

    def check(name, action):
        try:
            value = action()
            receipt["checks"].append({"name": name, "status": "PASS"})
            return value
        except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
            code = str(error) if isinstance(error, AssertionError) else type(error).__name__
            receipt["checks"].append({"name": name, "status": "INCOMPLETE"})
            receipt["errors"].append({"check": name, "code": code})
            return None

    def host_check():
        host = read(root / "runner-host.json")
        started = read(root / "run-started.json")
        require(host["system"] == "Darwin" and host["machine"] == "arm64", "wrong_native_host")
        require(host["runner_os"] == "macOS" and host["runner_arch"] == "ARM64"
                and host["runner_environment"] == "github-hosted", "wrong_runner")
        require(host["python"] == "3.13.5" and host["uid"] != 0, "wrong_python_or_user")
        require(host["github_job"] == JOB and host["ref"] == REF and host["run_attempt"] == 1, "wrong_run_scope")
        require(host["source_commit"] == SOURCE and host["source_tree"] == TREE, "wrong_source")
        require(started["github_run_id"] == host["github_run_id"] and started["github_sha"] == host["github_sha"], "marker_host_mismatch")
        require(re.fullmatch(r"[a-f0-9]{40}", host["github_sha"]) is not None, "bad_transport_sha")
        return host

    host = check("one_native_host_and_run", host_check)
    if host is not None:
        receipt["github_run_id"] = host["github_run_id"]
        receipt["github_sha"] = host["github_sha"]

    def commands_check():
        commands = read(root / "commands.json")
        require([item["stage"] for item in commands] == ["build", "chrome", "db-observer-venv", "db-observer-install", "decision-browser", "jev-ra"], "wrong_stage_inventory")
        require(all(item["attempts"] == 1 and item["exit_code"] == 0 and item["state"] == "completed" for item in commands), "original_stage_failed_or_skipped")
        require(all(type(item["pid"]) is int and item["pid"] > 1 for item in commands), "stage_process_identity_missing")
        return commands

    check("six_original_stages", commands_check)

    def observer_install_check():
        lock = (Path(__file__).resolve().parent / "db_websockets_requirements.txt").read_text()
        require(re.findall(r"^([A-Za-z0-9_.-]+)==([A-Za-z0-9_.+-]+)", lock, re.M) == [("websockets", "15.0.1")], "wrong_observer_dependency")
        hashes = re.findall(r"--hash=sha256:([a-f0-9]{64})", lock)
        require(bool(hashes), "observer_dependency_unpinned")
        report = read(root / "db-observer-install.json")
        require(len(report["install"]) == 1, "unexpected_observer_dependency")
        installed = report["install"][0]
        require(installed["metadata"]["name"].lower() == "websockets" and installed["metadata"]["version"] == "15.0.1", "observer_dependency_version_mismatch")
        require(installed["download_info"]["archive_info"]["hashes"]["sha256"] in hashes, "observer_dependency_hash_mismatch")
        return report

    check("isolated_hash_pinned_db_observer", observer_install_check)

    def build_check():
        build = read(root / "build/build.json")
        require(build["status"] == "PASS" and build["smoke_pass"] is True, "hosted_build_or_smoke_failed")
        require(build["source_commit"] == SOURCE and build["source_tree"] == TREE, "build_source_mismatch")
        require(build["source_worktree_clean"] is True and build["private_paths_absent"] is True, "build_provenance_incomplete")
        require(build["archive_filename"] == "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz", "wrong_archive")
        require(all(re.fullmatch(r"[a-f0-9]{64}", build[key]) for key in ("binary_sha256", "archive_sha256")), "invalid_build_hash")
        manifest = build["bundle_manifest"]
        require(manifest["sha256"] == build["binary_sha256"] and manifest["target"] == "aarch64-apple-darwin"
                and manifest["version"] == "0.4.0", "bundle_manifest_mismatch")
        return build

    build = check("new_hosted_candidate_and_archive_smoke", build_check)

    def chrome_check():
        chrome = read(root / "chrome/chrome-input.json")
        require(chrome["version"] == CHROME_VERSION and chrome["sandbox_disabled"] is False, "wrong_chrome_version_or_sandbox")
        require(chrome["download"]["sha256"] == CHROME_ARCHIVE_SHA
                and chrome["extracted"]["binary_sha256"] == CHROME_BINARY_SHA, "wrong_chrome_bytes")
        require(chrome["sha256_pins_checked_before_execution"] is True, "chrome_pins_not_checked")
        return chrome

    check("single_pinned_chrome_input", chrome_check)
    realms, reported = {}, {}

    def realm_check(engine):
        realm = read(root / engine / "realm.json")
        reported[engine] = realm.get("status", "UNKNOWN")
        require(realm["engine"] == engine and realm["status"] == "PASS_NATIVE_REALM", "native_arm_incomplete")
        require(realm["chrome_sha256"] == CHROME_BINARY_SHA and realm["chrome_version"] == CHROME_VERSION, "arm_chrome_mismatch")
        require(realm["viewport"] == {"inner_width": 900, "inner_height": 557, "device_pixel_ratio": 1}, "measured_layout_mismatch")
        require(type(realm["viewport"]["inner_width"]) is int and type(realm["viewport"]["inner_height"]) is int
                and type(realm["viewport"]["device_pixel_ratio"]) in (int, float), "invalid_measured_layout_type")
        require(realm["timezone"] == "UTC", "measured_timezone_mismatch")
        require(isinstance(realm["navigator_language"], str) and bool(realm["navigator_language"]), "language_missing")
        require(isinstance(realm["navigator_languages"], list) and bool(realm["navigator_languages"])
                and all(isinstance(item, str) and item for item in realm["navigator_languages"]), "languages_missing")
        require(realm["fixture_sha256"] == FIXTURE_SHA and realm["fixture_ready"] is True, "fixture_witness_mismatch")
        require(type(realm["fixture_gets"]) is int and realm["fixture_gets"] > 0, "fixture_get_missing")
        require(realm["cleanup_verified"] is True, "arm_cleanup_unverified")
        require(host is not None and str(realm["github_run_id"]) == str(host["github_run_id"])
                and realm["github_job"] == JOB, "arm_host_run_mismatch")
        require(realm.get("paid_calls", 0) == 0 and realm.get("external_provider_calls", 0) == 0, "unexpected_paid_or_external_call")
        if engine == "decision-browser":
            require(build is not None, "build_evidence_missing")
            require(realm["binary_sha256"] == build["binary_sha256"]
                    and realm["build_proof_sha256"] == sha(root / "build/build.json"), "installed_binary_build_mismatch")
        realms[engine] = realm
        return realm

    for engine in ("decision-browser", "jev-ra"):
        check(engine + "_original_native_realm", lambda engine=engine: realm_check(engine))

    def equality_check():
        require(set(realms) == {"decision-browser", "jev-ra"}, "both_original_realms_required")
        left, right = (realms[engine] for engine in ("decision-browser", "jev-ra"))
        fields = ("chrome_sha256", "chrome_version", "viewport", "navigator_language", "navigator_languages", "timezone", "fixture_sha256")
        require(all(left[field] == right[field] for field in fields), "measured_realms_differ")
        return {field: left[field] for field in fields}

    matched = check("measured_common_environment", equality_check)

    def cleanup_check():
        cleanup = read(root / "shared-cleanup.json")
        require(cleanup["owner_identity_verified"] is True and cleanup["remaining_owned_processes"] == [], "shared_processes_remain")
        require(cleanup["runtime_removed"] is True and cleanup["candidate_removed"] is True, "shared_runtime_or_candidate_remains")
        return cleanup

    check("shared_cleanup", cleanup_check)
    if not receipt["errors"]:
        receipt["status"] = "PASS_SHARED_MACOS_READINESS_ENVIRONMENT"
        receipt["matched_environment"] = matched
        receipt["build_binary_sha256"] = build["binary_sha256"]
        receipt["build_archive_sha256"] = build["archive_sha256"]
    receipt["realm_statuses"] = {engine: realms[engine]["status"] if engine in realms else "INCOMPLETE"
                                for engine in ("decision-browser", "jev-ra")}
    receipt["reported_realm_statuses"] = reported
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--payload", required=True, type=Path)
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    handoff(args.payload)
    if args.evidence is None:
        print(json.dumps({"status": "PASS_SHARED_PAYLOAD"}))
        return 0
    result = assess(args.evidence.resolve(strict=True))
    print(json.dumps(result, indent=2))
    return 0 if result["status"] == "PASS_SHARED_MACOS_READINESS_ENVIRONMENT" else 1


if __name__ == "__main__":
    raise SystemExit(main())
