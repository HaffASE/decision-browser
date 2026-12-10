"""Offline replay of six original native macOS hard-limit controls; no scored trials."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import shlex
from urllib.parse import urlsplit

import verify_wall
import verify_wire

SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
REF = "refs/heads/codex/t19-macos-limits-aa87ece-keyless-20261210"
JOB = "t19-shared-macos-arm64"
EVIDENCE_NAME = "t19-macos-limits-evidence"
CHROME_VERSION = "160.0.8195.19"
CHROME_ARCHIVE_SHA = "37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b"
CHROME_BINARY_SHA = "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"
WHEEL_SHA = "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
LOCK_SHA = "9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835"
DB_LOCK_SHA = "a629e0ddcf2539639d544d75442454ec3e9f3c4f0d00d7a6707d76937498fcfa"
LIMITS = {"max_steps": 24, "max_provider_calls": 12, "max_seconds": 75, "max_input_bytes": 131072}
CASE_NAMES = tuple(engine + "-" + mode for mode in ("wall75", "attempts", "bytes")
                   for engine in ("decision-browser", "jev-ra"))
STAGES = ("build", "chrome", "db-observer-venv", "db-observer-install", *CASE_NAMES)
PRIMITIVE_PINS = {
    "deadline_case.py": "3651acc0d6fa06244dfb399d33dde540cb71c95974072e87b788257d7853291a",
    "wire_cap_case.py": "0de63d04825ea9879e88ef22abac5a2696e03c11570d65aa7cbb79b83b58be54",
    "supervisor.py": "83a4c55a1ea426df1c2b8d3ac88e85beb6f9cfd6f702f9c2acc225b8db7488ae",
    "wire_limiter.py": "3b98cae960cb0647602ef23625eeae114662278cc688c87f995487352215c8e4",
}
REQUIRED_FILES = {*PRIMITIVE_PINS, "validate_limits.py", "verify_wall.py", "verify_wire.py", "test_limits.py",
                  "shared_runner.py", "run.sh", "seal_evidence.py", "build_candidate.py", "prepare_pinned_chrome.py", "prepare_chrome.py",
                  "db_probe.py", "db_support.py", "db_mcp.py", "db_observer.py", "db_websockets_requirements.txt",
                  "jev_run.py", "jev_probe.py", "jev_support.py", "jev_mcp.py", "jev_install.py", "jev_requirements.txt"}
SOURCE_PINS = {
    "jev_ra/agent.py": "3a88cb3f86a411a3e620391750a0ac36ff5ed2aaa0984ceefc01fa9abb4a65c4",
    "jev_ra/config.py": "a19546e8e253f0ea2488e0c6774daf7cf698248fe568151661f2d8b45529369a",
    "jev_ra/decide/client.py": "6f2009d564591ef95117cac9236de7d2104358d5dabd2028bd4a01548e025c49",
    "jev_ra/decide/policy.py": "0e91249be5acbb6bf7e6bc845b125f0b0315c1598da50d12198a3d9ac1855006",
    "jev_ra/browser/actions.py": "82c8922e68028c7a97e53410bf4f407ab993a93bf6e176d6e81f1579fec1a3d4",
}


def require(condition, code):
    if not condition:
        raise AssertionError(code)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    require(path.is_file() and not path.is_symlink() and path.resolve(strict=True) == path.absolute(), "proof_path_or_symlink")
    require(path.stat().st_size <= 8 * 1024 * 1024, "proof_json_oversized")
    return json.loads(path.read_bytes())


def handoff(payload):
    require(not payload.is_symlink(), "payload_root_symlink")
    payload = payload.resolve(strict=True)
    pins = read(payload / "payload-pins.json")
    require(pins["source_commit"] == SOURCE and pins["source_tree"] == TREE, "payload_source_mismatch")
    require(REQUIRED_FILES.issubset(pins["files"]), "required_payload_entrypoint_missing")
    paths = list(payload.rglob("*"))
    require(all(not path.is_symlink() for path in paths), "payload_symlink")
    require({str(path.relative_to(payload)) for path in paths if path.is_file()}
            == set(pins["files"]) | {"payload-pins.json"}, "payload_inventory_mismatch")
    for name, expected in pins["files"].items():
        path = payload / name
        require(not Path(name).is_absolute() and ".." not in Path(name).parts
                and path.resolve(strict=True).is_relative_to(payload), "payload_path_escape")
        require(path.is_file() and re.fullmatch(r"[a-f0-9]{64}", expected) and sha(path) == expected, "payload_file_mismatch")
    for name, expected in PRIMITIVE_PINS.items():
        require(pins["files"].get(name) == expected, "changed_verified_primitive:" + name)
    require(sha(payload / "jev_requirements.txt") == LOCK_SHA, "jev_dependency_lock_changed")
    require(sha(payload / "db_websockets_requirements.txt") == DB_LOCK_SHA, "db_observer_dependency_lock_changed")
    return pins


def loopback(url):
    parsed = urlsplit(url)
    require(parsed.scheme == "http" and parsed.hostname == "127.0.0.1" and parsed.port
            and parsed.username is None and parsed.password is None and not parsed.query and not parsed.fragment,
            "fixture_url_not_owned_loopback")
    return parsed


def original_case(root, engine, mode, build, host):
    """Replay retained Linux affirmative guards, then bind the actual Mac renderer."""
    native = read(root / "native-case.json")
    independent = read(root / "independent-case.json")
    primitive = root / ("deadline-case.json" if mode == "wall75" else "wire-cap-case.json")
    require((root / "independent-case.json").read_bytes() == primitive.read_bytes(), "independent_case_not_exact_auto_receipt")
    require(all(not path.is_symlink() for path in root.rglob("*")), "case_proof_symlink")
    if mode == "wall75":
        result = verify_wall.validate_case(root, engine, build["binary_sha256"] if build else None, CHROME_BINARY_SHA)
        replay_wall_meter(root, independent)
        complete = True
        status = result["status"]
    else:
        result = verify_wire.validate_case(root, engine, mode, build["binary_sha256"] if build else None, CHROME_BINARY_SHA)
        complete = result["classification"]["complete"] is True
        status = result["classification"]["status"]
    browser = browser_case(root, native, independent, engine, mode)
    case_scope(root, native, engine, mode, host, build)
    if engine == "jev-ra":
        dependency_case(root)
    else:
        require(build is not None, "same_run_build_missing")
        installed = read(root / "installed.json")
        require(installed["installed_sha256"] == build["binary_sha256"], "same_run_installed_binary_mismatch")
        request = read(root / "request.json")
        from deadline_case import GOAL as WALL_GOAL
        from wire_cap_case import GOAL as WIRE_GOAL
        require(request["goal"] == (WALL_GOAL if mode == "wall75" else WIRE_GOAL), "native_goal_mismatch")
    return {"name": engine + "-" + mode, "engine": engine, "case": mode, "complete": complete,
            "status": status, "proof": result, "browser_environment": browser}


def case_scope(root, native, engine, mode, host, build):
    require(host is not None, "original_case_host_missing")
    if engine == "decision-browser":
        venue = read(root / "host.json")
        require(venue["system"] == "Darwin" and venue["machine"] == "arm64" and venue["python"] == "3.13.5"
                and venue["github_run_id"] == host["github_run_id"] and venue["github_job"] == JOB
                and venue["github_ref"] == REF and venue["github_sha"] == host["github_sha"], "db_original_host_mismatch")
        require(build is not None and (root / "build-proof.json").read_bytes() == (root.parents[1] / "build/build.json").read_bytes(),
                "db_build_proof_not_same_run_bytes")
        build_sha = sha(root / "build-proof.json")
        installed = read(root / "installed.json")
        require(native["source_commit"] == installed["source_commit"] == SOURCE
                and native["source_tree"] == installed["source_tree"] == TREE
                and native["build_proof_sha256"] == installed["build_proof_sha256"] == build_sha
                and installed["archive_sha256"] == build["archive_sha256"]
                and native["binary_sha256"] == installed["installed_sha256"] == build["binary_sha256"], "db_installed_build_link_mismatch")
        cleanup = read(root / "cleanup.json")
        require(native["cleanup"] == cleanup and cleanup["scratch_removed"] is True
                and cleanup["profiles_remaining"] == cleanup["owned_processes_remaining"] == cleanup["errors"] == []
                and cleanup["user_registries_accessed"] is False, "db_scoped_cleanup_proof_missing")
        ownership = read(root / "ownership.json")
        marker = {key: ownership[key] for key in ("path", "uid", "device", "inode")}
        require(marker["path"] == native["owned_runtime"] and marker["uid"] == host["uid"]
                and all(type(marker[key]) is int and marker[key] > 0 for key in ("device", "inode"))
                and hashlib.sha256((json.dumps(marker, indent=2) + "\n").encode()).hexdigest() == ownership["marker_sha256"],
                "db_case_ownership_identity_missing")
    else:
        venue = read(root / "native-host.json")
        require(venue["system"] == "Darwin" and venue["machine"] == "arm64" and venue["python"] == "3.13.5"
                and venue["engine"] == engine and venue["case"] == mode, "jev_original_host_mismatch")
        for key, expected in {"GITHUB_RUN_ID": str(host["github_run_id"]), "GITHUB_JOB": JOB, "GITHUB_REF": REF,
                              "GITHUB_RUN_ATTEMPT": "1", "RUNNER_OS": "macOS", "RUNNER_ARCH": "ARM64",
                              "RUNNER_ENVIRONMENT": "github-hosted"}.items():
            require(venue[key] == expected, "jev_original_venue_mismatch")
        provenance = read(root / "case-provenance.json")
        require(provenance["case"] == mode and provenance["chrome_sha256"] == CHROME_BINARY_SHA
                and provenance["native_case_sha256"] == sha(root / "native-case.json")
                and provenance["dependency_verification_sha256"] == sha(root / "dependencies/dependency-verification.json")
                and provenance["probe_sha256"] == sha(Path(__file__).resolve().parent / "jev_probe.py")
                and provenance["runner_error"] is None and provenance["native_probe_exit_code"] == 0
                and provenance["cleanup_verified"] is True, "jev_original_provenance_link_mismatch")
        require(all(provenance["venue"][key] == venue[key] for key in provenance["venue"])
                and set(provenance["venue"]) == {"RUNNER_OS", "RUNNER_ARCH", "RUNNER_ENVIRONMENT", "GITHUB_REF", "GITHUB_JOB", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"},
                "jev_provenance_venue_mismatch")
        cleanup = read(root / "runtime-cleanup.json")
        require(cleanup["runtime"] == native["owned_runtime"] and cleanup["runtime_removed"] is True
                and cleanup["dependency_runtime_removed"] is True and cleanup["remaining_owned_processes"] == []
                and cleanup["owner_identity_verified"] is True and cleanup["cleanup_verified"] is True
                and cleanup["user_registry_paths_read_or_written"] is False, "jev_scoped_cleanup_proof_missing")
        ownership = read(root / "runtime-wrapper-ownership.json")
        require(ownership["runtime"] == native["owned_runtime"] and ownership["uid"] == host["uid"]
                and all(type(ownership[key]) is int and ownership[key] > 0 for key in ("device", "inode")),
                "jev_case_ownership_identity_missing")


def replay_wall_meter(root, independent):
    """Recompute every original admission; an aggregate assertion cannot replace it."""
    from wire_limiter import Limits, LoopbackMeter
    elapsed = [0.0]
    meter = LoopbackMeter(Limits(12, 131072, 75.0), 0.0, clock=lambda: elapsed[0])
    requests = independent["gate"]["requests"]
    require(len(requests["events"]) == len(independent["provider_http"]), "wall_meter_row_count_mismatch")
    admitted = set()
    for index, (row, reservation) in enumerate(zip(independent["provider_http"], requests["events"]), 1):
        require(row["ordinal"] == index, "wall_http_ordinal_gap")
        raw = (root / f"provider-request-{index}.json").read_bytes()
        current = reservation["elapsed_seconds"]
        require(type(current) in (int, float) and math.isfinite(current) and current >= elapsed[0], "wall_admission_clock_reversed")
        elapsed[0] = current
        require(meter.reserve(len(raw)) == reservation, "wall_admission_replay_mismatch")
        if reservation["outcome"] == "admitted":
            admitted.add(index)
        else:
            require(row.get("operation") is None and row.get("refusal") == "AdmissionDenied", "wall_denied_handler_executed")
    require(meter.snapshot() == requests, "wall_meter_totals_mismatch")
    responses = independent["gate"]["responses"]
    require(len(responses) == len(admitted) and {row["incoming_ordinal"] for row in responses} == admitted,
            "wall_release_events_missing_or_duplicated")
    for row in responses:
        require(type(row["elapsed_seconds"]) in (int, float) and math.isfinite(row["elapsed_seconds"]), "wall_release_time_invalid")


def browser_case(root, native, independent, engine, mode):
    browser = read(root / "browser-observation.json")
    require(browser.get("renderer_limit") is None, "native_renderer_observation_missing")
    require(browser["cdp_version"]["Browser"] == "Chrome/" + CHROME_VERSION, "native_browser_version_mismatch")
    require(browser["viewport"] == {"inner_width": 900, "inner_height": 557, "device_pixel_ratio": 1}, "measured_viewport_mismatch")
    require(type(browser["viewport"]["inner_width"]) is int and type(browser["viewport"]["inner_height"]) is int,
            "viewport_not_integer")
    require(type(browser["viewport"]["device_pixel_ratio"]) in (int, float), "device_pixel_ratio_not_numeric")
    require(browser["timezone"] == "UTC", "measured_timezone_mismatch")
    require(isinstance(browser["navigator_language"], str) and browser["navigator_language"], "raw_language_missing")
    require(isinstance(browser["navigator_languages"], list) and browser["navigator_languages"]
            and all(isinstance(item, str) and item for item in browser["navigator_languages"]), "raw_languages_missing")
    require(isinstance(browser["locale"], str) and browser["locale"], "raw_intl_locale_missing")
    target = loopback(browser["target_url"])
    require(target.path == "/start" or (mode != "wall75" and re.fullmatch(r"/page/[0-9]+", target.path)), "owned_fixture_renderer_missing")
    runtime, profile = Path(native["owned_runtime"]), Path(browser["profile"])
    require(runtime.is_absolute() and profile.is_absolute() and ".." not in runtime.parts
            and ".." not in profile.parts and profile.is_relative_to(runtime) and profile != runtime,
            "chrome_profile_outside_owned_case")
    require(runtime.parent == Path("/private/tmp") and runtime.name.startswith("dl." if engine == "decision-browser" else "jd."),
            "native_case_runtime_not_private_owned_tmp")
    processes = browser["processes"]
    require(bool(processes), "actual_chrome_process_missing")
    for process in processes:
        require(type(process["pid"]) is int and process["pid"] > 1
                and process["executable_sha256"] == CHROME_BINARY_SHA, "actual_chrome_binary_mismatch")
        command = process["arguments"] if engine == "decision-browser" else process["command"]
        if engine == "decision-browser":
            prefix = process["executable"] + " "
            require(isinstance(process["command"], str) and process["command"].startswith(prefix)
                    and command == [process["executable"], *shlex.split(process["command"][len(prefix):])],
                    "raw_owned_db_chrome_arguments_mismatch")
        require(isinstance(command, list) and command.count("--user-data-dir=" + str(profile)) == 1
                and "--no-sandbox" not in command and "--disable-setuid-sandbox" not in command,
                "chrome_profile_command_or_sandbox_mismatch")
    if engine == "decision-browser":
        mcp = [row for row in native["processes"] if row["role"] == "mcp"]
        require(len(mcp) == 1 and all(row["ancestor_mcp_pid"] == mcp[0]["pid"] for row in processes), "chrome_not_owned_mcp_descendant")
        registration = read(root / "installed.json")["registration"]
        require(mcp[0]["command"] == [registration["command"], *registration["args"]]
                and Path(registration["command"]).is_relative_to(runtime), "registered_native_command_not_launched")
    else:
        native_chrome = [row for row in native["processes"] if row["role"] == "chrome"]
        require(len(native_chrome) == 1 and all(row["pid"] == native_chrome[0]["pid"] for row in processes), "jev_observer_wrong_owned_chrome")
    require(native["owned_processes_remaining"] == native["profiles_remaining"] == [], "owned_case_cleanup_incomplete")
    require(native["bootstrap_error"] is None and native["native_attempts"] == 1, "case_retried_or_bootstrap_failed")
    require(bool(native["processes"]) and all(type(process.get("pid")) is int and process["pid"] > 1 and process.get("exit_code") is not None
                for process in native["processes"]), "owned_process_exit_proof_missing")
    started = independent["started_monotonic_ns"] if mode == "wall75" else int(independent["started_at"] * 1e9)
    gets = independent["fixture_gets"]
    starts = [row for row in gets if row["path"] == "/start"]
    require(len(starts) == 1 and all(type(row["monotonic_ns"]) is int and row["monotonic_ns"] >= started for row in gets),
            "fixture_not_after_sole_original_start")
    if mode == "wall75":
        require(browser["target_url"] == independent["fixture_url"], "renderer_fixture_url_mismatch")
    else:
        for row in independent["provider_http"]:
            payload = read(root / f"provider-request-{row['ordinal']}.json")
            page = payload["state"]["page"]["page"] if engine == "decision-browser" else payload["state"]["page"]
            current = loopback(page["url"])
            require(current.netloc == target.netloc and (current.path == "/start" or re.fullmatch(r"/page/[0-9]+", current.path)),
                    "wire_request_observed_wrong_fixture")
    return {key: browser[key] for key in ("viewport", "timezone", "navigator_language", "navigator_languages", "locale")} | {
        "profile": str(profile), "owned_runtime": str(runtime), "chrome_sha256": CHROME_BINARY_SHA}


def dependency_case(root):
    dependency = read(root / "dependencies/dependency-verification.json")
    require(dependency["status"] == "VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES"
            and dependency["jev_ra_wheel_sha256"] == WHEEL_SHA, "stock_jev_wheel_not_verified")
    require(dependency["public_index"] == "https://pypi.org/simple" and dependency["hashes_required"] is True
            and dependency["binary_wheels_only"] is True and dependency["install_from_downloaded_wheels_only"] is True
            and dependency["personal_configuration_read"] is False, "jev_install_scope_mismatch")
    installed = dependency["installed"]
    require(installed["jev-ra"]["version"] == "0.2.8" and installed["jev-ra"]["wheel_sha256"] == WHEEL_SHA
            and installed["browser-harness"]["version"] == "0.1.13", "stock_dependencies_mismatch")
    require(all(installed["jev-ra"]["sources_sha256"].get(name) == expected for name, expected in SOURCE_PINS.items()),
            "stock_jev_guard_source_mismatch")
    return dependency


def assess(root):
    root = root.resolve(strict=True)
    proof = {"status": "INCOMPLETE_NATIVE_MACOS_HARD_LIMIT_OBSERVATIONS", "complete": False,
             "source_commit": SOURCE, "source_tree": TREE, "checks": [], "errors": [], "cases": [],
             "native_configured_limits": LIMITS, "shared_admission_limits": {"attempts": 12, "request_bytes": 131072, "seconds": 75},
             "physical_dispatch_or_step_equivalence_proven": False, "received_socket_traffic_capped": False,
             "actual_scored_t19_pairs": 0, "scored_t19_trials": 0, "paid_calls": 0, "external_provider_calls": 0}

    def check(name, action):
        try:
            value = action()
            proof["checks"].append({"name": name, "status": "PASS"})
            return value
        except (AssertionError, OSError, KeyError, TypeError, ValueError, ImportError, OverflowError) as error:
            proof["checks"].append({"name": name, "status": "INCOMPLETE"})
            proof["errors"].append({"check": name, "code": str(error) if isinstance(error, AssertionError) and str(error) else type(error).__name__})
            return None

    def host_check():
        host, started = read(root / "runner-host.json"), read(root / "run-started.json")
        require(host["system"] == "Darwin" and host["machine"] == "arm64" and host["runner_os"] == "macOS"
                and host["runner_arch"] == "ARM64" and host["runner_environment"] == "github-hosted", "wrong_native_mac_host")
        require(host["python"] == "3.13.5" and type(host["uid"]) is int and host["uid"] > 0, "wrong_python_or_user")
        require(host["github_job"] == JOB and host["ref"] == REF and host["run_attempt"] == 1, "wrong_original_job_or_attempt")
        require(host["source_commit"] == SOURCE and host["source_tree"] == TREE, "host_source_mismatch")
        require(started["github_run_id"] == host["github_run_id"] and started["github_sha"] == host["github_sha"], "host_start_marker_mismatch")
        require(re.fullmatch(r"[a-f0-9]{40}", host["github_sha"]) is not None, "transport_sha_invalid")
        return host

    host = check("one_native_host_and_original_run", host_check)

    def build_check():
        build = read(root / "build/build.json")
        require(host is not None, "host_proof_missing")
        require(build["status"] == "PASS" and build["smoke_pass"] is True and build["source_commit"] == SOURCE
                and build["source_tree"] == TREE and build["source_worktree_clean"] is True
                and build["private_paths_absent"] is True, "same_run_build_incomplete")
        require(build["checkout_commit"] == host["github_sha"], "build_from_different_checkout")
        require(build["archive_filename"] == "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz", "wrong_build_target")
        require(all(re.fullmatch(r"[a-f0-9]{64}", build[key]) for key in ("binary_sha256", "archive_sha256")), "invalid_build_hash")
        manifest = build["bundle_manifest"]
        require(manifest["sha256"] == build["binary_sha256"] and manifest["target"] == "aarch64-apple-darwin"
                and manifest["version"] == "0.4.0", "same_run_bundle_manifest_mismatch")
        for key in ("system", "machine", "python", "runner_os", "runner_arch", "runner_environment"):
            require(build["host"][key] == host[key], "build_host_mismatch")
        return build

    build = check("same_run_native_build_and_archive_smoke", build_check)

    def chrome_check():
        chrome = read(root / "chrome/chrome-input.json")
        require(chrome["version"] == CHROME_VERSION and chrome["sandbox_disabled"] is False
                and chrome["download"]["sha256"] == CHROME_ARCHIVE_SHA
                and chrome["extracted"]["binary_sha256"] == CHROME_BINARY_SHA
                and chrome["sha256_pins_checked_before_execution"] is True, "chrome_input_not_verified")
        return chrome

    check("one_verified_official_mac_chrome_input", chrome_check)

    def observer_install_check():
        lock = (Path(__file__).resolve().parent / "db_websockets_requirements.txt").read_text()
        require(re.findall(r"^([A-Za-z0-9_.-]+)==([A-Za-z0-9_.+-]+)", lock, re.M) == [("websockets", "15.0.1")], "wrong_observer_dependency")
        hashes = re.findall(r"--hash=sha256:([a-f0-9]{64})", lock)
        report = read(root / "db-observer-install.json")
        require(len(report["install"]) == 1 and bool(hashes), "observer_dependency_unpinned")
        installed = report["install"][0]
        require(installed["metadata"]["name"].lower() == "websockets" and installed["metadata"]["version"] == "15.0.1"
                and installed["download_info"]["archive_info"]["hashes"]["sha256"] in hashes, "observer_dependency_hash_mismatch")
        return report

    check("isolated_hash_pinned_db_observer", observer_install_check)

    def commands_check():
        commands = read(root / "commands.json")
        require([row["stage"] for row in commands] == list(STAGES), "original_command_inventory_mismatch")
        for row in commands:
            require(row["state"] == "completed" and row["attempts"] == 1 and row["exit_code"] == 0
                    and type(row["pid"]) is int and row["pid"] > 1, "original_command_failed_or_retried")
            require(isinstance(row["command"], list) and row["command"], "original_command_missing")
            for stream in ("stdout", "stderr"):
                log = row[stream]
                require(sha(root / (row["stage"] + "." + stream)) == log["retained_sha256"], "retained_stage_log_mismatch")
                require(re.fullmatch(r"[a-f0-9]{64}", log["original_sha256"]) is not None
                        and type(log["sanitized"]) is bool, "original_stage_log_link_missing")
                if not log["sanitized"]:
                    require(log["original_sha256"] == log["retained_sha256"], "unmodified_stage_log_mismatch")
        return commands

    commands = check("ten_original_commands_and_retained_logs", commands_check)
    environments = {}
    for name in CASE_NAMES:
        engine, mode = name.rsplit("-", 1)
        case = check(name, lambda engine=engine, mode=mode, name=name: original_case(root / "cases" / name, engine, mode, build, host))
        if case is None:
            case = {"name": name, "engine": engine, "case": mode, "complete": False, "status": "INCOMPLETE_CASE_EVIDENCE"}
        elif not case["complete"]:
            proof["errors"].append({"check": name, "code": case["status"]})
        if case.get("browser_environment"):
            environments[name] = case["browser_environment"]
        proof["cases"].append(case)

    def case_runs_check():
        runs = read(root / "case-runs.json")
        require(len(runs) == 6 and [row["name"] for row in runs] == list(CASE_NAMES), "six_first_case_runs_missing")
        directories = []
        for row in runs:
            require(row["name"] == row["engine"] + "-" + row["case"] and row["native_attempts"] == 1
                    and row["state"] == "completed" and row["exit_code"] == 0, "case_skipped_retried_or_failed")
            path = Path(row["evidence_directory"])
            require(path.is_absolute() and ".." not in path.parts and path.parts[-3:] == (EVIDENCE_NAME, "cases", row["name"]), "case_evidence_scope_mismatch")
            directories.append(str(path))
        require(len(set(directories)) == 6, "case_evidence_directory_reused")
        require(commands is not None and all(next(item for item in commands if item["stage"] == row["name"])["exit_code"] == row["exit_code"]
                                            for row in runs), "case_command_receipt_mismatch")
        return runs

    check("six_separate_original_case_runs", case_runs_check)

    def environment_check():
        require(set(environments) == set(CASE_NAMES), "six_measured_native_environments_required")
        fields = ("viewport", "timezone", "navigator_language", "navigator_languages", "locale", "chrome_sha256")
        first = environments[CASE_NAMES[0]]
        require(all(all(value[key] == first[key] for key in fields) for value in environments.values()), "measured_native_environments_differ")
        require(len({value["profile"] for value in environments.values()}) == 6
                and len({value["owned_runtime"] for value in environments.values()}) == 6, "case_profile_or_runtime_reused")
        return {key: first[key] for key in fields}

    matched = check("same_actual_renderer_fresh_case_profiles", environment_check)

    def cleanup_check():
        cleanup = read(root / "shared-cleanup.json")
        require(cleanup["owner_identity_verified"] is True and cleanup["remaining_owned_processes"] == []
                and cleanup["runtime_removed"] is True and cleanup["candidate_removed"] is True, "shared_owned_cleanup_incomplete")
        return cleanup

    check("shared_owned_cleanup", cleanup_check)
    proof["case_statuses"] = {case["name"]: case["status"] for case in proof["cases"]}
    if host:
        proof.update(github_run_id=host["github_run_id"], github_sha=host["github_sha"])
    if not proof["errors"]:
        proof.update(status="PASS_SIX_NATIVE_MACOS_HARD_LIMIT_OBSERVATIONS", complete=True,
                     matched_environment=matched, build_binary_sha256=build["binary_sha256"])
    return proof


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--payload", type=Path, required=True)
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    try:
        handoff(args.payload)
        proof = assess(args.evidence) if args.evidence else {"status": "PASS_MACOS_LIMITS_PAYLOAD", "complete": True}
    except (AssertionError, OSError, KeyError, TypeError, ValueError) as error:
        proof = {"status": "INCOMPLETE_MACOS_LIMITS_PAYLOAD", "complete": False,
                 "error": str(error) if isinstance(error, AssertionError) and str(error) else type(error).__name__}
    print(json.dumps(proof, indent=2, sort_keys=True))
    return 0 if proof["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
