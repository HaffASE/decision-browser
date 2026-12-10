"""Narrow frozen T17 helper reuse: audit, install registration, one native activation fixture."""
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



SOURCE="6d42054adeec251d04a9828b1cc3003f1c12926d"
PRODUCT_SHA="abb135370b570f7872e189b269a4192015f57e66aa7fa52837c12d8b7b1f193f"
MATRIX_SHA="0308d53b63a571a43a7b4c0ee11eb251032a882d23fb89087a178d33b7264e48"
SKILLS=(".agents/skills/decision-browser/SKILL.md",".claude/skills/decision-browser/SKILL.md")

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
    save(output / (label + ".command.json"), {"command": list(map(str, command)), "pid": process.pid, "code": code,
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


def browser_smoke(binary, matrix, chrome, output, work, environment):
    decisions, errors = [], []

    class LocalProvider(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            try:
                require(self.path == "/v1/systemone" and not self.headers.get("Authorization"), "unexpected provider endpoint")
                length = int(self.headers.get("Content-Length", "0"))
                require(0 < length < 1_048_576 and len(decisions) < 1, "local request bound exceeded")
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
                            DECISION_BROWSER_MATRIX_ARTIFACT_DIR=str(output / "artifacts"))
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
    require(task["usage"]["steps"] == task["usage"]["calls"] == len(decisions) == 1,
            "activation count or provider count mismatch")
    require(summary["confirmed"] == 1 and summary["calls_complete"], "matrix summary incomplete")
    require(not list(Path(environment["TMPDIR"]).glob("decision-browser-rust-cdp-*")), "owned Chrome profile retained")
    return {"status": "PASS", "run_id": case["run_id"], "variant": case["fixture_variant"],
            "oracle": case["fixture_observation"], "provider_calls": len(decisions), "external_provider_calls": 0,
            "raw_sha256": sha(result), "artifacts": case["artifacts"]}
