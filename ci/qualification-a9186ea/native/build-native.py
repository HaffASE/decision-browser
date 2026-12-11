#!/usr/bin/env python3
"""Build exact native Linux T17 inputs; record actual bytes, never guessed pins."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile

SOURCE = "a9186eacd030a05df1454b109f681ff46ef59059"
TREE = "539667a1988382c7eca5328990063c5ec288cd3f"
TARGET = "x86_64-unknown-linux-gnu"
BUNDLE = "decision-browser-0.4.0-" + TARGET
MATRIX = "decision-browser-product-matrix-a9186eac-" + TARGET


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def clean(source):
    assert subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=source, text=True).strip() == SOURCE
    assert subprocess.check_output(["git", "rev-parse", "HEAD^{tree}"], cwd=source, text=True).strip() == TREE
    subprocess.run(["git", "diff", "--exit-code", SOURCE, "--"], cwd=source, check=True)
    assert not subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=no"], cwd=source, text=True).strip()


def build(source, evidence, target_dir):
    assert platform.system() == "Linux" and platform.machine() == "x86_64", "native Linux amd64 required"
    assert not any(os.environ.get(key) for key in ("TYPESAFE_API_KEY", "OPENAI_API_KEY", "OPENCODE_API_KEY"))
    source = source.resolve(strict=True)
    evidence = evidence.resolve(strict=True)
    target_dir = target_dir.resolve()
    assert not target_dir.is_relative_to(source), "build output must be outside detached source"
    clean(source)
    inputs = evidence / "inputs"
    inputs.mkdir(mode=0o700)
    environment = dict(os.environ, RUSTUP_TOOLCHAIN="1.100.0", CARGO_TARGET_DIR=str(target_dir))
    receipt = {"format": 1, "status": "INCOMPLETE", "source_commit": SOURCE,
               "source_tree": TREE, "target": TARGET, "commands": [],
               "native_build": True, "external_model_calls": 0, "paid_provider_calls": 0}
    try:
        receipt["rustc"] = subprocess.check_output(["rustc", "-vV"], env=environment, text=True).strip()
        receipt["cargo"] = subprocess.check_output(["cargo", "--version"], env=environment, text=True).strip()
        assert "host: " + TARGET in receipt["rustc"]
        assert receipt["rustc"].splitlines()[0].startswith("rustc 1.100.0 ")
        commands = [
            ["cargo", "build", "--locked", "--release", "--bin", "decision-browser", "--example", "product_matrix"],
            ["sh", "scripts/build-native-release.sh", "--output", str(evidence / "native-package"),
             "--binary", str(target_dir / "release/decision-browser"), "--target", TARGET, "--version", "0.4.0"],
        ]
        for index, command in enumerate(commands):
            label = "native-build" if index == 0 else "native-package"
            record = {"argv": command, "cwd": str(source), "stdout_stderr": label + ".log"}
            receipt["commands"].append(record)
            with (evidence / (label + ".log")).open("xb") as log:
                result = subprocess.run(command, cwd=source, env=environment, stdout=log, stderr=subprocess.STDOUT)
            record["exit_code"] = result.returncode
            result.check_returncode()
        product = target_dir / "release/decision-browser"
        harness = target_dir / "release/examples/product_matrix"
        archive = inputs / (BUNDLE + ".tar.gz")
        shutil.copyfile(evidence / "native-package" / archive.name, archive)
        staging = evidence / "harness-package" / MATRIX
        (staging / "bin").mkdir(parents=True, mode=0o700)
        shutil.copyfile(harness, staging / "bin/product_matrix")
        (staging / "bin/product_matrix").chmod(0o755)
        metadata = {"format": 1, "source_commit": SOURCE, "source_tree": TREE, "target": TARGET,
                    "platform": "linux", "arch": "x64", "file": "product_matrix", "sha256": digest(harness),
                    "matching_product_sha256": digest(product), "native_build": True}
        (staging / "manifest.json").write_text(json.dumps(metadata, indent=2) + "\n")
        (staging / "SHA256SUMS").write_text(digest(harness) + "  bin/product_matrix\n")
        matrix_archive = inputs / (MATRIX + ".tar.gz")
        with tarfile.open(matrix_archive, "w:gz") as tar:
            tar.add(staging, arcname=MATRIX)
        receipt["product"] = {"archive": archive.name, "sha256": digest(archive), "root": BUNDLE,
                              "file": "bin/decision-browser", "binary_sha256": digest(product), "members": 8}
        receipt["harness"] = {"archive": matrix_archive.name, "sha256": digest(matrix_archive), "root": MATRIX,
                              "file": "bin/product_matrix", "binary_sha256": digest(harness), "members": 5}
        clean(source)
        receipt.update(status="PASS", source_worktree_clean=True)
    except BaseException as error:
        receipt["error"] = type(error).__name__ + ": " + str(error)
        raise
    finally:
        path = evidence / "build-provenance.json"
        with path.open("x") as stream:
            json.dump(receipt, stream, indent=2)
            stream.write("\n")
    return receipt


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--target-dir", type=Path, required=True)
    args = parser.parse_args()
    build(args.source, args.evidence, args.target_dir)
