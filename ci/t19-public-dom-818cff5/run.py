"""Download the pinned normal Chrome and retain one native public DOM attempt."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.request
import stat
import zipfile

from contract import BRANCH, CHROME_VERSION, CORPUS_SHA, PINS, SOURCE, TREE


def sha(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def save(path, value):
    with path.open("x") as output:
        json.dump(value, output, indent=2, sort_keys=True)
        output.write("\n")



def verify_macos_members(archive, extraction):
    """Match the bounded extractor's actual regular files and links to the pinned ZIP."""
    files = {}
    links = {}
    with zipfile.ZipFile(archive) as source:
        for entry in source.infolist():
            if entry.is_dir():
                continue
            target = extraction.joinpath(*Path(entry.filename).parts)
            kind = stat.S_IFMT(entry.external_attr >> 16)
            if kind == stat.S_IFLNK:
                expected = source.read(entry).decode("utf-8")
                assert target.is_symlink() and os.readlink(target) == expected, entry.filename
                links[entry.filename] = expected
            else:
                assert kind in (0, stat.S_IFREG) and target.is_file() and not target.is_symlink()
                with source.open(entry) as original:
                    expected = hashlib.file_digest(original, "sha256").hexdigest()
                assert sha(target) == expected, entry.filename
                files[entry.filename] = expected
    actual = {path.relative_to(extraction).as_posix() for path in extraction.rglob("*")
              if path.is_symlink() or path.is_file()}
    assert actual == set(files) | set(links), "unexpected_extracted_macos_member"
    return {"status": "PASS_EXACT_PINNED_MACOS_ARCHIVE_MEMBERS",
            "regular_files_checked": len(files), "symlinks_checked": len(links),
            "regular_sha256": files, "symlink_targets": links}


def expected_macos_signature(strict, details):
    diagnostic = strict.stderr.decode("utf-8")
    metadata = details.stderr.decode("utf-8")
    assert strict.returncode == 1
    assert diagnostic.strip().endswith("code has no resources but signature indicates they must be present")
    assert details.returncode == 0
    lines = metadata.splitlines()
    required = {
        "Identifier=Google Chrome for Testing",
        "Format=app bundle with Mach-O thin (arm64)",
        "Signature=adhoc", "TeamIdentifier=not set", "Sealed Resources=none",
    }
    assert required <= set(lines)
    assert any(line.startswith("CodeDirectory v=20400 size=408 ")
               and line.endswith("flags=0x20002(adhoc,linker-signed) hashes=9+0 location=embedded")
               for line in lines)
    return {"status": "EXPECTED_PINNED_OFFICIAL_ADHOC_WITHOUT_OUTER_RESOURCES",
            "strict_exit_code": strict.returncode, "details_exit_code": details.returncode,
            "strict_signature_verified": False, "ordinary_os_launch_required": True}


def command(argv, environment, stdout, stderr, timeout):
    with stdout.open("xb") as out, stderr.open("xb") as err:
        process = subprocess.Popen(argv, env=environment, stdin=subprocess.DEVNULL,
                                   stdout=out, stderr=err, start_new_session=True)
        try:
            return process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=10)
            return 124


