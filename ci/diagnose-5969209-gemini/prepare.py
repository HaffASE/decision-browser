"""Keyless preparation for an optional, separately approved Products diagnosis."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import subprocess
import tarfile

SOURCE = "5969209168771e1a389ff9df3363f4e8e0fc5c68"
TREE = "5a97063df974a438af5243855fd4efff7bf924b7"
PREFIX = "ci/diagnose-5969209-gemini"
BRANCH = "refs/heads/codex/t15-t18-linux-8ff5f14-20261207"
WORKFLOW = ".github/workflows/t15-t18-candidate-ci.yml"
PACKAGE = "decision-browser-0.4.0-aarch64-apple-darwin.tar.gz"
PACKAGE_SHA = "3f4503fe00033f8ffab84b99f62d66b011abb2754a9eb0365a0b57d6a6a1fcc3"
PRODUCT_SHA = "cf7ea5ea80f8506b51f10c025b22042a7a95622e20cb0fd3a2e6170d60e96681"
HARNESS_SHA = "fd6f0997ee89282a3f95b4285e09254a10c2d170ce1faf19da567261d9d82c89"
MANIFEST_SHA = "7fd33434f6e7c5421cbf7d208003b22926814cb5f687b004738237b4701e62c4"
WRAPPER_SHA = "81c2887288c9d838b640d7544bc416bb48a73fab9696a5db63fca3ae84ed1894"
FIXTURES = {"cases": ("cases.json", "15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e"),
            "workflows": ("workflows.html", "c2a24e876e6d99b0c417792c47027f6f00a7e6eca73b71ef8706e1727f0e2503")}
# Filled with exact local reviewed bytes before this optional preparation is frozen.
DIAGNOSTIC_SHA = "9b19c5ce4f7bb0e50891d6bafc977c79a40051fa4105636d39703d9db188834a"
PROOF_MAP_SHA = "73960a278c279d71287e9e3206e5e2f1b24cae56c81f1dadc3dc8503547a326d"
KEYLESS = {"run_id": "48413359565", "job_id": "148694685033", "artifact_id": "16339895283",
           "original_zip_sha256": "97ffe6778dd0e98673623828c020a0888a355adf5b8a563160a2fc3c3bdfe85d"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(content):
    return hashlib.sha256(content).hexdigest()


def save(path, data):
    with path.open("x", encoding="utf-8") as output:
        os.chmod(path, 0o600)
        json.dump(data, output, indent=2)
        output.write("\n")


def checked(path, expected):
    require(path.is_file() and not path.is_symlink(), "input_not_regular")
    require(digest(path.read_bytes()) == expected, "input_digest_changed")
    return path.resolve(strict=True)


def verify_tools():
    own = Path(__file__).resolve().parent
    checked(own / "diagnostic.py", DIAGNOSTIC_SHA)
    checked(own / "keyless-proof-map.json", PROOF_MAP_SHA)


def verify_event(repo, plan):
    require(set(plan) == {"source_commit", "previous_commit", "maximum_attempts", "provider", "separate_diagnostic"},
            "plan_fields_changed")
    require(plan["source_commit"] == SOURCE and plan["maximum_attempts"] == 10
            and plan["provider"] == "gemini" and plan["separate_diagnostic"] is True, "plan_scope_changed")
    previous = plan["previous_commit"]
    require(isinstance(previous, str) and len(previous) == 40
            and all(character in "0123456789abcdef" for character in previous), "predecessor_missing")
    require(os.environ.get("GITHUB_REPOSITORY") == "HaffASE/decision-browser"
            and os.environ.get("GITHUB_REF") == BRANCH and os.environ.get("GITHUB_EVENT_NAME") == "push"
            and os.environ.get("GITHUB_RUN_ATTEMPT") == "1", "event_scope_changed")
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    ci = os.environ["GITHUB_SHA"]
    require(event.get("before") == previous and event.get("after") == ci and event.get("ref") == BRANCH
            and event.get("forced") is False and event.get("deleted") is False, "push_identity_changed")
    require(platform.system() == "Darwin" and platform.machine() == "arm64"
            and os.environ.get("RUNNER_OS") == "macOS" and os.environ.get("RUNNER_ARCH") == "ARM64"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted", "host_identity_changed")
    git = lambda *args: subprocess.check_output(["git", "-C", str(repo), *args]).decode().strip()
    require(git("rev-parse", "HEAD") == ci and git("rev-parse", SOURCE + "^{tree}") == TREE, "source_identity_changed")
    parents = git("rev-list", "--parents", "-n", "1", ci).split()
    require(len(parents) >= 2 and parents[1] == previous, "transport_first_parent_changed")
    git("merge-base", "--is-ancestor", SOURCE, ci)
    require(not git("status", "--porcelain", "--untracked-files=no"), "checkout_dirty")
    changed = git("diff", "--name-only", SOURCE, ci).splitlines()
    require(changed and all(name == WORKFLOW or name.startswith(PREFIX + "/") for name in changed), "source_overlay_changed")


def verify_keyless(directory):
    verify_tools()
    own = Path(__file__).resolve().parent
    proof = json.loads((own / "keyless-proof-map.json").read_bytes())
    require({key: proof[key] for key in KEYLESS} == KEYLESS and proof["source_commit"] == SOURCE, "proof_identity_changed")
    paths = list(directory.rglob("*"))
    require(all(not path.is_symlink() and (path.is_dir() or path.is_file()) for path in paths), "keyless_evidence_type_changed")
    actual = {path.relative_to(directory).as_posix() for path in paths if path.is_file()}
    require(actual == set(proof["files"]), "keyless_evidence_inventory_changed")
    for name, metadata in proof["files"].items():
        parts = PurePosixPath(name)
        require(not parts.is_absolute() and ".." not in parts.parts, "keyless_evidence_reference_invalid")
        path = checked(directory.joinpath(*parts.parts), metadata["sha256"])
        require(path.stat().st_size == metadata["bytes"], "keyless_evidence_size_changed")
    preflight = json.loads((directory / "preflight.json").read_bytes())
    summary = json.loads((directory / "summary.json").read_bytes())
    require(preflight["source_commit"] == SOURCE and preflight["source_tree"] == TREE
            and preflight["run_id"] == KEYLESS["run_id"] and preflight["attempt"] == 1
            and preflight["package_sha256"] == PACKAGE_SHA and preflight["product_sha256"] == PRODUCT_SHA
            and preflight["harness_sha256"] == HARNESS_SHA and preflight["candidate_manifest_sha256"] == MANIFEST_SHA
            and preflight["paid_calls"] == preflight["external_model_calls"] == 0, "keyless_provenance_changed")
    require(summary["source_commit"] == SOURCE and summary["status"] == "COMPLETE"
            and summary["requested_trials"] == 3 and len(summary["outcomes"]) == 3
            and summary["error"] is None and summary["paid_calls"] == summary["external_model_calls"] == 0
            and all(item["status"] == "verified" for item in summary["outcomes"])
            and len({item["run_id"] for item in summary["outcomes"]}) == 3, "keyless_series_incomplete")
    return {**KEYLESS, "all_original_files_verified": len(actual), "original_zip_downloaded": False,
            "downloaded_tree_matches_trusted_original_zip": True, "proof_map_sha256": PROOF_MAP_SHA}


def prepare(repo, root, plan, keyless):
    verify_event(repo, plan)
    verify_tools()
    require(all(not os.environ.get(name) for name in ("TYPESAFE_API_KEY", "OPENAI_API_KEY", "OPENCODE_API_KEY")),
            "keyless_preflight_received_provider_key")
    version = subprocess.check_output(["sw_vers", "-productVersion"], text=True).strip()
    require(version.split(".")[0] == "15", "macos_version_changed")
    proof = verify_keyless(keyless)
    package = checked(repo / PREFIX / "inputs" / PACKAGE, PACKAGE_SHA)
    harness = checked(repo / PREFIX / "inputs/product_matrix", HARNESS_SHA)
    root.mkdir(mode=0o700)
    unpacked = root / "unpacked"
    unpacked.mkdir(mode=0o700)
    with tarfile.open(package, "r:gz") as archive:
        members = archive.getmembers()
        require(len(members) == 8 and len({member.name for member in members}) == 8, "package_inventory_changed")
        for member in members:
            path = PurePosixPath(member.name)
            require(not path.is_absolute() and ".." not in path.parts and path.parts
                    and path.parts[0] == "decision-browser-0.4.0-aarch64-apple-darwin"
                    and not any(part.startswith("._") for part in path.parts)
                    and (member.isfile() or member.isdir()) and member.mode & 0o7000 == 0, "package_member_invalid")
        for member in members:
            destination = unpacked.joinpath(*PurePosixPath(member.name).parts)
            if member.isdir():
                destination.mkdir(parents=True, exist_ok=True, mode=0o700)
            else:
                destination.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                with destination.open("xb") as output:
                    shutil.copyfileobj(archive.extractfile(member), output)
                destination.chmod(0o700 if member.mode & 0o111 else 0o600)
    product = checked(unpacked / "decision-browser-0.4.0-aarch64-apple-darwin/bin/decision-browser", PRODUCT_SHA)
    for executable in (product, harness):
        require(os.access(executable, os.X_OK) and executable.read_bytes()[:8] == bytes.fromhex("cffaedfe0c000001"), "native_binary_changed")
    chrome = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
    require(chrome.is_file() and os.access(chrome, os.X_OK), "native_chrome_missing")
    checked(repo / "scripts/t15-qualification.mjs", WRAPPER_SHA)
    fixtures = {kind: {"path": str(checked(repo / "fixtures" / name, expected)), "sha256": expected}
                for kind, (name, expected) in FIXTURES.items()}
    import diagnostic
    manifest = {"schema_version": 1, "source_commit": SOURCE, "campaign_id": "products-5969209-gemini-diagnostic",
                "platform": "macos", "architecture": "aarch64", "route_configuration": diagnostic.ROUTES,
                "product": {"path": str(product), "sha256": PRODUCT_SHA},
                "harness": {"path": str(harness), "sha256": HARNESS_SHA},
                "package": {"path": str(package), "sha256": PACKAGE_SHA},
                "fixtures": fixtures, "wrapper_sha256": WRAPPER_SHA}
    shutil.copytree(keyless, root / "keyless")
    for path in (root / "keyless").rglob("*"):
        path.chmod(0o700 if path.is_dir() else 0o600)
    save(root / "platform-manifest.json", manifest)
    save(root / "preflight.json", {"source_commit": SOURCE, "source_tree": TREE, "ci_commit": os.environ["GITHUB_SHA"],
        "plan_sha256": digest(json.dumps(plan, sort_keys=True).encode()), "run_id": os.environ["GITHUB_RUN_ID"],
        "host": {"platform": "macos", "machine": "arm64", "os_version": version}, "keyless_proof": proof,
        "scoring_scope": "EXCLUDED_FROM_T15_T18", "paid_calls_before_preflight": 0})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--plan", required=True, type=Path)
    parser.add_argument("--keyless-evidence", required=True, type=Path)
    args = parser.parse_args()
    prepare(Path.cwd(), args.root, json.loads(args.plan.read_bytes()), args.keyless_evidence)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except Exception:
        raise SystemExit("diagnostic_keyless_preflight_failed")
