#!/usr/bin/env python3
"""Prepare immutable candidate assets and inspect the CI event before key use."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import subprocess
import tarfile

SOURCE = "b6f5739c2ab8b6e9d6a847a65ec7a1937bdd867f"
TREE = "dfdee215929d5ec39d6bac7d2af2e9ca4f5c3232"
BRANCH = "refs/heads/codex/t15-t18-linux-8ff5f14-20261207"
CAMPAIGN = "t15-b6f5739-first-20261209"
WRAPPER_SHA = "81c2887288c9d838b640d7544bc416bb48a73fab9696a5db63fca3ae84ed1894"
FIXTURES = {"cases": ("cases.json", "15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e"),
            "workflows": ("workflows.html", "c2a24e876e6d99b0c417792c47027f6f00a7e6eca73b71ef8706e1727f0e2503")}
ASSETS = {
    "linux": {
        "target": "x86_64-unknown-linux-gnu", "architecture": "x86_64",
        "archive": "decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz",
        "archive_sha256": "cc98dda596dc4fbe882b0727284457cb0de49e9f2fe244e2b82928a341f36003",
        "product_sha256": "3b4138669ff17a6b85cd85aa8cfdaa16f7fb3d2862e80f352ef4ffbf589dd938",
        "harness_archive": "decision-browser-product-matrix-b6f5739c-x86_64-unknown-linux-gnu.tar.gz",
        "harness_archive_sha256": "de12002ee86957932a3dd0776bc5451614fd8c9340a95d9bdd1c998d9bde853a",
        "harness_sha256": "9b0929e616af88709cc7c7d67c48bce7a530522dc593c81818d6d9885ba0d601",
    },
    "macos": {
        "target": "aarch64-apple-darwin", "architecture": "aarch64",
        "archive": "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz",
        "archive_sha256": "4aa3cc4d02e47278ebfbc3e5263c8aafdc6d8e1e819c90e37613dd5135e023ee",
        "product_sha256": "2d6694791e354abd51cc3a237417b495ce1acf9471c17b681e401076ac238417",
        "harness_sha256": "1836b7b7a19f6eb0a5ca66d3f1f6e148ed5e7fd9cd3096e735dc712217ad5b20",
    },
}
ROUTES = {
    "jev": {"model": "jev-latest", "endpoint": "https://api.typesafe.ai/v1/systemone"},
    "luna": {"model": "gpt-6-luna", "endpoint": "https://api.openai.com/v1/decisions"},
    "gemini": {"model": "gemini-decision-1", "endpoint": "https://opencode.ai/inference/systemone/v1/systemone"},
}
NATIVE_GATES = ["python-free", "rustfmt", "clippy", "rust-tests", "headed-background",
                "node-tests", "native-release", "archive-smoke", "t17-lifecycle"]


def require(condition, code):
    if not condition:
        raise ValueError(code)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def save(path, value):
    with path.open("x", encoding="utf-8") as handle:
        os.chmod(path, 0o600)
        json.dump(value, handle, indent=2)
        handle.write("\n")


def checked(path, expected):
    require(path.is_file() and not path.is_symlink(), "asset_not_regular")
    require(digest(path.read_bytes()) == expected, "asset_digest_changed")
    return path.resolve(strict=True)


def safe_extract(path, output):
    output.mkdir(mode=0o700)
    total = 0
    with tarfile.open(path, "r:gz") as archive:
        members = archive.getmembers()
        require(len(members) <= 5000, "archive_member_limit")
        names = set()
        for member in members:
            name = PurePosixPath(member.name)
            require(not name.is_absolute() and ".." not in name.parts
                    and not any(part.startswith("._") for part in name.parts), "archive_path_invalid")
            require(name.as_posix() not in names and (member.isfile() or member.isdir()), "archive_member_invalid")
            names.add(name.as_posix())
            total += member.size
            require(total <= 256 * 1024 * 1024, "archive_size_limit")
        for member in members:
            target = output.joinpath(*PurePosixPath(member.name).parts)
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True, mode=0o700)
            else:
                target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                with target.open("xb") as handle:
                    shutil.copyfileobj(archive.extractfile(member), handle)
                os.chmod(target, 0o700 if member.mode & 0o111 else 0o600)


def verify_event(repo, plan, system):
    require(os.environ.get("GITHUB_REPOSITORY") == "HaffASE/decision-browser", "repository_changed")
    require(os.environ.get("GITHUB_REF") == BRANCH and os.environ.get("GITHUB_EVENT_NAME") == "push", "event_changed")
    require(os.environ.get("GITHUB_RUN_ATTEMPT") == "1", "workflow_rerun_forbidden")
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    require(event.get("before") == plan["previous_commit"] and event.get("after") == os.environ.get("GITHUB_SHA"), "push_identity_changed")
    require(not event.get("forced") and not event.get("deleted"), "non_fast_forward_push")
    require(plan["stage"] == f"{system}-paid" and plan["source_commit"] == SOURCE, "stage_changed")
    require(plan["wrapper_sha256"] == WRAPPER_SHA, "wrapper_policy_changed")
    require(len(plan["previous_commit"]) == 40 and all(character in "0123456789abcdef" for character in plan["previous_commit"]), "previous_commit_invalid")
    actual_os = "macos" if platform.system() == "Darwin" else platform.system().lower()
    require(actual_os == system and platform.machine() == ("arm64" if system == "macos" else "x86_64"), "host_architecture_changed")
    require(os.environ.get("RUNNER_ARCH") == ("ARM64" if system == "macos" else "X64"), "runner_architecture_changed")
    git = lambda *args: subprocess.check_output(["git", "-C", str(repo), *args])
    require(git("rev-parse", f"{SOURCE}^{{tree}}").decode().strip() == TREE, "candidate_tree_changed")
    require(git("rev-parse", "HEAD").decode().strip() == os.environ["GITHUB_SHA"], "checkout_changed")
    git("merge-base", "--is-ancestor", SOURCE, "HEAD")
    require(git("status", "--porcelain", "--untracked-files=no") == b"", "checkout_dirty")
    changed = git("diff", "--name-only", "-z", SOURCE, "HEAD").decode().split("\0")
    allowed = lambda name: name == ".github/workflows/t15-t18-candidate-ci.yml" or name.startswith("ci/qualification-b6f5739/")
    require(all(not name or allowed(name) for name in changed), "product_source_changed")


def verify_t17(directory, plan, retained=False):
    pins = plan["t17"]
    receipt_path = directory / ("verification.json" if retained else "t17/verification.json")
    paths = {"receipt": receipt_path, "native_verification": directory / "native-verification.json",
             "native_preflight": directory / "native-preflight.json"}
    documents = {name: json.loads(checked(path, pins[name + "_sha256"]).read_bytes())
                 for name, path in paths.items()}
    receipt = documents["receipt"]
    require(receipt["status"] == "PASS" and receipt["source_commit"] == SOURCE
            and receipt["platform"] == "linux" and receipt["architecture"] == "x86_64"
            and receipt["package_sha256"] == ASSETS["linux"]["archive_sha256"]
            and receipt["binary_sha256"] == ASSETS["linux"]["product_sha256"]
            and receipt["native_linux_execution"] is True
            and receipt["paid_provider_calls"] == 0 and receipt["external_model_calls"] == 0
            and receipt["uninstall_verified"] is True and receipt["unrelated_settings_preserved"] is True,
            "accepted_t17_incomplete")
    require(receipt["installed_browser"]["status"] == "PASS"
            and receipt["installed_browser"]["external_provider_calls"] == 0
            and receipt["interrupted_install_recovery"]["status"] == "PASS"
            and receipt["interrupted_install_recovery"]["original_bytes_restored"] is True,
            "accepted_t17_effects_incomplete")
    final = documents["native_verification"]
    require(final["status"] == "PASS" and final["source_commit"] == SOURCE
            and final["ci_commit"] == pins["ci_commit"] and final["source_worktree_clean"] is True
            and final["test_source_patch"] is None and final["t17_lifecycle"] == "PASS"
            and final["native_linux_amd64"] is True and final["provider_calls"] == 0
            and final["gates"] == [{"name": name, "exit_code": 0} for name in NATIVE_GATES],
            "accepted_native_gates_incomplete")
    preflight = documents["native_preflight"]
    require(preflight["status"] == "PASS" and preflight["provider_calls"] == 0
            and preflight["source"]["source_commit"] == SOURCE
            and preflight["source"]["source_tree"] == TREE
            and preflight["source"]["ci_commit"] == pins["ci_commit"]
            and preflight["github"]["run_id"] == pins["run_id"]
            and preflight["github"]["run_attempt"] == "1"
            and preflight["github"]["repository"] == "HaffASE/decision-browser",
            "accepted_native_provenance_changed")
    host = preflight["host"]
    require(all(host[key] == expected for key, expected in {
        "platform": "linux", "arch": "x64", "uname": "x86_64", "dpkg": "amd64",
        "runner_os": "Linux", "runner_arch": "X64", "runner_environment": "github-hosted",
        "os_id": "ubuntu", "os_version": "22.04"}.items()), "accepted_native_host_changed")
    return {"run_id": pins["run_id"], "artifact_id": pins["artifact_id"], "ci_commit": pins["ci_commit"],
            **{name + "_sha256": pins[name + "_sha256"] for name in paths}}


T18_FILES = {'t18.py': '259def58913e6b3d6aeaa2ec737eabba9c39ff5f915ccdf78a8dc223084d403c', 'verify_t18.py': '519a083f308b1a88dde56421efb5c07963becba53fd8f2e06d343b57e7ac5dec', 'cases.json': '15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e', 'expected-candidate.json': '63a435665ea23f72bfc0e486b5d9acc1a2513e910515846435c3bb1c87cbdb49'}


def verify_t18_assets(directory):
    for name, expected in T18_FILES.items():
        checked(directory / name, expected)


def verify_t18_evidence(directory, system, t15):
    verify_t18_assets(Path(__file__).resolve().parent)
    import verify_t18
    proof = verify_t18.verify_one(directory)
    expected = 3 if system == "linux" else 13
    require(proof["platform"] == system and proof["campaign_id"] == CAMPAIGN
            and len(proof["outcomes"]) == expected, "t18_campaign_changed")
    require(not ({row["run_id"] for row in t15["outcomes"]}
                 & {row["run_id"] for row in proof["outcomes"]}), "t15_t18_duplicate_run_identity")
    return proof


def verify_t18_pair(root, t15, current):
    import verify_t18
    proof = verify_t18.verify(root / "t18", root / "linux/t18")
    linux_t15 = json.loads((root / "linux/t15/receipt.json").read_bytes())
    linux_t18 = verify_t18.verify_one(root / "linux/t18")
    all_t15 = {row["run_id"] for row in [*t15["outcomes"], *linux_t15["outcomes"]]}
    all_t18 = {row["run_id"] for row in [*current["outcomes"], *linux_t18["outcomes"]]}
    require(not (all_t15 & all_t18), "cross_platform_duplicate_run_identity")
    return proof


def prepare(repo, root, system, plan, t17_evidence):
    verify_t18_assets(Path(__file__).resolve().parent)
    verify_event(repo, plan, system)
    native = verify_t17(t17_evidence, plan)
    root.mkdir(mode=0o700)
    root = root.resolve(strict=True)
    inputs = repo / "ci/qualification-b6f5739" / system
    expected = ASSETS[system]
    archive = checked(inputs / expected["archive"], expected["archive_sha256"])
    safe_extract(archive, root / "product")
    product = root / "product" / f"decision-browser-0.4.0-{expected['target']}" / "bin/decision-browser"
    product = checked(product, expected["product_sha256"])
    if system == "linux":
        harness_archive = checked(inputs / expected["harness_archive"], expected["harness_archive_sha256"])
        safe_extract(harness_archive, root / "harness")
        choices = list((root / "harness").glob("*/bin/product_matrix"))
        require(len(choices) == 1, "harness_inventory_changed")
        harness = choices[0]
    else:
        harness = root / "product_matrix"
        source = checked(inputs / "product_matrix", expected["harness_sha256"])
        with harness.open("xb") as handle:
            handle.write(source.read_bytes())
        os.chmod(harness, 0o700)
    harness = checked(harness, expected["harness_sha256"])
    listed = json.loads(subprocess.check_output([str(harness), "--list"], timeout=10))
    fixtures = {kind: {"path": str(checked(repo / "fixtures" / name, sha)), "sha256": sha}
                for kind, (name, sha) in FIXTURES.items()}
    cases = json.loads(Path(fixtures["cases"]["path"]).read_bytes())["cases"]
    require(listed == [case["name"] for case in cases] and len(listed) == 21, "case_inventory_changed")
    checked(repo / "scripts/t15-qualification.mjs", WRAPPER_SHA)
    version = subprocess.check_output([str(product), "--version"], timeout=10).decode().strip()
    require(version == "decision-browser 0.4.0", "product_version_changed")
    chrome = Path(os.environ["DECISION_BROWSER_CHROME"]).resolve(strict=True)
    chrome_version = subprocess.check_output([str(chrome), "--version"], timeout=10).decode().strip()
    probe_environment = {key: value for key, value in os.environ.items()
                         if not key.startswith("DECISION_BROWSER_") and key not in ("TYPESAFE_API_KEY", "OPENAI_API_KEY", "OPENCODE_API_KEY")}
    probe_environment["DECISION_BROWSER_CHROME"] = str(chrome)
    probe_environment["DECISION_BROWSER_PROVIDER"] = "local"
    probe_environment["DECISION_BROWSER_CONFIG_FILE"] = str(root / "absent-profile.json")
    probe = subprocess.run([str(product), "probe-browser"], env=probe_environment,
                           capture_output=True, timeout=60, check=False)
    require(probe.returncode == 0, "native_browser_probe_failed")
    probe_result = json.loads(probe.stdout)
    require(probe_result["status"] == "verified" and probe_result["mode"] == "isolated", "native_browser_unverified")
    manifest = {"schema_version": 1, "source_commit": SOURCE, "campaign_id": CAMPAIGN,
                "platform": system, "architecture": expected["architecture"],
                "product": {"path": str(product), "sha256": expected["product_sha256"]},
                "harness": {"path": str(harness), "sha256": expected["harness_sha256"]},
                "package": {"path": str(archive), "sha256": expected["archive_sha256"]},
                "fixtures": fixtures, "route_configuration": ROUTES, "wrapper_sha256": WRAPPER_SHA}
    save(root / "platform-manifest.json", manifest)
    retained = root / "t17"
    retained.mkdir(mode=0o700)
    for source_name, target_name in [("t17/verification.json", "verification.json"),
                                     ("native-verification.json", "native-verification.json"),
                                     ("native-preflight.json", "native-preflight.json")]:
        with (retained / target_name).open("xb") as handle:
            handle.write((t17_evidence / source_name).read_bytes())
        os.chmod(retained / target_name, 0o600)
    verify_t17(retained, plan, retained=True)
    save(root / "host.json", {"platform": system, "architecture": platform.machine(), "source_commit": SOURCE,
                              "ci_commit": os.environ["GITHUB_SHA"], "run_id": os.environ["GITHUB_RUN_ID"],
                              "run_attempt": 1, "previous_commit": plan["previous_commit"], "case_inventory": listed,
                              "product_version": version, "chrome_version": chrome_version,
                              "browser_probe": probe_result, "t17": native})


def import_linux(archive, root, plan):
    previous = plan["linux"]
    checked(archive, previous["archive_sha256"])
    safe_extract(archive, root)
    inventory = json.loads((root / "evidence-map.json").read_bytes())
    require(set(inventory) == {"schema_version", "files", "directories"} and inventory["schema_version"] == 1,
            "linux_evidence_inventory_invalid")
    files, directories = inventory["files"], inventory["directories"]
    require(isinstance(files, dict) and isinstance(directories, list) and len(files) + len(directories) <= 5000,
            "linux_evidence_inventory_invalid")
    actual = {path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_file()}
    require(actual == set(files) | {"evidence-map.json"}, "linux_evidence_inventory_changed")
    require({path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_dir()} == set(directories)
            and len(directories) == len(set(directories)), "linux_directory_inventory_changed")
    require("privacy-incident.json" not in files, "linux_privacy_incident")
    for name, metadata in files.items():
        parts = PurePosixPath(name)
        require(not parts.is_absolute() and ".." not in parts.parts, "linux_evidence_path_invalid")
        content = checked(root.joinpath(*parts.parts), metadata["sha256"]).read_bytes()
        require(len(content) == metadata["bytes"], "linux_evidence_size_changed")
    t15_path = root / "t15/receipt.json"
    checked(t15_path, previous["t15_receipt_sha256"])
    receipt = json.loads(t15_path.read_bytes())
    require(receipt["source_commit"] == SOURCE and receipt["campaign_id"] == CAMPAIGN
            and receipt["platform"] == "linux" and receipt["architecture"] == "x86_64"
            and receipt["completeness"] == "COMPLETE" and receipt["stop_reason"] is None
            and len(receipt["outcomes"]) == 63, "linux_campaign_incomplete")
    require(len({row["run_id"] for row in receipt["outcomes"]}) == 63, "linux_duplicate_run_identity")
    checked(root / "t18/receipt.json", previous["t18_receipt_sha256"])
    t18 = verify_t18_evidence(root / "t18", "linux", receipt)
    result = json.loads((root / "campaign-result.json").read_bytes())
    require(result["source_commit"] == SOURCE and result["campaign_id"] == CAMPAIGN
            and result["platform"] == "linux" and result["completeness"] == "COMPLETE"
            and result["stop_reason"] is None, "linux_campaign_incomplete")
    require(result["t18"]["completeness"] == "COMPLETE"
            and result["t18"]["qualification"] == t18["qualification"]
            and result["t18"]["observability_complete"] is False, "linux_t18_campaign_incomplete")
    verify_t17(root / "t17", plan, retained=True)
    return t15_path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=ASSETS)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--t17-evidence", type=Path, required=True)
    parser.add_argument("--linux-archive", type=Path)
    args = parser.parse_args()
    repo = Path.cwd().resolve()
    plan = json.loads(args.plan.read_bytes())
    prepare(repo, args.root, args.platform, plan, args.t17_evidence.resolve(strict=True))
    if args.platform == "macos":
        require(args.linux_archive is not None, "linux_archive_required")
        import_linux(args.linux_archive, args.root / "linux", plan)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        raise SystemExit(str(error) if isinstance(error, ValueError) else "candidate_preflight_failed")
