#!/usr/bin/env python3
"""Run each first attempt once and transfer only a scanned evidence archive."""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tarfile
import time

from prepare import CAMPAIGN, SOURCE, digest, require, save, verify_event, verify_native, verify_t18_assets, verify_t18_evidence, verify_t18_pair, verify_observer_policy

KEYS = ("TYPESAFE_API_KEY", "OPENAI_API_KEY", "OPENCODE_API_KEY")
current = None
cancelled = False


def terminate(signum, _frame):
    global cancelled
    cancelled = True
    if current is not None and current.poll() is None:
        os.killpg(current.pid, signal.SIGTERM)


def run(command, name, root):
    global current
    require(not cancelled, "campaign_cancelled")
    started = time.monotonic()
    with (root / f"{name}.stdout.log").open("xb") as stdout, (root / f"{name}.stderr.log").open("xb") as stderr:
        os.chmod(stdout.name, 0o600)
        os.chmod(stderr.name, 0o600)
        current = subprocess.Popen(command, stdout=stdout, stderr=stderr, start_new_session=True)
        interrupted_at = None
        while current.poll() is None:
            if cancelled:
                interrupted_at = interrupted_at or time.monotonic()
                if time.monotonic() - interrupted_at > 25:
                    os.killpg(current.pid, signal.SIGKILL)
            time.sleep(0.1)
        code = current.returncode
        current = None
    save(root / f"{name}.command.json", {"command": command, "exit_code": code,
                                         "elapsed_seconds": round(time.monotonic() - started, 3),
                                         "cancelled": cancelled})
    return code


def full_receipt(path, count):
    receipt = json.loads(path.read_bytes())
    require(receipt["source_commit"] == SOURCE and receipt["campaign_id"] == CAMPAIGN
            and receipt["completeness"] == "COMPLETE"
            and receipt["stop_reason"] is None and len(receipt["outcomes"]) == count, "stage_incomplete")
    require(len({row["run_id"] for row in receipt["outcomes"]}) == count, "duplicate_run_identity")
    return receipt


def retained_paths(root):
    allowed_files = {"platform-manifest.json", "host.json", "campaign-result.json", "combined.json",
                     "attempt-started.json", "privacy-incident.json", "t18-verification.json"}
    names = {path.name for path in root.iterdir() if path.is_file() and
             (path.name in allowed_files or path.name.startswith(("t15.", "t18.", "merge.")))}
    directories = [root / name for name in ("t15", "t18", "linux", "native") if (root / name).is_dir()]
    paths = [root / name for name in sorted(names)]
    for directory in directories:
        paths.append(directory)
        paths.extend(sorted(directory.rglob("*")))
    return paths


def scan_evidence(root, private_values):
    paths = retained_paths(root)
    files = {}
    directories = set()
    leaked = False
    size = 0
    for path in paths:
        require(not path.is_symlink() and (path.is_dir() or path.is_file()), "evidence_type_invalid")
        if path.is_dir():
            directories.add(path.relative_to(root).as_posix())
            continue
        data = path.read_bytes()
        size += len(data)
        require(size <= 256 * 1024 * 1024, "evidence_size_limit")
        clean = data
        for value in private_values:
            clean = clean.replace(value, b"[REDACTED]")
        if clean != data:
            leaked = True
            path.write_bytes(clean)
            os.chmod(path, 0o600)
        files[path.relative_to(root).as_posix()] = {"sha256": digest(clean), "bytes": len(clean)}
    if leaked:
        incident = root / "privacy-incident.json"
        if not incident.exists():
            save(incident, {"status": "STOPPED", "reason": "credential_detected_in_evidence"})
        files[incident.name] = {"sha256": digest(incident.read_bytes()), "bytes": incident.stat().st_size}
    return files, sorted(directories), leaked


