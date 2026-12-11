#!/usr/bin/env python3
"""Frozen-package Linux T17 lifecycle and installed-runtime browser smoke."""

import argparse
import base64
import hashlib
import http.server
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import threading
import time
import tomllib


ROOT = Path(__file__).resolve().parent
SOURCE = "a9186eacd030a05df1454b109f681ff46ef59059"
TREE = "539667a1988382c7eca5328990063c5ec288cd3f"
PRODUCT_SHA = None
BASELINE_SHA = "2ab55aca435dd291b99d0a415f894dfb9943ff3437857b4fc632e7bfa10c063e"
MATRIX_SHA = None
BUNDLE = "decision-browser-0.4.0-x86_64-unknown-linux-gnu"
MATRIX_BUNDLE = "decision-browser-product-matrix-a9186eac-x86_64-unknown-linux-gnu"
INPUTS = {}


def configure_pins(path):
    global PRODUCT_SHA, MATRIX_SHA, INPUTS
    pins = json.loads(path.read_text())
    require(pins["format"] == 1 and pins["status"] == "PASS", "native build receipt incomplete")
    require(pins["source_commit"] == SOURCE and pins["source_tree"] == TREE, "native build source mismatch")
    require(pins["target"] == "x86_64-unknown-linux-gnu" and pins["native_build"] is True
            and pins["source_worktree_clean"] is True, "native build provenance mismatch")
    require(pins["external_model_calls"] == 0 and pins["paid_provider_calls"] == 0, "model call in build")
    for name, bundle, binary in (("product", BUNDLE, "bin/decision-browser"), ("harness", MATRIX_BUNDLE, "bin/product_matrix")):
        spec = pins[name]
        require(spec["archive"] == bundle + ".tar.gz" and spec["root"] == bundle
                and spec["file"] == binary, "native build bundle mismatch")
        require(all(re.fullmatch(r"[0-9a-f]{64}", spec[key]) for key in ("sha256", "binary_sha256")), "invalid native digest")
    PRODUCT_SHA = pins["product"]["binary_sha256"]
    MATRIX_SHA = pins["harness"]["binary_sha256"]
    INPUTS = {
        "candidate": (BUNDLE + ".tar.gz", pins["product"]["sha256"], BUNDLE, "bin/decision-browser", PRODUCT_SHA),
        "baseline": ("baseline-v0.4.0.tar.gz", "093c219e7e3d595abc5e0da7256e2037c8ea3ed985d67e3e37cf38b29318fae0", BUNDLE, "bin/decision-browser", BASELINE_SHA),
        "matrix": (MATRIX_BUNDLE + ".tar.gz", pins["harness"]["sha256"], MATRIX_BUNDLE, "bin/product_matrix", MATRIX_SHA),
    }

