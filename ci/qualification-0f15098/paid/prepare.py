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

SOURCE = "0f150980431603ca6b3e8363e4894b2d0c6c9070"
TREE = "c11552cfd54dd933c05bc4be29aba14b93d469d3"
BRANCH = "refs/heads/codex/t15-t18-linux-8ff5f14-20261207"
CAMPAIGN = "t15-t18-0f15098-first-20261207"
WRAPPER_SHA = "b643721375343f7f6f528fc61d205ebd7ecf7e47900594f09e37d8110677e723"
CI_WRAPPER_SHA = "1df57f798b930a8865983ba98f64e627b4668aa0c3c32b9224444dc862216993"
FIXTURES = {"cases": ("cases.json", "15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e"),
            "workflows": ("workflows.html", "c2a24e876e6d99b0c417792c47027f6f00a7e6eca73b71ef8706e1727f0e2503")}
ASSETS = {
    "linux": {
        "target": "x86_64-unknown-linux-gnu", "architecture": "x86_64",
        "archive": "decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz",
        "archive_sha256": "f586bf65d2ec89db27afe61abbf56fd5e877909c1fce23b63ce4d201d439d437",
        "product_sha256": "af9be9d1f8ff133ca97adb872883d6488d98989043f69e1d23f2591806b721c1",
        "harness_archive": "decision-browser-product-matrix-0f150980-x86_64-unknown-linux-gnu.tar.gz",
        "harness_archive_sha256": "e3aaa57a53e6ec37525f9883057a20a35027caaff49211f009d418053b70030b",
        "harness_sha256": "2c3e8bb7cafaf65cb54d2e9529ab06f366accce7c799f3b03434183130d23ffc",
    },
    "macos": {
        "target": "aarch64-apple-darwin", "architecture": "aarch64",
        "archive": "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz",
        "archive_sha256": "d4a3a8eaa6ddccd5311029f6ee9d03c1d4a93c5082289a5a67afbd7fa75abf5e",
        "product_sha256": "44a1d692dcaf32014b26c8f63f4bcec9a12f6e21c80859eb64c73248537130b7",
        "harness_sha256": "ebaf22ccc222ef17b23eeb63045cf7431e8fe714c2e0d0caa7a4a42f3205dd0f",
    },
}
ROUTES = {
    "jev": {"model": "jev-latest", "endpoint": "https://api.typesafe.ai/v1/systemone"},
    "luna": {"model": "gpt-6-luna", "endpoint": "https://api.openai.com/v1/decisions"},
    "gemini": {"model": "gemini-decision-1", "endpoint": "https://opencode.ai/inference/systemone/v1/systemone"},
}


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
    require(plan["ci_wrapper_sha256"] == CI_WRAPPER_SHA, "ci_wrapper_policy_changed")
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
    allowed = lambda name: name == ".github/workflows/t15-t18-candidate-ci.yml" or name.startswith("ci/qualification-0f15098/")
    require(all(not name or allowed(name) for name in changed), "product_source_changed")


def prepare(repo, root, system, plan):
    verify_event(repo, plan, system)
    root.mkdir(mode=0o700)
    root = root.resolve(strict=True)
    inputs = repo / "ci/qualification-0f15098" / system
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
    ci_wrapper = checked(repo / "ci/qualification-0f15098/t15-qualification-ci.mjs", plan["ci_wrapper_sha256"])
    verification = root / "verification"
    (verification / "scripts").mkdir(parents=True, mode=0o700)
    (verification / "fixtures").mkdir(mode=0o700)
    with (verification / "scripts/t15-qualification.mjs").open("xb") as handle:
        handle.write(ci_wrapper.read_bytes())
    for metadata in fixtures.values():
        original = Path(metadata["path"])
        with (verification / "fixtures" / original.name).open("xb") as handle:
            handle.write(original.read_bytes())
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
                "fixtures": fixtures, "route_configuration": ROUTES, "wrapper_sha256": plan["ci_wrapper_sha256"]}
    save(root / "platform-manifest.json", manifest)
    save(root / "host.json", {"platform": system, "architecture": platform.machine(), "source_commit": SOURCE,
                              "ci_commit": os.environ["GITHUB_SHA"], "run_id": os.environ["GITHUB_RUN_ID"],
                              "run_attempt": 1, "previous_commit": plan["previous_commit"], "case_inventory": listed,
                              "product_version": version, "chrome_version": chrome_version, "browser_probe": probe_result})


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
    t15_path, t18_path = root / "t15/receipt.json", root / "t18/receipt.json"
    checked(t15_path, previous["t15_receipt_sha256"])
    checked(t18_path, previous["t18_receipt_sha256"])
    for receipt, count in [(json.loads(t15_path.read_bytes()), 63), (json.loads(t18_path.read_bytes()), 3)]:
        require(receipt["source_commit"] == SOURCE and receipt["campaign_id"] == CAMPAIGN
                and receipt["platform"] == "linux" and receipt["architecture"] == "x86_64"
                and receipt["completeness"] == "COMPLETE"
                and receipt["stop_reason"] is None and len(receipt["outcomes"]) == count, "linux_campaign_incomplete")
    result = json.loads((root / "campaign-result.json").read_bytes())
    require(result["source_commit"] == SOURCE and result["campaign_id"] == CAMPAIGN
            and result["platform"] == "linux" and result["completeness"] == "COMPLETE"
            and result["stop_reason"] is None, "linux_campaign_incomplete")
    return t15_path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=ASSETS)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--linux-archive", type=Path)
    args = parser.parse_args()
    repo = Path.cwd().resolve()
    plan = json.loads(args.plan.read_bytes())
    prepare(repo, args.root, args.platform, plan)
    if args.platform == "macos":
        require(args.linux_archive is not None, "linux_archive_required")
        import_linux(args.linux_archive, args.root / "linux", plan)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        raise SystemExit(str(error) if isinstance(error, ValueError) else "candidate_preflight_failed")
