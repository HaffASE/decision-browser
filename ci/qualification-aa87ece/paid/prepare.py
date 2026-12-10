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

SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
BRANCH = "refs/heads/codex/paid-aa87ece-20261210"
CAMPAIGN = "t15-aa87ece-first-20261210"
WRAPPER_SHA = "81c2887288c9d838b640d7544bc416bb48a73fab9696a5db63fca3ae84ed1894"
FIXTURES = {"cases": ("cases.json", "15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e"),
            "workflows": ("workflows.html", "c2a24e876e6d99b0c417792c47027f6f00a7e6eca73b71ef8706e1727f0e2503")}
ASSETS = {
    "linux": {
        "target": "x86_64-unknown-linux-gnu", "architecture": "x86_64",
        "archive": "decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz",
        "archive_sha256": "9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005",
        "product_sha256": "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf",
        "harness_archive": "decision-browser-product-matrix-aa87ece2-x86_64-unknown-linux-gnu.tar.gz",
        "harness_archive_sha256": "8ce4e81e19969ad64e8b34c89b0e69577af7495fff85d77bfda96d573fa3693d",
        "harness_sha256": "c2c32d6abf2f94ee01a6e9c5d98b790156c20c307d41b5355cc7c72efcff0e4c",
    },
    "macos": {
        "target": "aarch64-apple-darwin", "architecture": "aarch64",
        "archive": "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz",
        "archive_sha256": "24f7a70d6eda90388ce4f0a61af97350792550ad64da3aa5af9f395486360228",
        "product_sha256": "3239be289c50b05b8fe8a8ba444ed480c975b24a571054eea849f52be46d3e69",
        "harness_sha256": "8b8582685439a93dfbba5fad9606f3dac7e8bab9605832ca1b844dc95c19472e",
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
    allowed = lambda name: name == ".github/workflows/t15-t18-candidate-ci.yml" or name.startswith("ci/qualification-aa87ece/")
    require(all(not name or allowed(name) for name in changed), "product_source_changed")


NATIVE_PINS = {'linux': 'feabd9185d2e19f9c36d1855ca644c5bbd01105d7f5920bcdc64d45598f04884', 'macos': '1826b5d4536bd3f2607ba617c8e1d78b099a5e59fcbcad74a4cd8372dd154102'}


def verify_native(directory, plan=None, retained=False):
    documents = {system: json.loads(checked(directory / (system + ".json"), expected).read_bytes())
                 for system, expected in NATIVE_PINS.items()}
    linux, macos = documents["linux"], documents["macos"]
    require(linux["runtime_verdict"] == "PASS" and linux["verdict"] == "PASS" and linux["gaps"] == []
            and linux["source_commit"] == SOURCE and linux["source_tree"] == TREE
            and linux["failures"] == [] and linux["evidence"]["external_model_calls"] == 0
            and linux["evidence"]["paid_provider_calls"] == 0
            and linux["evidence"]["product"]["sha256"] == ASSETS["linux"]["archive_sha256"]
            and linux["evidence"]["product"]["binary_sha256"] == ASSETS["linux"]["product_sha256"]
            and linux["evidence"]["harness"]["sha256"] == ASSETS["linux"]["harness_archive_sha256"]
            and linux["evidence"]["harness"]["binary_sha256"] == ASSETS["linux"]["harness_sha256"]
            and linux["evidence"]["gates"] == [{"name": name, "exit_code": 0} for name in NATIVE_GATES],
            "accepted_native_linux_changed")
    require(macos["status"] == "PASS_NATIVE_MACOS_T17" and macos["source_commit"] == SOURCE
            and macos["source_tree"] == TREE and macos["host"]["machine"] == "arm64"
            and macos["paid_calls"] == macos["external_model_calls"] == 0
            and macos["files"]["assets/decision-browser"] == ASSETS["macos"]["product_sha256"]
            and macos["files"]["package/decision-browser-0.4.0-aarch64-apple-darwin.tar.gz"] == ASSETS["macos"]["archive_sha256"]
            and macos["files"]["assets/product_matrix"] == ASSETS["macos"]["harness_sha256"],
            "accepted_native_macos_changed")
    return {"source_commit": SOURCE, "source_tree": TREE,
            "linux": {"receipt_sha256": NATIVE_PINS["linux"], "runtime_verdict": linux["runtime_verdict"],
                      "verdict": linux["verdict"], "gaps": linux["gaps"], "github_run_id": linux["github_run_id"]},
            "macos": {"receipt_sha256": NATIVE_PINS["macos"], "status": macos["status"]}}


T18_FILES = {'t18.py': '194708b3dab526e801930adb6f89abe2082c703fdf96554d7bd6c7a5c107d9e6', 'verify_t18.py': 'eca823d92f618a36647abdec67fe7950336ec1fe6b52b8b159ef216580d3db6f', 'cases.json': '15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e', 'expected-candidate.json': 'fbb862847b8a10285815068e5c5b54a3e9de8deb3d2bfdbd964d49915a250058', 'observer_adapter.py': '2a013689ef2863f4ed458e7611f55da650aceda700b0d8853a0944b1a6eeb54a', 'passive.py': '48463206a3225b0c3e0304c4aa01cca84569898cd12257d62abf298f24377a73', 'verify_t18_observation.py': '42a0b925fbd37ff96a9fa5066e88f2667daff1d70c404c156ca0673063ed85ad', 'observer-validation-macos.json': '9bc7fcd0a733b0398bb9dda2511ff2b9b51190c429f82e9b662a230b8671a117'}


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



def verify_observer_policy(plan, system):
    import observer_adapter
    path = Path(__file__).resolve().parent / "observer-contract.json"
    checked(path, plan["observer_contract_sha256"])
    return observer_adapter.load_policy(path, system)

def prepare(repo, root, system, plan, native_evidence):
    verify_t18_assets(Path(__file__).resolve().parent)
    verify_event(repo, plan, system)
    native = verify_native(native_evidence, plan)
    verify_observer_policy(plan, system)
    root.mkdir(mode=0o700)
    root = root.resolve(strict=True)
    inputs = repo / "ci/qualification-aa87ece" / system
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
    retained = root / "native"
    retained.mkdir(mode=0o700)
    for system_name in NATIVE_PINS:
        target = retained / (system_name + ".json")
        with target.open("xb") as handle:
            handle.write((native_evidence / target.name).read_bytes())
        os.chmod(target, 0o600)
    verify_native(retained)
    save(root / "host.json", {"platform": system, "architecture": platform.machine(), "source_commit": SOURCE,
                              "ci_commit": os.environ["GITHUB_SHA"], "run_id": os.environ["GITHUB_RUN_ID"],
                              "run_attempt": 1, "previous_commit": plan["previous_commit"], "case_inventory": listed,
                              "product_version": version, "chrome_version": chrome_version,
                              "browser_probe": probe_result, "native": native})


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
            and result["t18"]["observability_complete"] == t18["receipt"]["observability_complete"], "linux_t18_campaign_incomplete")
    verify_native(root / "native", plan, retained=True)
    return t15_path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=ASSETS)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--native-evidence", type=Path, required=True)
    parser.add_argument("--linux-archive", type=Path)
    args = parser.parse_args()
    repo = Path.cwd().resolve()
    plan = json.loads(args.plan.read_bytes())
    prepare(repo, args.root, args.platform, plan, args.native_evidence.resolve(strict=True))
    if args.platform == "macos":
        require(args.linux_archive is not None, "linux_archive_required")
        import_linux(args.linux_archive, args.root / "linux", plan)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        raise SystemExit(str(error) if isinstance(error, ValueError) else "candidate_preflight_failed")
