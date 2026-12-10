"""Apply the previously measured SHA-256 pins before executing Chrome."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import urllib.request

import prepare_chrome
from validate_limits import CHROME_ARCHIVE_SHA, CHROME_BINARY_SHA


def write(root, name, value):
    with (root / name).open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    runtime, evidence = args.scratch.resolve(strict=True), args.evidence.resolve(strict=True)
    assert runtime.parent == Path("/tmp").resolve() and runtime.name.startswith("jm.") and os.getuid() != 0
    inputs = runtime / "inputs"
    inputs.mkdir(mode=0o700)
    archive = inputs / "chrome-mac-arm64.zip"
    opener = urllib.request.build_opener(prepare_chrome.NoRedirect(), urllib.request.ProxyHandler({}))
    downloaded = prepare_chrome.download(archive, opener=opener)
    write(evidence, "download.json", downloaded)
    assert downloaded["sha256"] == CHROME_ARCHIVE_SHA
    prepared = prepare_chrome.extract(archive, runtime / "extracted")
    write(evidence, "extraction.json", prepared)
    assert prepared["binary_sha256"] == CHROME_BINARY_SHA
    environment = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL", "HOME", "TMPDIR") if key in os.environ}
    observed = subprocess.check_output([prepared["binary"], "--version"], env=environment,
                                       text=True, timeout=30).strip()
    assert observed == "Google Chrome for Testing " + prepare_chrome.VERSION
    write(evidence, "chrome-input.json", {"status": "VERIFIED_OFFICIAL_MACOS_CHROME",
          "version": prepare_chrome.VERSION, "actual_version": observed,
          "download": downloaded, "extracted": prepared, "system_changes": False,
          "sandbox_disabled": False, "sha256_pins_checked_before_execution": True,
          "original_archive_retained_in_evidence": False,
          "archive_and_binary_storage": "owned_temporary_runtime_only"})


if __name__ == "__main__":
    main()