def transfer_archive(root, output, private_values):
    files, directories, leaked = scan_evidence(root, private_values)
    inventory = root / "evidence-map.json"
    save(inventory, {"schema_version": 1, "files": files, "directories": directories})
    output.parent.mkdir(exist_ok=True, mode=0o700)
    with output.open("xb") as archive_file:
        os.chmod(output, 0o600)
        with tarfile.open(fileobj=archive_file, mode="w:gz", format=tarfile.PAX_FORMAT) as archive:
            for name in [*directories, *sorted(files), inventory.name]:
                path = root / name
                info = archive.gettarinfo(str(path), arcname=name)
                info.mode = 0o700 if path.is_dir() else 0o600
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                if path.is_dir():
                    archive.addfile(info)
                else:
                    with path.open("rb") as handle:
                        archive.addfile(info, handle)
    return not leaked


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=("linux", "macos"))
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    plan = json.loads(args.plan.read_bytes())
    verify_event(Path.cwd().resolve(), plan, args.platform)
    verify_native(root / "native", plan, retained=True)
    verify_t18_assets(Path(__file__).resolve().parent)
    verify_observer_policy(plan, args.platform)
    require(all(os.environ.get(key) for key in KEYS), "provider_credential_missing")
    require(not (root / "campaign-result.json").exists(), "campaign_already_attempted")
    # The marker is written before the first child process and is never removed.
    save(root / "attempt-started.json", {"source_commit": SOURCE, "campaign_id": CAMPAIGN,
                                        "platform": args.platform, "run_id": os.environ["GITHUB_RUN_ID"]})
    signal.signal(signal.SIGTERM, terminate)
    signal.signal(signal.SIGINT, terminate)
    result = {"source_commit": SOURCE, "campaign_id": CAMPAIGN, "platform": args.platform,
              "completeness": "INCOMPLETE", "qualification": "INCOMPLETE", "stop_reason": None}
    try:
        manifest = str(root / "platform-manifest.json")
        wrapper = str(Path.cwd().resolve() / "scripts/t15-qualification.mjs")
        command = ["node", wrapper, "run", "--manifest", manifest,
                   "--output", str(root / "t15")]
        if args.platform == "macos":
            command.extend(["--linux-receipt", str(root / "linux/t15/receipt.json")])
        code = run(command, "t15", root)
        require(code in (0, 1) and not cancelled, "t15_process_incomplete")
        t15 = full_receipt(root / "t15/receipt.json", 63)
        result["t15"] = {key: t15[key] for key in ("completeness", "qualification", "counters")}
        _, _, leaked = scan_evidence(root, [os.environ[key].encode() for key in KEYS])
        require(not leaked, "credential_detected_in_t15")
        code = run(["python3", "-B", "ci/qualification-a9186ea/paid/t18.py", "--manifest", manifest,
                    "--output", str(root / "t18"), "--observer-contract",
                    "ci/qualification-a9186ea/paid/observer-contract.json"], "t18", root)
        require(code == 0 and not cancelled, "t18_process_incomplete")
        t18 = full_receipt(root / "t18/receipt.json", 3 if args.platform == "linux" else 13)
        _, _, leaked = scan_evidence(root, [os.environ[key].encode() for key in KEYS])
        require(not leaked, "credential_detected_after_t18")
        t18_proof = verify_t18_evidence(root / "t18", args.platform, t15)
        if args.platform == "macos":
            cross = verify_t18_pair(root, t15, t18_proof)
        else:
            cross = {key: t18_proof[key] for key in ("source_commit", "platform", "campaign_id", "qualification", "receipt_sha256")}
        save(root / "t18-verification.json", {**cross, "observability_complete": t18["observability_complete"],
                                               "full_t18_acceptance": "PENDING_INDEPENDENT_ACCEPTANCE"})
        result["t18"] = {key: t18[key] for key in ("completeness", "qualification", "observability_complete")}
        if args.platform == "macos":
            code = run(["node", wrapper, "merge",
                        "--linux", str(root / "linux/t15/receipt.json"),
                        "--macos", str(root / "t15/receipt.json"),
                        "--output", str(root / "combined.json")], "merge", root)
            require(code in (0, 1) and not cancelled, "combined_verification_failed")
            require(json.loads((root / "combined.json").read_bytes())["completeness"] == "COMPLETE", "combined_records_incomplete")
        result["completeness"] = "COMPLETE"
        result["qualification"] = "PASS" if t15["qualification"] == t18["qualification"] == "PASS" else "INCOMPLETE"
    except Exception as error:
        result["stop_reason"] = str(error) if isinstance(error, ValueError) else "campaign_execution_failed"
    finally:
        save(root / "campaign-result.json", result)
        private_values = [os.environ[key].encode() for key in KEYS]
        scanned = transfer_archive(root, args.archive, private_values)
    print(json.dumps({key: result[key] for key in ("platform", "completeness", "qualification", "stop_reason")}))
    return 0 if scanned and result["completeness"] == "COMPLETE" else 2


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception:
        raise SystemExit("candidate_campaign_failed")
