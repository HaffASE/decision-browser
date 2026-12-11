"""Verify all original Linux records using the sealed Mac semantic verifier."""
import hashlib
import json
import os
from pathlib import Path
import platform

import mac_case_verifier

ROOT = Path(__file__).resolve().parent
SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
BINARY_SHA = "ef6917768b2aaff88e746eff65f788b727c7fabe89dad4cb6184f322107b0795"
ARCHIVE_SHA = "051a18ade918fbbce182467207193784c3c5b12e55c60d54e0013c897c8d5dad"
CASES = ("calendar", "hotel", "autocomplete", "consent", "delayed_menu", "below_fold", "article")


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(root, name):
    return json.loads((root / name).read_text())


def verify_driver_diagnostics(summary, execution, cases):
    assert summary["checked"] == len(cases) == 7
    assert [row["case"] for row in summary["results"]] == list(CASES)
    assert all(row["qualification"] == "standard_approve" for row in summary["results"])
    legacy = [row["case"] for row in cases if row["legacy_confirmed_flag"] is False]
    assert legacy in ([], ["hotel"])
    errors = [row["case"] for row in summary["results"] if "error" in row]
    assert errors == legacy
    assert summary["passed"] == 7 - len(legacy)
    assert execution["exit_code"] == int(bool(legacy))
    return legacy


def verify(root):
    binding = read(root, "registered-candidate.json")
    assert binding["source_commit"] == SOURCE and binding["source_tree"] == TREE
    assert binding["registered_binary_sha256"] == BINARY_SHA and binding["archive_sha256"] == ARCHIVE_SHA
    assert binding["package_install"] is True and binding["uses_Codex_App_Server"] is False
    assert binding["registration"]["args"] == ["serve", "--admission", "standard_form"]
    assert binding["registered_args_used_by_harness"] == binding["registration"]["args"]
    assert binding["answer_source"] == "AUTOMATED_FIXTURE_CONSENT" and binding["native_human_acceptance"] is False
    assert all(binding[key] == 0 for key in ("paid_calls", "external_provider_calls", "model_turns_started"))
    assert read(root, "install.json")["exit_code"] == read(root, "uninstall.json")["exit_code"] == 0
    cleanup = read(root, "cleanup.json")
    assert cleanup["own_registration_removed"] is cleanup["unrelated_option_preserved"] is True
    assert cleanup["own_runtime_profiles_remaining"] == [] and cleanup["user_registrations_read_or_written"] is False
    owner = read(root, "scratch-ownership.json")
    assert owner["github_run_attempt"] == 1 and owner["github_job"] == "standard-form-linux-amd64"
    assert owner["source_commit"] == SOURCE and owner["scratch"] == cleanup["own_scratch"]
    assert owner["marker_sha256"] == cleanup["scratch_owner_sha256"]
    assert owner["chrome_singleton_socket_max_bytes"] <= 107
    assert cleanup["owned_private_root_removed"] is True
    manifest = read(root, "first-attempts/registration.json")
    harness_sha = sha(root / "assets/standard-form-control")
    assert manifest["harness_sha256"] == harness_sha
    assert manifest["binary_sha256"] == BINARY_SHA and manifest["revision"] == SOURCE
    assert manifest["harness_source_sha256"] == sha(root / "harness/main.rs")
    assert manifest["fixture_cases_sha256"] == sha(root / "harness/frozen/fixtures/cases.json")
    assert manifest["fixture_pages_sha256"] == sha(root / "harness/frozen/fixtures/workflows.html")
    assert manifest["cases"] == [[name, "standard_approve"] for name in CASES]
    corpus = {case["name"]: case for case in read(root, "harness/frozen/fixtures/cases.json")["cases"]}
    cases = [mac_case_verifier.verify_case(name, corpus[name], BINARY_SHA, harness_sha,
             root=root, expected_platform="linux", expected_architecture="x86_64") for name in CASES]
    assert len({row["run_id"] for row in cases}) == 7
    legacy = verify_driver_diagnostics(read(root, "first-attempts/summary.json"), read(root, "execution.json"), cases)
    return {"cases": cases, "harness_sha256": harness_sha, "legacy_diagnostic_cases": legacy}


def main():
    assert platform.system() == "Linux" and platform.machine() == "x86_64"
    env = os.environ
    assert ROOT == Path(env["RUNNER_TEMP"]).resolve(strict=True) / "standard-form-818cff5-evidence"
    release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    assert release["ID"].strip('"') == "ubuntu" and release["VERSION_ID"].strip('"') == "22.04"
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser" and env["GITHUB_RUN_ATTEMPT"] == "1"
    assert env["GITHUB_REF"] == "refs/heads/codex/standard-form-818cff5-linux-keyless-20261211"
    result = verify(ROOT)
    owner = read(ROOT, "scratch-ownership.json")
    assert owner["github_run_id"] == int(env["GITHUB_RUN_ID"]) and owner["github_sha"] == env["GITHUB_SHA"]
    inputs = read(ROOT, "t17-inputs.json")
    assert inputs["source_commit"] == SOURCE and inputs["source_tree"] == TREE
    assert inputs["github_run_id"] == 48656446694 and inputs["artifact_id"] == 16460998340
    assert inputs["official_zip_sha256"] == "2e313482804ca245187a76f69cb9565fccb05438893ece772c6be9f664dd1a8e"
    rows = result["cases"]
    print(json.dumps({
        "status": "PASS_NATIVE_LINUX_SEVEN_ORIGINAL_STANDARD_FORM_CONTROLS",
        "source_commit": SOURCE, "source_tree": TREE,
        "github_run_id": int(env["GITHUB_RUN_ID"]), "github_run_attempt": 1,
        "github_sha": env["GITHUB_SHA"], "host": {"system": "Linux", "machine": "x86_64", "ubuntu": "22.04"},
        "registered_binary_sha256": BINARY_SHA, "archive_sha256": ARCHIVE_SHA,
        "harness_sha256": result["harness_sha256"], "cases": rows, "original_attempts": 7,
        "startup_forms": sum(row["startup_forms"] for row in rows),
        "step_forms": sum(row["step_forms"] for row in rows),
        "local_provider_calls": sum(row["local_provider_calls"] for row in rows),
        "legacy_diagnostic_cases": result["legacy_diagnostic_cases"],
        "original_driver_exit_code": read(ROOT, "execution.json")["exit_code"],
        "original_driver_passed": read(ROOT, "first-attempts/summary.json")["passed"],
        "answer_source": "AUTOMATED_FIXTURE_CONSENT", "human_T16": "PENDING",
        "uses_Codex_App_Server": False, "reruns": 0,
        "external_provider_calls": 0, "paid_calls": 0, "model_turns_started": 0,
        "physical_cdp_input_command_count": None,
        "input_evidence_scope": "product counters and independent original fixture event oracle",
    }, indent=2) + "\n", end="")


if __name__ == "__main__":
    main()