SKILLS = (".agents/skills/decision-browser/SKILL.md", ".claude/skills/decision-browser/SKILL.md")


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sha(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def read(path):
    return json.loads(path.read_text())


def audit_archive(path, spec):
    _, expected, bundle, binary, executable_sha = spec
    require(sha(path) == expected, f"archive digest mismatch: {path.name}")
    with tarfile.open(path, "r:gz") as archive:
        members = archive.getmembers()
        names = [entry.name.rstrip("/") for entry in members]
        require(len(names) == len(set(names)), "duplicate archive paths")
        for entry in members:
            relative = PurePosixPath(entry.name)
            require(not relative.is_absolute() and ".." not in relative.parts,
                    "archive path escapes its bundle")
            if entry.name == "._" + bundle:
                require(entry.isfile() and entry.size <= 65_536, "unexpected AppleDouble metadata")
                continue
            require(relative.parts[0] == bundle and (entry.isfile() or entry.isdir()),
                    "unexpected archive root or non-regular entry")
            require(entry.mode & 0o7000 == 0, "privileged archive permissions")

        def contents(leaf):
            member = archive.getmember(bundle + "/" + leaf)
            require(member.isfile() and member.size <= 64 * 1024 * 1024, "bounded regular file required")
            return archive.extractfile(member).read()

        manifest = json.loads(contents("manifest.json"))
        require(manifest["target"] == "x86_64-unknown-linux-gnu", "unexpected artifact target")
        require(manifest["sha256"] == executable_sha, "manifest executable digest mismatch")
        if binary.endswith("product_matrix"):
            require(manifest["source_commit"] == SOURCE and manifest["matching_product_sha256"] == PRODUCT_SHA,
                    "matrix belongs to a different candidate")
        else:
            require(manifest["platform"] == "linux" and manifest["arch"] == "x64", "unexpected manifest platform")
        payload = contents(binary)
        require(hashlib.sha256(payload).hexdigest() == executable_sha, "inner executable digest mismatch")
        require(payload[:6] == b"\x7fELF\x02\x01" and struct.unpack_from("<H", payload, 18)[0] == 62,
                "ELF64 little-endian x86-64 executable required")
        require(archive.getmember(bundle + "/" + binary).mode & 0o111 != 0, "executable permission missing")
        sums = contents("SHA256SUMS").decode().splitlines()
        for line in sums:
            checksum, leaf = line.split("  ", 1)
            name = PurePosixPath(leaf)
            require(not name.is_absolute() and ".." not in name.parts, "unsafe checksum path")
            require(hashlib.sha256(contents(leaf)).hexdigest() == checksum, "inner checksum mismatch")
        require(any(line.endswith("  " + binary) for line in sums), "executable absent from checksums")
    return {"archive": str(path), "archive_sha256": expected, "executable_sha256": executable_sha,
            "target": manifest["target"], "manifest": manifest}


def preflight(inputs):
    reports = {name: audit_archive(inputs / spec[0], spec) for name, spec in INPUTS.items()}
    require((ROOT / "smoke-native-package.sh").is_file(), "bundled repository smoke script missing")
    return {"status": "PASS", "source_commit": SOURCE, "native_linux_execution": False,
            "scope": "archive, manifest and ELF audit only", "archives": reports,
            "runner_sha256": sha(__file__), "repository_smoke_sha256": sha(ROOT / "smoke-native-package.sh")}


def host_facts(attestation, chrome):
    require(platform.system() == "Linux" and platform.machine() == "x86_64", "native Linux x86_64 host required")
    require(os.geteuid() != 0, "run as a normal user so Chrome sandbox remains enabled")
    libc = os.confstr("CS_GNU_LIBC_VERSION") or ""
    version = re.fullmatch(r"glibc (\d+)\.(\d+)", libc)
    require(version and tuple(map(int, version.groups())) >= (2, 35), "glibc 2.35 or later required")
    require(attestation and attestation.strip(), "host attestation must identify x86_64 hardware or VM host")
    require(chrome.is_absolute() and chrome.is_file() and os.access(chrome, os.X_OK), "absolute executable Chrome path required")
    facts = {"kernel": platform.system(), "architecture": platform.machine(), "glibc": libc,
             "python": platform.python_version(), "source_commit": SOURCE,
             "host_attestation": attestation, "sandbox_enabled": True,
             "attestation_limit": "uname and ELF do not independently exclude cross-architecture emulation"}
    cpu_info = Path("/proc/cpuinfo")
    if cpu_info.is_file():
        facts["cpu_model"] = next((line.split(":", 1)[1].strip() for line in cpu_info.read_text().splitlines()
                                   if line.startswith("model name")), None)
    return facts


def extract(path, destination, spec):
    destination.mkdir()
    with tarfile.open(path, "r:gz") as archive:
        # audit_archive permits only fixed-root regular files and directories.
        members = [entry for entry in archive.getmembers() if entry.name != "._" + spec[2]]
        archive.extractall(destination, members=members)
    executable = destination / spec[2] / spec[3]
    require(sha(executable) == spec[4], "extracted digest mismatch")
    return executable


def run(label, command, output, environment, cwd, check=True, timeout=180):
    started = time.monotonic()
    with (output / (label + ".stdout")).open("wb") as stdout, (output / (label + ".stderr")).open("wb") as stderr:
        process = subprocess.Popen([str(part) for part in command], cwd=cwd, env=environment,
                                   stdout=stdout, stderr=stderr, start_new_session=True)
        try:
            code = process.wait(timeout=timeout)
        except BaseException:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait()
            raise
    save(output / (label + ".command.json"), {"command": list(map(str, command)), "code": code,
                                               "elapsed_seconds": round(time.monotonic() - started, 3)})
    require(not check or code == 0, f"{label} failed, see its saved stdout/stderr")
    return (output / (label + ".stdout")).read_bytes()


def seed_project(project):
    (project / ".codex").mkdir(parents=True)
    (project / ".codex/config.toml").write_text('model = "preserved-user-model"\n')
    (project / ".mcp.json").write_text('{"mcpServers":{"other":{"command":"preserved-server"}},"user":true}\n')


def snapshot(project):
    return tomllib.loads((project / ".codex/config.toml").read_text()), read(project / ".mcp.json")


def registrations(project, expected_sha, admission):
    codex, claude = snapshot(project)
    require(codex["model"] == "preserved-user-model", "unrelated Codex setting changed")
    require(claude["mcpServers"]["other"] == {"command": "preserved-server"} and claude["user"] is True,
            "unrelated Claude setting changed")
    records = [codex["mcp_servers"]["decision_browser"], claude["mcpServers"]["decision_browser"]]
    for record in records:
        require(record["args"] == ["serve", "--admission", admission], "registered admission policy mismatch")
        path = Path(record["command"]).resolve(strict=True)
        require(path.is_relative_to(project) and sha(path) == expected_sha, "registered runtime mismatch")
    require(records[0]["command"] == records[1]["command"], "clients registered different runtimes")
    return Path(records[0]["command"])


def assert_uninstalled(project):
    codex, claude = snapshot(project)
    require(codex == {"model": "preserved-user-model"}, "Codex uninstall did not restore original settings")
    require(claude == {"mcpServers": {"other": {"command": "preserved-server"}}, "user": True},
            "Claude uninstall did not restore original settings")
    require(all(not (project / name).exists() for name in SKILLS), "managed skill remains installed")


def interrupt_install(binary, work, output, environment):
    attempts = []
    for attempt in range(1, 9):
        project = work / f"interrupted-{attempt}"
        seed_project(project)
        config = project / ".codex/config.toml"
        config.write_text(config.read_text() + 'preserved_fixture = "' + "x" * 400_000 + '"\n')
        before = {name: (project / name).read_bytes() for name in (".codex/config.toml", ".mcp.json")}
        initial_inode = config.stat().st_ino
        intent = project / ".decision-browser-install/native-intent.json"
        observed = False
        command = [str(binary), "install", "both", "--project", str(project), "--json"]
        with (output / f"interrupt-{attempt}.stdout").open("wb") as stdout, (output / f"interrupt-{attempt}.stderr").open("wb") as stderr:
            child = subprocess.Popen(command, cwd=work, env=environment, stdout=stdout, stderr=stderr)
            deadline = time.monotonic() + 15
            while child.poll() is None and time.monotonic() < deadline:
                if intent.exists() and config.stat().st_ino != initial_inode:
                    observed = True
                    try:
                        child.send_signal(signal.SIGSTOP)
                        child.kill()
                    except ProcessLookupError:
                        pass
                    break
                time.sleep(0.0001)
            if child.poll() is None:
                child.kill()
            code = child.wait(timeout=10)
        row = {"attempt": attempt, "installer_pid": child.pid, "exit_code": code,
               "command": command, "observed_intent_and_changed_config": observed,
               "retained_intent": intent.exists(), "project": str(project)}
        attempts.append(row)
        save(output / "interruption-attempts.json", attempts)
        if not (observed and code < 0 and intent.exists()):
            continue
        retained = intent.read_bytes()
        changes = json.loads(retained)["changes"]
        changed = []
        for item in changes:
            target = project / item["path"]
            require(target.resolve().is_relative_to(project), "transaction target escapes owned project")
            previous = base64.b64decode(item["before"], validate=True) if item["before"] is not None else None
            desired = base64.b64decode(item["after"], validate=True) if item["after"] is not None else None
            current = target.read_bytes() if target.exists() else None
            require(current in (previous, desired), "interrupted transaction has unexpected bytes")
            if current != previous:
                changed.append(item["path"])
        require(changed, "retained transaction did not apply any target")
        staged = project / ".decision-browser-install/native-runtimes"
        runtime_files = list(staged.glob("*/decision-browser"))
        require(runtime_files, "interrupted transaction did not retain a staged runtime")
        for path in runtime_files:
            require(not path.is_symlink() and path.resolve().is_relative_to(staged.resolve()),
                    "staged runtime is outside the owned project")
        retained_runtimes = {str(path.relative_to(project)): sha(path) for path in runtime_files}
        require(all(checksum == PRODUCT_SHA for checksum in retained_runtimes.values()),
                "interrupted staged runtime has unexpected bytes")
        (output / "interrupted-native-intent.json").write_bytes(retained)
        preview = json.loads(run("recovery-preview", [binary, "recover-install", "--project", project, "--json"], output, environment, work))
        require(preview["reason"] == "incomplete_native_transaction" and intent.read_bytes() == retained,
                "recovery preview changed or misidentified the transaction")
        applied = json.loads(run("recovery-apply", [binary, "recover-install", "--project", project, "--apply", "--json"], output, environment, work))
        require(applied["status"] == "clear" and not intent.exists(), "recovery apply did not clear the transaction")
        require(all((project / name).read_bytes() == value for name, value in before.items()),
                "recovery did not restore exact original registration bytes")
        require(all(not (project / name).exists() for name in SKILLS), "recovery left managed skills")
        require(list((project / ".decision-browser-install").glob("native-recovered-*.json")), "recovery receipt missing")
        runtime_after = {str(path.relative_to(project)): sha(path) for path in staged.glob("*/decision-browser")}
        require(runtime_after == retained_runtimes, "recovery changed or removed a retained runtime")
        row.update(status="PASS", changed_targets=changed, preview=preview, applied=applied,
                   original_bytes_restored=True,
                   retained_runtime_count=len(runtime_after), retained_runtimes_before=retained_runtimes,
                   retained_runtimes_after=runtime_after)
        save(output / "interruption-attempts.json", attempts)
        return row
    raise RuntimeError("actual interrupted transaction was not captured in eight attempts; T17 remains incomplete")


def audit_installed_artifact(case, task, directory):
    require(case["run_id"] == task["run_id"], "artifact task run mismatch")
    require(len(case["artifacts"]) == 1, "one activation artifact required")
    artifact = case["artifacts"][0]
    require(task["artifact_ids"] == [artifact["id"]], "artifact identifier mismatch")
    identity = hashlib.sha256((case["run_id"] + "\0" + artifact["id"]).encode()).hexdigest()
    require(artifact["file"] == identity + ".bin", "artifact filename is not bound to the original run")
    path = directory / artifact["file"]
    require(path.is_file() and not path.is_symlink(), "original artifact file required")
    require(sorted(item.name for item in directory.iterdir()) == [path.name], "unexpected retained artifacts")
    contents = path.read_bytes()
    require(contents == b'{"checks_passed":2}', "original activation artifact bytes differ")
    require(artifact["bytes"] == len(contents) == 19 and sha(path) == artifact["sha256"],
            "retained artifact size or digest differs")
    return {"file": "installed-artifacts/" + path.name, "bytes": len(contents),
            "sha256": sha(path), "run_id": case["run_id"], "artifact_id": artifact["id"]}


def browser_smoke(binary, matrix, chrome, output, work, environment):
    decisions, errors = [], []
    artifacts = output / "installed-artifacts"
    artifacts.mkdir(mode=0o700)

    class LocalProvider(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            try:
                require(self.path == "/v1/systemone" and not self.headers.get("Authorization"), "unexpected provider endpoint")
                length = int(self.headers.get("Content-Length", "0"))
                require(0 < length < 1_048_576 and len(decisions) < 12, "local request bound exceeded")
                payload = json.loads(self.rfile.read(length))
                require(payload["model"] == "nimble-latest", "unexpected local model")
                choices = payload["questions"]["action"]["criteria"]
                selected = [(key, label) for key, label in choices.items() if label == 'Click "Activate"']
                require(len(selected) == 1, "native activation fixture action missing")
                key, label = selected[0]
                decisions.append({"selected": label, "offered": choices})
                body = json.dumps({"model": "nimble-latest", "usage": {"input_tokens": 1, "output_tokens": 1},
                    "answers": {"action": {"type": "choice", "choice": key, "confidence": 1,
                    "probabilities": {choice: float(choice == key) for choice in choices}}}}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            except Exception as error:
                errors.append(str(error))
                self.send_error(422, "Unexpected owned fixture request")

    with http.server.HTTPServer(("127.0.0.1", 0), LocalProvider) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        provider_env = dict(environment, PATH="/usr/bin:/bin", DECISION_BROWSER_ENDPOINT=f"http://127.0.0.1:{server.server_port}/v1/systemone",
                            DECISION_BROWSER_MODEL="nimble-latest", DECISION_BROWSER_CHROME=str(chrome),
                            DECISION_BROWSER_MATRIX_ARTIFACT_DIR=str(artifacts))
        result = output / "installed-browser.jsonl"
        try:
            run("installed-browser", [matrix, binary, PRODUCT_SHA, "local", result, "click"], output, provider_env, work)
        finally:
            server.shutdown()
            thread.join()
            save(output / "local-provider-decisions.json", decisions)
            save(output / "local-provider-errors.json", errors)
    require(not errors, "owned local provider rejected an unexpected request")
    rows = [json.loads(line) for line in result.read_text().splitlines()]
    require(len(rows) == 3, "expected one manifest, fixture result and summary")
    manifest, case, summary = rows
    require(manifest["binary_sha256"] == PRODUCT_SHA and manifest["harness_sha256"] == MATRIX_SHA,
            "installed browser smoke provenance mismatch")
    require(manifest["binary"] == str(binary) and manifest["provider"] == "local", "smoke did not use registered installed runtime")
    require(manifest["platform"] == "linux" and manifest["architecture"] == "x86_64", "matrix target mismatch")
    require(case["fixture_variant"] == "native_activation_form", "unexpected activation fixture variant")
    require(case["confirmed"] and case["oracle"] and case["fixture_observation"]["success"], "fixture oracle failed")
    require(case["fixture_observation"]["observed"] == [{"name": "activate", "order": None, "query": None}],
            "activation oracle recorded an unexpected event sequence")
    require(case["verification"] == {"page_checks": "verified", "external_effect": "verified"},
            "browser result and independent oracle disagree")
    expected_artifact = hashlib.sha256(b'{"checks_passed":2}').hexdigest()
    require(len(case["artifacts"]) == 1 and case["artifacts"][0]["sha256"] == expected_artifact,
            "activation check artifact mismatch")
    require(case["start_task_calls"] == 1 and case["startup_forms"] == case["step_forms"] == 0,
            "unexpected start or admission count")
    require(case["server_exited_cleanly"] and case["usage_complete"] and case["error"] is None, "installed MCP did not finish cleanly")
    task = case["snapshot"]["result"]
    require(task["run_id"] == case["run_id"] and task["terminal"] == task["functional"] == "verified", "installed task failed")
    retained_artifact = audit_installed_artifact(case, task, artifacts)
    require(task["usage"]["steps"] == task["usage"]["calls"] == len(decisions) == 1,
            "activation count or provider count mismatch")
    require(summary["confirmed"] == 1 and summary["calls_complete"], "matrix summary incomplete")
    require(not list(Path(environment["TMPDIR"]).glob("decision-browser-rust-cdp-*")), "owned Chrome profile retained")
    return {"status": "PASS", "run_id": case["run_id"], "variant": case["fixture_variant"],
            "oracle": case["fixture_observation"], "provider_calls": len(decisions), "external_provider_calls": 0,
            "raw_sha256": sha(result), "artifacts": case["artifacts"], "retained_artifact": retained_artifact}


def qualify(args, provenance):
    chrome = args.chrome.resolve(strict=True)
    host = host_facts(args.host_attestation, chrome)
    output = args.output.resolve()
    require(not output.exists(), "choose a new evidence output directory")
    output.mkdir(mode=0o700, parents=True)
    work = output / "work"
    work.mkdir(mode=0o700)
    for name in ("xdg-config", "xdg-cache", "tmp", "empty-path"):
        (work / name).mkdir(mode=0o700)
    environment = {"TMPDIR": str(work / "tmp"), "PATH": str(work / "empty-path"),
                   "LANG": "C.UTF-8", "XDG_CONFIG_HOME": str(work / "xdg-config"),
                   "XDG_CACHE_HOME": str(work / "xdg-cache"),
                   "DECISION_BROWSER_PROVIDER": "local", "DECISION_BROWSER_CHROME": str(chrome),
                   "DECISION_BROWSER_CONFIG_FILE": str(work / "absent-provider.json")}
    if "HOME" in os.environ:
        environment["HOME"] = os.environ["HOME"]
    save(output / "preflight.json", provenance)
    save(output / "host.json", host)
    result = {"status": "INCOMPLETE", "source_commit": SOURCE, "platform": "linux", "architecture": "x86_64",
              "native_human_acceptance": False, "paid_provider_calls": 0, "external_model_calls": 0,
              "legacy_later_boot_recovery": "not_run_requires_actual_later_boot"}
    try:
        host["chrome_version"] = run("chrome-version", [chrome, "--version"], output, dict(environment, PATH="/usr/bin:/bin"), work).decode().strip()
        save(output / "host.json", host)
        binary = extract(args.inputs / INPUTS["candidate"][0], work / "candidate", INPUTS["candidate"])
        baseline = extract(args.inputs / INPUTS["baseline"][0], work / "baseline", INPUTS["baseline"])
        matrix = extract(args.inputs / INPUTS["matrix"][0], work / "matrix", INPUTS["matrix"])
        candidate = work / "smoke-inputs"
        candidate.mkdir()
        name = BUNDLE + ".tar.gz"
        shutil.copyfile(args.inputs / INPUTS["candidate"][0], candidate / name)
        (candidate / "SHA256SUMS").write_text(INPUTS["candidate"][1] + "  " + name + "\n")
        shell = shutil.which("sh")
        require(shell, "POSIX shell unavailable")
        run("package-smoke", [shell, ROOT / "smoke-native-package.sh", candidate], output,
            dict(environment, PATH="/usr/bin:/bin"), work)

        clean, upgrade = work / "clean project with spaces", work / "upgrade project with spaces"
        seed_project(clean)
        seed_project(upgrade)
        run("baseline-install", [baseline, "install", "both", "--admission", "standard_form", "--project", upgrade, "--json"], output, environment, work)
        registrations(upgrade, BASELINE_SHA, "standard_form")
        save(output / "baseline-registrations.json", snapshot(upgrade))
        run("upgrade-v04", [binary, "upgrade", "both", "--project", upgrade, "--json"], output, environment, work)
        upgraded = registrations(upgrade, PRODUCT_SHA, "standard_form")
        run("clean-install", [binary, "install", "both", "--project", clean, "--json"], output, environment, work)
        installed = registrations(clean, PRODUCT_SHA, "task_scope")
        for label, project in (("clean", clean), ("upgrade", upgrade)):
            doctor = json.loads(run(label + "-doctor", [binary, "doctor", "--project", project, "--json"], output, environment, work))
            require(doctor["status"] == "clear" and all(item["registration_matches"] for item in doctor["clients"].values()),
                    label + " doctor did not confirm both registrations")
        save(output / "installed-paths.json", {"clean": str(installed), "upgraded": str(upgraded), "binary_sha256": PRODUCT_SHA})
        probe = json.loads(run("installed-probe", [installed, "probe-browser"], output,
                               dict(environment, PATH="/usr/bin:/bin"), clean))
        require(probe["status"] == "verified", "installed native Chrome probe failed")
        result["installed_browser"] = browser_smoke(installed, matrix, chrome, output, work, environment)
        result["interrupted_install_recovery"] = interrupt_install(binary, work, output, environment)
        for label, project in (("clean", clean), ("upgrade", upgrade)):
            run("uninstall-" + label, [binary, "uninstall", "both", "--project", project, "--json"], output, environment, work)
            assert_uninstalled(project)
        result.update(status="PASS", package_sha256=INPUTS["candidate"][1], binary_sha256=PRODUCT_SHA,
                      clean_default_admission="task_scope", upgraded_admission="standard_form",
                      tagged_baseline_archive_sha256=INPUTS["baseline"][1], unrelated_settings_preserved=True,
                      uninstall_verified=True, native_linux_execution=True, host_attestation=args.host_attestation,
                      source_suite="not_run_in_package_lifecycle", human_T16="not_run_in_package_lifecycle")
    except BaseException as error:
        result["error"] = type(error).__name__ + ": " + str(error)
        raise
    finally:
        result["evidence_sha256"] = {str(path.relative_to(output)): sha(path) for path in sorted(output.glob("*")) if path.is_file()}
        result["retained_test_workspace"] = str(work)
        save(output / "verification.json", result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate-pins", type=Path, required=True)
    parser.add_argument("--inputs", type=Path, default=ROOT / "inputs")
    parser.add_argument("--preflight", action="store_true", help="audit archives locally without executing their binaries")
    parser.add_argument("--output", type=Path, help="new absolute evidence directory on the native Linux host")
    parser.add_argument("--chrome", type=Path, help="absolute native Chrome/Chromium executable path")
    parser.add_argument("--host-attestation", help="host operator statement identifying x86_64 hardware or x86_64 VM host")
    args = parser.parse_args()
    configure_pins(args.candidate_pins.resolve(strict=True))
    args.inputs = args.inputs.resolve(strict=True)
    if not args.preflight:
        require(platform.system() == "Linux" and platform.machine() == "x86_64", "native Linux x86_64 host required")
        require(args.output and args.output.is_absolute() and args.chrome and args.chrome.is_absolute(),
                "--output and --chrome must be absolute paths")
    provenance = preflight(args.inputs)
    result = provenance if args.preflight else qualify(args, provenance)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
