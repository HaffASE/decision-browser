"""Run one original macOS native MCP diagnostic using a shared HTTPS gate."""
import argparse
from importlib.metadata import distribution, version
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

from db_support import ARCHIVE_SHA, BINARY_SHA, CHROME_SHA, LIMITS, SOURCE, TREE
from db_support import extract_package, file_sha, save, sha
from native_case import Fixture, NativeCase, ResponsePlan


def validate_jev_wheel(wheel):
    assert file_sha(wheel) == "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
    assert version("jev-ra") == "0.2.8" and version("browser-harness") == "0.1.13"
    installed = distribution("jev-ra")
    matched = {}
    with zipfile.ZipFile(wheel) as archive:
        for entry in archive.infolist():
            if entry.filename.startswith("jev_ra/") and entry.filename.endswith(".py"):
                expected = archive.read(entry)
                actual = Path(installed.locate_file(entry.filename))
                assert not actual.is_symlink() and actual.read_bytes() == expected, entry.filename
                matched[entry.filename] = sha(expected)
    assert len(matched) >= 20
    return {"version": version("jev-ra"), "browser_harness": version("browser-harness"),
            "wheel_sha256": file_sha(wheel), "installed_python_files": matched,
            "default_prefetch_override": False}


def validate_package(archive):
    assert archive.is_absolute() and archive.is_file() and not archive.is_symlink()
    assert file_sha(archive) == ARCHIVE_SHA
    host = {"darwin": ("aarch64-apple-darwin", "darwin", "arm64"),
            "linux": ("x86_64-unknown-linux-gnu", "linux", "x86_64")}[sys.platform]
    return {"source_commit": SOURCE, "source_tree": TREE, "archive_sha256": ARCHIVE_SHA,
            "binary_sha256": BINARY_SHA,
            "bundle_manifest": {"format": 1, "version": "0.4.0", "target": host[0],
                                "platform": host[1], "arch": host[2], "file": "decision-browser",
                                "sha256": BINARY_SHA}}


