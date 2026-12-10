"""Require an attested native fixture handoff before running the Linux case."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re

SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"


def load_handoff(root):
    root = root.resolve(strict=True)
    manifest = root / "stale-handoff.json"
    if not manifest.is_file() or manifest.is_symlink():
        raise ValueError("stale_fixture_handoff_pending")
    handoff = json.loads(manifest.read_bytes())
    assert handoff["format"] == 1 and handoff["status"] == "NATIVE_FIXTURE_HANDOFF_VERIFIED"
    assert handoff["source_commit"] == SOURCE and handoff["source_tree"] == TREE
    assert handoff["human_T16"] == "PENDING" and handoff["paid_calls"] == 0
    assert handoff["native_reference"]["source_commit"] == SOURCE
    assert re.fullmatch(r"[a-f0-9]{64}", handoff["native_reference"]["receipt_sha256"])
    assert handoff["native_reference"]["run_id"]
    assert handoff["native_reference"]["passed"] is True
    files = handoff["files"]
    assert isinstance(files, dict) and 2 <= len(files) <= 8
    assert {"stale-target-probe.py", "readonly-dom-observer.mjs", "app-server-installed-probe.py", "calendar-form-probe.py"} <= set(files)
    for name, digest in files.items():
        path = PurePosixPath(name)
        assert len(path.parts) == 1 and not name.startswith(".")
        assert re.fullmatch(r"[A-Za-z0-9_-]+\.(?:py|mjs)", name)
        target = root / name
        assert target.is_file() and not target.is_symlink() and 0 < target.stat().st_size <= 512 * 1024
        assert re.fullmatch(r"[a-f0-9]{64}", digest)
        assert hashlib.sha256(target.read_bytes()).hexdigest() == digest
    return handoff


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", type=Path, required=True)
    args = parser.parse_args()
    try:
        handoff = load_handoff(args.payload)
    except ValueError as error:
        raise SystemExit(str(error))
    print(json.dumps({"status": "VERIFIED_NATIVE_FIXTURE_HANDOFF", "source_commit": SOURCE,
                      "source_tree": TREE, "files": handoff["files"]}, sort_keys=True))


if __name__ == "__main__":
    main()