def processes(runtime):
    lines = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "command="], text=True)
    # The supervisor PID contains this runtime in its argv and is excluded explicitly.
    return [row.strip() for row in lines.splitlines()
            if str(runtime) in row and row.strip().split(maxsplit=1)[0] != str(os.getpid())]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=PINS, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    driver = Path(__file__).resolve().parent
    evidence = args.output.resolve(strict=True)
    host = json.loads((evidence / "source-proof.json").read_bytes())
    assert host["source_commit"] == SOURCE and host["source_tree"] == TREE and host["platform"] == args.platform
    assert host["github_run_id"] == int(os.environ["GITHUB_RUN_ID"])
    assert os.environ["GITHUB_REF"] == "refs/heads/" + BRANCH
    assert os.environ["GITHUB_RUN_ATTEMPT"] == "1"
    assert not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
    corpus = driver / "probe/public-tasks.json"
    assert sha(corpus) == CORPUS_SHA
    source_files = driver / "payload-pins.json"
    shutil.copyfile(source_files, evidence / "payload-pins.json")
    # Retain the byte-exact corpus, whose original formatting is part of the pin.
    shutil.copyfile(corpus, evidence / "public-tasks.json")
    runtime = Path(tempfile.mkdtemp(prefix="t19pub.", dir="/tmp")).resolve(strict=True)
    assert runtime.parent == Path("/tmp").resolve() and runtime.name.startswith("t19pub.")
    started = time.time()
    result = {
        "status": "INCOMPLETE_NATIVE_PUBLIC_DOCUMENTATION_READINESS",
        "source_commit": SOURCE, "source_tree": TREE, "platform": args.platform,
        "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
        "github_job": os.environ["GITHUB_JOB"], "run_attempt": 1,
        "corpus_sha256": CORPUS_SHA, "runtime": str(runtime),
        "external_provider_calls": 0, "model_calls": 0, "paid_calls": 0, "scored_t19_trials": 0,
        "effect_oracle": "unknown", "product_agent_runs": 0,
    }
    exit_code = 1
    try:
        inputs = runtime / "inputs"
        inputs.mkdir(mode=0o700)
        module_name = "prepare_" + args.platform
        spec = importlib.util.spec_from_file_location(module_name, driver / (module_name + ".py"))
        prepare = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(prepare)
        archive = inputs / ("chrome-" + args.platform + ".zip")
        opener = urllib.request.build_opener(prepare.NoRedirect(), urllib.request.ProxyHandler({}))
        downloaded = prepare.download(archive, opener=opener)
        save(evidence / "download.json", downloaded)
        assert downloaded["sha256"] == PINS[args.platform]["archive_sha256"]
        extracted = prepare.extract(archive, runtime / "chrome")
        save(evidence / "extraction.json", extracted)
        chrome = Path(extracted["binary"]).resolve(strict=True)
        assert chrome.is_relative_to(runtime) and not chrome.is_symlink()
        assert sha(chrome) == extracted["binary_sha256"] == PINS[args.platform]["binary_sha256"]
        environment = {"PATH": os.environ["PATH"], "LANG": "en_US.UTF-8", "TZ": "UTC"}
        temporary = runtime / "t"
        temporary.mkdir(mode=0o700)
        environment["TMPDIR"] = str(temporary)
        if args.platform == "linux":
            private_home = runtime / "home"
            private_home.mkdir(mode=0o700)
            environment["HOME"] = str(private_home)
        signature_state = None
        if args.platform == "macos":
            members = verify_macos_members(archive, runtime / "chrome")
            save(evidence / "chrome-member-integrity.json", members)
            signature = subprocess.run(
                ["/usr/bin/codesign", "--verify", "--deep", "--strict", str(chrome.parents[2])],
                env=environment, capture_output=True, timeout=60)
            details = subprocess.run(
                ["/usr/bin/codesign", "-d", "--verbose=2", str(chrome.parents[2])],
                env=environment, capture_output=True, timeout=30)
            (evidence / "chrome-signature.stdout").write_bytes(signature.stdout)
            (evidence / "chrome-signature.stderr").write_bytes(signature.stderr)
            (evidence / "chrome-signature-details.stdout").write_bytes(details.stdout)
            (evidence / "chrome-signature-details.stderr").write_bytes(details.stderr)
            signature_state = expected_macos_signature(signature, details)
            signature_state["member_integrity_sha256"] = sha(evidence / "chrome-member-integrity.json")
            save(evidence / "chrome-signature-diagnostics.json", signature_state)
        version = subprocess.check_output([str(chrome), "--version"], env=environment, text=True, timeout=30).strip()
        assert version == "Google Chrome for Testing " + CHROME_VERSION
        save(evidence / "chrome-input.json", {
            "status": "VERIFIED_PINNED_NATIVE_CHROME",
            "platform": args.platform, "actual_version": version,
            "archive_sha256": downloaded["sha256"], "binary_sha256": sha(chrome),
            "download_sha256": sha(evidence / "download.json"),
            "extraction_sha256": sha(evidence / "extraction.json"),
            "tls": "default_https_validation", "sandbox_disabled": False,
            "macos_signature_verified": False,
            "macos_signature_state": signature_state,
        })
        node = shutil.which("node", path=environment["PATH"])
        assert node is not None
        node_runtime = subprocess.check_output(
            [node, "-e", 'if(Number(process.versions.node.split(".")[0])<22||typeof fetch!=="function"||typeof WebSocket!=="function")process.exit(1);console.log(JSON.stringify({node:process.version,fetch:true,WebSocket:true}))'],
            env=environment, timeout=15)
        (evidence / "node-runtime.json").write_bytes(node_runtime)
        invocation = [node, str(driver / "probe/probe.mjs"), "--output", str(evidence / "dom"),
                      "--corpus", str(corpus), "--chrome", str(chrome), "--platform", args.platform]
        code = command(invocation, environment, evidence / "probe.stdout", evidence / "probe.stderr", 480)
        save(evidence / "probe-command.json", {
            "command": invocation, "exit_code": code, "environment_keys": sorted(environment),
            "source_commit": SOURCE, "source_tree": TREE, "native_attempts": 1,
        })
        verifier = [sys.executable, "-B", str(driver / "probe/verify.py"), "--evidence", str(evidence / "dom"),
                    "--corpus", str(corpus), "--platform", args.platform,
                    "--chrome-sha256", PINS[args.platform]["binary_sha256"]]
        verified = command(verifier, environment, evidence / "independent-verification.json",
                           evidence / "independent-verification.stderr", 30)
        result.update(probe_exit_code=code, verification_exit_code=verified)
        if code == 0 and verified == 0:
            result["status"] = "PASS_NATIVE_PUBLIC_DOCUMENTATION_READINESS"
            exit_code = 0
    except Exception as error:
        result["error"] = type(error).__name__ + ": " + str(error)
    finally:
        owned = processes(runtime)
        result["owned_processes_remaining"] = owned
        result["cleanup_complete"] = not owned
        if not owned:
            shutil.rmtree(runtime)
        result["temporary_runtime_removed"] = not runtime.exists()
        if owned:
            result["status"] = "INCOMPLETE_NATIVE_PUBLIC_DOCUMENTATION_READINESS"
            exit_code = 1
        result["elapsed_seconds"] = round(time.time() - started, 6)
        save(evidence / "evidence-status.json", result)
        files = sorted(path for path in evidence.rglob("*") if path.is_file())
        assert all(not path.is_symlink() and path.stat().st_size < 16 * 1024 * 1024 for path in files)
        assert all(path.suffix != ".zip" for path in files)
        with (evidence / "SHA256SUMS").open("x") as stream:
            for path in files:
                stream.write(sha(path) + "  " + path.relative_to(evidence).as_posix() + "\n")
        print("T19_PUBLIC_DOM_FINAL " + json.dumps({
            "platform": args.platform, "status": result["status"],
            "evidence_status_sha256": sha(evidence / "evidence-status.json"),
            "inventory_sha256": sha(evidence / "SHA256SUMS"),
        }, sort_keys=True), flush=True)
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
