"""Read the exact Linux T17 package and runner manifest expectation without execution."""
import argparse
import ast
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace
import tarfile

from contract import ARCHIVE_SHA, BINARY_SHA, SOURCE, TREE


def file_sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def validate(package, native_root):
    assert package.is_file() and not package.is_symlink() and file_sha(package) == ARCHIVE_SHA
    text = (native_root / "run_native.py").read_text()
    node, = [node for node in ast.parse(text).body if isinstance(node, ast.FunctionDef) and node.name == "validate_package"]
    namespace = {"file_sha": file_sha, "ARCHIVE_SHA": ARCHIVE_SHA, "BINARY_SHA": BINARY_SHA,
                 "SOURCE": SOURCE, "TREE": TREE, "sys": SimpleNamespace(platform="linux")}
    exec(compile(ast.Module(body=[node], type_ignores=[]), str(native_root / "run_native.py"), "exec"), namespace)
    requested = namespace["validate_package"](package.resolve(strict=True))
    root = "decision-browser-0.4.0-x86_64-unknown-linux-gnu/"
    with tarfile.open(package, "r:gz") as archive:
        entries = archive.getmembers()
        assert len(entries) == 8 and all(row.isfile() or row.isdir() for row in entries)
        manifest = json.loads(archive.extractfile(root + "manifest.json").read())
        assert manifest == requested["bundle_manifest"]
        binary = archive.extractfile(root + "bin/decision-browser").read()
        assert len(binary) == 7793872 and hashlib.sha256(binary).hexdigest() == BINARY_SHA
        assert binary[:6] == b"\x7fELF\x02\x01" and int.from_bytes(binary[18:20], "little") == 62
        assert archive.getmember(root + "bin/decision-browser").mode & 0o111
    return {"status": "PASS_EXACT_LINUX_PACKAGE_AND_RUNNER_EXPECTATION", "source_commit": SOURCE,
            "source_tree": TREE, "archive_sha256": ARCHIVE_SHA, "binary_sha256": BINARY_SHA,
            "native_manifest": manifest, "native_binary_starts": 0, "network_calls": 0}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = validate(args.package.resolve(strict=True), Path(__file__).resolve().parent / "native")
    with args.output.open("x") as stream:
        json.dump(result, stream, indent=2, sort_keys=True)
        stream.write("\n")
    print(result["status"])