def remaining_owned(runtime):
    raw = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
    return [line.strip() for line in raw.splitlines()
            if str(runtime) in line and line.strip().split(maxsplit=1)[0] != str(os.getpid())]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", choices=("db", "jev"), required=True)
    parser.add_argument("--platform", choices=("macos", "linux"), required=True)
    parser.add_argument("--case", choices=("attempts", "bytes"), required=True)
    for name in ("gate-dir", "chrome", "evidence"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--product-archive", type=Path)
    parser.add_argument("--jev-wheel", type=Path)
    args = parser.parse_args()
    expected_host = {"macos": ("Darwin", "arm64"), "linux": ("Linux", "x86_64")}[args.platform]
    assert (platform.system(), platform.machine()) == expected_host and os.getuid() != 0
    assert version("websockets") == "15.0.1"
    assert all(getattr(args, name).is_absolute() for name in ("gate_dir", "chrome", "evidence"))
    chrome = args.chrome.resolve(strict=True)
    assert chrome.is_file() and os.access(chrome, os.X_OK) and file_sha(chrome) == CHROME_SHA
    assert not args.evidence.exists()
    output = args.evidence.parent.resolve(strict=True) / args.evidence.name
    output.mkdir(mode=0o700)
    gate_dir = args.gate_dir.resolve(strict=True)
    assert gate_dir.is_dir() and not gate_dir.is_symlink()
    sys.path.insert(0, str(gate_dir))
    from https_gate import BudgetGate, FixedHttpsUpstream, Limits, OwnedHttpsReceiver, Reply
    assert Limits(12, 131072, 75).attempts == LIMITS["max_provider_calls"]
    runtime = Path(tempfile.mkdtemp(prefix="wn.", dir="/tmp")).resolve(strict=True)
    identity = runtime.stat()
    marker = {"uid": identity.st_uid, "device": identity.st_dev, "inode": identity.st_ino}
    save(runtime, "owner.json", marker)
    marker_sha = file_sha(runtime / "owner.json")
    processes, observed, error = [], None, None
    gate_snapshot = receiver_snapshot = fixture_snapshot = None
    gate = receiver = fixture = None
    cleanup = {"owned_runtime_removed": False, "owned_processes_remaining": [], "profiles_remaining": []}
    started = time.monotonic()
    try:
        source_files = {path.name: file_sha(path) for path in Path(__file__).parent.glob("*.py")}
        save(output, "source-pins.json", {"source_commit": SOURCE, "source_tree": TREE,
             "native_packet_files": source_files,
             "gate_files": {path.name: file_sha(path) for path in gate_dir.glob("*.py")}})
        save(output, "host.json", {"system": platform.system(), "machine": platform.machine(),
             "os_version": platform.mac_ver()[0], "python": platform.python_version(), "uid": os.getuid()})
        save(output, "ownership.json", {**marker, "path": str(runtime), "marker_sha256": marker_sha})
        if args.engine == "db":
            assert args.product_archive is not None
            proof = validate_package(args.product_archive)
            save(output, "accepted-product-input.json", proof)
            proof_sha = file_sha(output / "accepted-product-input.json")
            extracted = extract_package(args.product_archive, runtime, proof)
            import db_probe
            environment = db_probe.scoped_environment(runtime, chrome)
        else:
            assert args.jev_wheel is not None and args.jev_wheel.is_absolute()
            save(output, "jev-wheel-validation.json", validate_jev_wheel(args.jev_wheel))
            import jev_probe
            environment = jev_probe.scoped_environment(runtime)
        with Fixture(args.case) as fixture:
            (output / "fixture-start.html").write_bytes(fixture.page(0))
            plan = ResponsePlan(args.engine, args.case, Reply)
            with OwnedHttpsReceiver(output / "receiver", plan) as receiver:
                upstream = FixedHttpsUpstream(receiver.url, receiver.client_context)
                with BudgetGate(upstream, output_dir=output / "gate", limits=Limits(12, 131072, 75)) as gate:
                    case = NativeCase(fixture, gate)
                    if args.engine == "db":
                        observed = db_probe.run_wire(case, extracted, runtime, output, environment,
                                                     processes, proof, proof_sha)
                    else:
                        observed = jev_probe.run_wire(case, chrome, runtime, output, environment, processes)
                gate_snapshot = gate.snapshot()
            receiver_snapshot = receiver.snapshot()
        fixture_snapshot = fixture.snapshot()
    except Exception as failure:
        error = {"type": type(failure).__name__, "message": str(failure)}
    finally:
        if gate is not None:
            gate_snapshot = gate.snapshot()
        if receiver is not None:
            receiver_snapshot = receiver.snapshot()
        if fixture is not None and hasattr(fixture, "worker"):
            fixture_snapshot = fixture.snapshot()
        remaining = remaining_owned(runtime)
        profiles = [str(path) for path in (runtime / "t").glob("decision-browser-rust-cdp-*")]
        profile = runtime / "c"
        if profile.exists() and not remaining:
            assert not profile.is_symlink()
            shutil.rmtree(profile)
        if profile.exists():
            profiles.append(str(profile))
        cleanup.update(owned_processes_remaining=remaining, profiles_remaining=profiles)
        current = runtime.stat()
        assert (current.st_uid, current.st_dev, current.st_ino) == (identity.st_uid, identity.st_dev, identity.st_ino)
        assert file_sha(runtime / "owner.json") == marker_sha
        if not remaining and not profiles:
            shutil.rmtree(runtime)
            cleanup["owned_runtime_removed"] = not runtime.exists()
        for name, value in (("fixture-final.json", fixture_snapshot), ("gate-final.json", gate_snapshot),
                            ("receiver-final.json", receiver_snapshot), ("cleanup.json", cleanup)):
            save(output, name, value)
        result = {"status": "NATIVE_TWO_HOP_OBSERVATION_RETAINED" if error is None and observed else "INCOMPLETE_NATIVE_TWO_HOP_OBSERVATION",
                  "engine": args.engine, "mode": args.case, "source_commit": SOURCE, "source_tree": TREE,
                  "configured_limits": LIMITS, "native": observed, "bootstrap_or_cleanup_error": error,
                  "processes": processes, "cleanup": cleanup, "elapsed_seconds_with_cleanup": time.monotonic() - started,
                  "external_provider_calls": 0, "paid_calls": 0, "scored_t19_trials": 0,
                  "transport_scope": "controlled local HTTP entry to independent owned TLS receiver"}
        save(output, "native-case.json", result)
        files = sorted(path for path in output.rglob("*") if path.is_file())
        assert all(not path.is_symlink() for path in files)
        with (output / "SHA256SUMS").open("x") as stream:
            for path in files:
                stream.write(file_sha(path) + "  " + path.relative_to(output).as_posix() + "\n")
    print(json.dumps({"status": result["status"], "engine": args.engine, "case": args.case,
                      "cleanup": cleanup}))
    return 0 if error is None and observed and cleanup["owned_runtime_removed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
