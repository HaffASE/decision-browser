"""Optional paid diagnostic entrypoint; no trigger or authority is created here."""
import argparse
import json
import os
from pathlib import Path
import tarfile

import prepare


def transfer(root, archive, secret):
    paths = []
    for name in ("platform-manifest.json", "preflight.json", "attempt-started.json", "diagnostic-result.json"):
        path = root / name
        if path.exists():
            paths.append(path)
    for name in ("evidence", "keyless"):
        directory = root / name
        if directory.is_dir():
            paths.extend([directory, *sorted(directory.rglob("*"))])
    files, directories, leaked = {}, [], False
    total = 0
    for path in paths:
        prepare.require(not path.is_symlink() and (path.is_file() or path.is_dir()), "unsafe_retained_evidence")
        relative = path.relative_to(root).as_posix()
        if path.is_dir():
            directories.append(relative)
            continue
        content = path.read_bytes()
        total += len(content)
        prepare.require(total <= 128 * 1024 * 1024, "evidence_limit_exceeded")
        clean = content.replace(secret, b"[REDACTED]")
        if clean != content:
            leaked = True
            path.write_bytes(clean)
            path.chmod(0o600)
        files[relative] = {"sha256": prepare.digest(clean), "bytes": len(clean)}
    if leaked:
        prepare.save(root / "privacy-incident.json", {"status": "STOPPED", "reason": "credential_in_retained_evidence"})
        path = root / "privacy-incident.json"
        files[path.name] = {"sha256": prepare.digest(path.read_bytes()), "bytes": path.stat().st_size}
        for name in ("diagnostic-result.json", "evidence/receipt.json"):
            path = root / name
            if path.is_file():
                data = json.loads(path.read_bytes())
                data.update(complete=False, stop_reason="credential_in_retained_evidence")
                if name == "diagnostic-result.json":
                    data["status"] = "STOPPED_PRIVACY"
                else:
                    data.update(diagnostic_status="STOPPED", completeness="INCOMPLETE")
                path.write_text(json.dumps(data, indent=2) + "\n")
                path.chmod(0o600)
                files[name] = {"sha256": prepare.digest(path.read_bytes()), "bytes": path.stat().st_size}
    prepare.save(root / "evidence-map.json", {"schema_version": 1, "files": files, "directories": sorted(directories),
        "original_qualification_claimed": False, "evidence_redacted": leaked, "scoring_scope": "EXCLUDED_FROM_T15_T18"})
    with archive.open("xb") as output:
        os.chmod(archive, 0o600)
        with tarfile.open(fileobj=output, mode="w:gz", format=tarfile.PAX_FORMAT) as bundle:
            for name in [*sorted(directories), *sorted(files), "evidence-map.json"]:
                path = root / name
                metadata = bundle.gettarinfo(str(path), arcname=name)
                metadata.mode = 0o700 if path.is_dir() else 0o600
                metadata.uid = metadata.gid = 0
                metadata.uname = metadata.gname = ""
                if path.is_dir():
                    bundle.addfile(metadata)
                else:
                    with path.open("rb") as content:
                        bundle.addfile(metadata, content)
    return not leaked


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--plan", required=True, type=Path)
    parser.add_argument("--archive", required=True, type=Path)
    args = parser.parse_args()
    plan = json.loads(args.plan.read_bytes())
    root = args.root.resolve(strict=True)
    prepare.verify_event(Path.cwd(), plan)
    prepare.verify_tools()
    prepare.verify_keyless(root / "keyless")
    preflight = json.loads((root / "preflight.json").read_bytes())
    prepare.require(preflight["source_commit"] == prepare.SOURCE and preflight["ci_commit"] == os.environ["GITHUB_SHA"]
                    and preflight["plan_sha256"] == prepare.digest(json.dumps(plan, sort_keys=True).encode()), "preflight_changed")
    prepare.require(not (root / "diagnostic-result.json").exists(), "diagnostic_already_attempted")
    # The following is the only runtime credential lookup. It follows all keyless checks.
    secret = os.environ.get("OPENCODE_API_KEY", "").encode()
    prepare.require(bool(secret), "gemini_credential_missing")
    prepare.save(root / "attempt-started.json", {"source_commit": prepare.SOURCE,
                 "ci_commit": os.environ["GITHUB_SHA"], "run_id": os.environ["GITHUB_RUN_ID"], "maximum_attempts": 10})
    result = {"status": "STOPPED", "source_commit": prepare.SOURCE, "scoring_scope": "EXCLUDED_FROM_T15_T18"}
    try:
        import diagnostic
        receipt = diagnostic.run(root / "platform-manifest.json", root / "evidence")
        result.update(status=receipt["diagnostic_status"], complete=receipt["complete"],
                      stop_reason=receipt["stop_reason"], attempted=len(receipt["outcomes"]),
                      observability_complete=False)
    except Exception:
        result["stop_reason"] = "diagnostic_execution_failed"
    prepare.save(root / "diagnostic-result.json", result)
    scanned = transfer(root, args.archive, secret)
    print(json.dumps({"status": result["status"] if scanned else "STOPPED_PRIVACY", "scoring_scope": "EXCLUDED_FROM_T15_T18"}))
    return 0 if scanned and result.get("complete") else 1


if __name__ == "__main__":
    os.umask(0o077)
    try:
        raise SystemExit(main())
    except Exception:
        raise SystemExit("optional_diagnostic_failed")
