#!/usr/bin/env python3
"""One-shot paid Linux T15/T18 execution with bounded calls and sanitized evidence."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import time


HERE = Path(__file__).resolve().parent
SOURCE = "8ff5f145524254e7a8f8ab316be0a06889489349"
PHASE = os.environ.get("PAID_PHASE", "linux")
if PHASE not in ("linux", "macos"):
    raise RuntimeError("unknown native phase")
PRODUCT_SHA = {"linux": "d4e596b02e3ff1b27aa9c2b021094699da977772426bf07336a64c55a0b9188f",
               "macos": "669e8736b7a5f5bbbb1ece08975624593f79b38e84136154eef28eaa4a55c19c"}[PHASE]
MATRIX_SHA = {"linux": "7cf6b1fa19b9616280a1e50032e9baea60f1a4c51ac4d851c06773e0431998fd",
              "macos": "34479efe45087334d97d017520854add6471030ac55273a9d836f45f71381c8f"}[PHASE]
TARGET = "x86_64-unknown-linux-gnu" if PHASE == "linux" else "aarch64-apple-darwin"
PLATFORM = {"linux": ("Linux", "x86_64", "X64", "linux", "x86_64"),
            "macos": ("Darwin", "arm64", "ARM64", "macos", "aarch64")}[PHASE]
ARTIFACTS = {
    "product": ("candidate.tar.gz", "921918bac462440a6ae5970277dee9abe57c3217879d82f29fb936b8d2457134",
                "decision-browser-0.4.0-x86_64-unknown-linux-gnu", "bin/decision-browser", PRODUCT_SHA),
    "matrix": ("product-matrix.tar.gz", "99267145f735ee10d4294e9012181293307a6a5ae0df2f2d4ef649368081f9a2",
               "decision-browser-product-matrix-8ff5f14-x86_64-unknown-linux-gnu", "bin/product_matrix", MATRIX_SHA),
}
if PHASE == "macos":
    ARTIFACTS = {
        "product": ("candidate-macos.tar.gz", "d3dfaaf6ab7a5edcb8f8a54858388eb1a434840b6df4f6568c8a8a9391cbe03e",
                    "decision-browser-0.4.0-aarch64-apple-darwin", "bin/decision-browser", PRODUCT_SHA),
        "matrix": ("product-matrix-macos", MATRIX_SHA, None, None, MATRIX_SHA),
    }
KEYS = {"jev": "TYPESAFE_API_KEY", "luna": "OPENAI_API_KEY", "gemini": "OPENCODE_API_KEY"}
EXTRA_ATTEMPTS = {"luna": 3} if PHASE == "linux" else {"luna": 3, "gemini": 10}
CAPS = {route: 312 + 12 * EXTRA_ATTEMPTS.get(route, 0) for route in KEYS}
SYNTHETIC = {"hotel", "calendar", "consent", "below_fold", "article", "autocomplete", "delayed_menu"}
PRODUCTS = "public_google_products"


def require(value, message):
    if not value:
        raise RuntimeError(message)


def sha(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")


def read(path):
    return json.loads(path.read_text())


def now():
    return {"utc": datetime.now(timezone.utc).isoformat(), "epoch_ns": time.time_ns()}


def corpus():
    document = read(HERE / "cases.json")
    require(document["product_source_commit"] == SOURCE, "case source mismatch")
    cases = document["cases"]
    require(len(cases) == 21 and len({row["name"] for row in cases}) == 21, "case inventory must contain 21 unique cases")
    require(sum(row["max_provider_calls"] for row in cases) == 312, "full matrix call cap mismatch")
    return cases


def native_binary(payload):
    if PHASE == "linux":
        return payload[:6] == b"\x7fELF\x02\x01" and struct.unpack_from("<H", payload, 18)[0] == 62
    return payload[:4] == b"\xcf\xfa\xed\xfe" and struct.unpack_from("<I", payload, 4)[0] == 0x0100000C


def audit():
    result = {}
    corpus()
    for label, (filename, expected, bundle, executable, binary_sha) in ARTIFACTS.items():
        path = HERE / "inputs" / filename
        require(sha(path) == expected, "frozen archive digest mismatch")
        if bundle is None:
            require(native_binary(path.read_bytes()), "native macOS arm64 harness required")
            require(path.stat().st_mode & 0o111 != 0, "harness executable bit missing")
            result[label] = {"binary_sha256": binary_sha, "target": TARGET}
            continue
        with tarfile.open(path, "r:gz") as archive:
            members = archive.getmembers()
            names = [entry.name.rstrip("/") for entry in members]
            require(len(names) == len(set(names)), "duplicate archive path")
            for entry in members:
                relative = PurePosixPath(entry.name)
                require(not relative.is_absolute() and ".." not in relative.parts, "unsafe archive path")
                if entry.name == "._" + bundle:
                    require(entry.isfile() and entry.size <= 65_536, "invalid AppleDouble metadata")
                    continue
                require(relative.parts[0] == bundle and (entry.isfile() or entry.isdir()), "unexpected archive entry")
                require(entry.mode & 0o7000 == 0, "privileged archive entry")
            def contents(leaf):
                entry = archive.getmember(bundle + "/" + leaf)
                require(entry.isfile() and entry.size <= 64 * 1024 * 1024, "bounded regular archive file required")
                return archive.extractfile(entry).read()
            manifest = json.loads(contents("manifest.json"))
            payload = contents(executable)
            require(manifest["target"] == TARGET and manifest["sha256"] == binary_sha,
                    "manifest target or digest mismatch")
            require(hashlib.sha256(payload).hexdigest() == binary_sha, "executable digest mismatch")
            require(native_binary(payload), "native executable target mismatch")
            require(archive.getmember(bundle + "/" + executable).mode & 0o111 != 0, "executable bit missing")
            if label == "matrix":
                require(manifest["source_commit"] == SOURCE and manifest["matching_product_sha256"] == PRODUCT_SHA,
                        "matrix/product source binding mismatch")
            for line in contents("SHA256SUMS").decode().splitlines():
                checksum, leaf = line.split("  ", 1)
                relative = PurePosixPath(leaf)
                require(not relative.is_absolute() and ".." not in relative.parts, "unsafe inner checksum")
                require(hashlib.sha256(contents(leaf)).hexdigest() == checksum, "inner checksum mismatch")
        result[label] = {"archive_sha256": expected, "binary_sha256": binary_sha, "target": manifest["target"]}
    return {"status": "PASS", "native_phase": PHASE, "product_source_commit": SOURCE, "archives": result,
            "runner_sha256": sha(__file__), "case_inventory_sha256": sha(HERE / "cases.json")}


def require_host():
    require((platform.system(), platform.machine()) == PLATFORM[:2], "selected native host required")
    require(os.geteuid() != 0, "normal runner user required")
    require(os.environ.get("RUNNER_ARCH") == PLATFORM[2] and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted",
            "GitHub-hosted native provenance required")
    require(os.environ.get("GITHUB_RUN_ATTEMPT") == "1", "paid workflow reruns are prohibited")


def root_path():
    require_host()
    root = Path(os.environ["PAID_ROOT"])
    parent = Path("/tmp") if PHASE == "linux" else Path("/private/tmp")
    require(root.is_absolute() and root.parent.parent == parent and root.parent.resolve() == root.parent,
            "short real /tmp workspace required")
    require(root.parent.stat().st_uid == os.geteuid() and root.parent.stat().st_mode & 0o777 == 0o700,
            "private runner workspace required")
    return root


def prepare():
    root = root_path()
    require(not root.exists(), "paid workspace already exists")
    root.mkdir(mode=0o700)
    for directory in ("results", "private", "state", "tmp", "bin"):
        (root / directory).mkdir(mode=0o700)
    proof = audit()
    if PHASE == "linux":
        release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
        require(release["ID"].strip('"') == "ubuntu" and release["VERSION_ID"].strip('"') == "22.04", "Ubuntu 22.04 required")
        os_version = release["PRETTY_NAME"].strip('"')
    else:
        os_version = platform.mac_ver()[0]
        require(os_version.split(".")[0] == "15", "macOS 15 required")
    require(sys.version_info[:2] == (3, 12), "preinstalled native Python 3.12 required")
    chrome = (shutil.which("google-chrome") or shutil.which("google-chrome-stable")) if PHASE == "linux" else "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    require(chrome and Path(chrome).is_absolute(), "native Chrome not available")
    longest = "t18-luna-products-3" if PHASE == "linux" else "t18-gemini-products-10"
    socket_path = root / "tmp" / longest / "com.google.Chrome.XXXXXX/SingletonSocket"
    require(len(os.fsencode(socket_path)) <= (90 if PHASE == "linux" else 100), "Chrome socket path exceeds reserved bound")
    for label, (filename, _, bundle, executable, _) in ARTIFACTS.items():
        destination = root / "bin" / label
        destination.mkdir()
        if bundle is None:
            target = destination / "product_matrix"
            shutil.copyfile(HERE / "inputs" / filename, target)
            target.chmod(0o700)
            proof[label + "_path"] = str(target)
            continue
        with tarfile.open(HERE / "inputs" / filename, "r:gz") as archive:
            archive.extractall(destination, members=[entry for entry in archive.getmembers() if entry.name != "._" + bundle])
        proof[label + "_path"] = str(destination / bundle / executable)
    proof.update({"status": "prepared", "paid_calls_started": False, "chrome_path": chrome,
        "prepared_at": now(),
        "chrome_version": subprocess.check_output([chrome, "--version"], text=True).strip(),
        "os_version": os_version, "native_phase": PHASE,
        "libc": os.confstr("CS_GNU_LIBC_VERSION") if PHASE == "linux" else "macOS system libc",
        "architecture": platform.machine(), "runner_arch": os.environ["RUNNER_ARCH"],
        "runner_environment": os.environ["RUNNER_ENVIRONMENT"], "effective_uid": os.geteuid(),
        "python_version": platform.python_version(), "python_executable": sys.executable,
        "ci_commit": os.environ["GITHUB_SHA"], "github_run_id": os.environ["GITHUB_RUN_ID"],
        "github_run_attempt": os.environ["GITHUB_RUN_ATTEMPT"], "socket_path_bytes": len(os.fsencode(socket_path)),
        "route_call_caps": CAPS, "human_admission": "synthetic_fixture_only",
        "billing_verified": False})
    save(root / "state/prepared.json", proof)
    save(root / "results/provenance.json", proof)


def unsigned(value):
    return isinstance(value, int) and not isinstance(value, bool) and value >= 0


def validate_jsonl(path, route, case_names, exit_code, product, matrix):
    records = [json.loads(line) for line in path.read_text().splitlines()]
    require(len(records) == len(case_names) + 2, "incomplete matrix output")
    manifest, rows, summary = records[0], records[1:-1], records[-1]
    ceilings = {case["name"]: case["max_provider_calls"] for case in corpus()}
    ceiling = sum(ceilings[name] for name in case_names)
    require(manifest.get("type") == "manifest" and manifest.get("provider") == route, "matrix manifest route mismatch")
    require(manifest.get("cases") == case_names and manifest.get("max_provider_calls") == ceiling, "matrix manifest case or call ceiling mismatch")
    require(manifest.get("binary_sha256") == PRODUCT_SHA and manifest.get("harness_sha256") == MATRIX_SHA,
            "matrix executable provenance mismatch")
    require(manifest.get("binary") == str(product) and sha(product) == PRODUCT_SHA and sha(matrix) == MATRIX_SHA,
            "matrix did not use frozen binaries")
    require(manifest.get("attempts_per_case") == 1 and manifest.get("synthetic_step_forms") is True,
            "matrix attempt or synthetic form policy mismatch")
    require(manifest.get("admission_mode") == "task_scope" and manifest.get("browser_mode") == "isolated",
            "matrix admission or browser scope mismatch")
    require(manifest.get("platform") == PLATFORM[3] and manifest.get("architecture") == PLATFORM[4], "matrix target mismatch")
    require([row.get("case") for row in rows] == case_names, "first-attempt case sequence mismatch")
    run_ids, calls, confirmed = [], 0, 0
    outcomes = []
    for row in rows:
        name = row["case"]
        require(row.get("type") == "case" and row.get("provider") == route, "invalid case identity")
        require(row.get("start_task_calls") == 1 and row.get("startup_forms") == 0, "missing or duplicate task start")
        run_id = row.get("run_id")
        require(isinstance(run_id, str) and run_id.startswith("run-") and run_id not in run_ids, "duplicate or missing run_id")
        run_ids.append(run_id)
        result = row.get("snapshot", {}).get("result", {})
        require(result.get("run_id") == run_id and result.get("terminal") not in (None, "queued", "running", "awaiting_human_admission"),
                "missing final result for original run")
        require(row.get("usage_complete") is True and row.get("server_exited_cleanly") is True,
                "incomplete final usage or unclosed MCP")
        total_time = result.get("timings", {}).get("total")
        require(isinstance(total_time, (int, float)) and not isinstance(total_time, bool)
                and math.isfinite(total_time) and total_time >= 0, "missing final timing")
        usage = result.get("usage", {})
        require(all(unsigned(usage.get(key)) for key in ("calls", "steps", "input_bytes", "output_bytes", "stored_bytes")),
                "missing final counter")
        require(usage["calls"] <= ceilings[name], "case exceeded its approved call bound")
        require(row.get("request", {}).get("limits", {}).get("max_provider_calls") == ceilings[name], "request call bound changed")
        require(row.get("synthetic_step_forms_enabled") == (name in SYNTHETIC), "synthetic scope changed")
        exchanges = row.get("synthetic_form_exchanges")
        require(isinstance(exchanges, list) and row.get("step_forms") == len(exchanges), "step form counter mismatch")
        require(all(exchange.get("scope", {}).get("run_id") == run_id for exchange in exchanges), "form belongs to another run")
        proposal_ids = [exchange.get("scope", {}).get("proposal_id") for exchange in exchanges]
        require(all(isinstance(value, str) and value for value in proposal_ids)
                and len(proposal_ids) == len(set(proposal_ids)), "repeated or missing form proposal identity")
        require(isinstance(row.get("confirmed"), bool), "missing semantic outcome")
        if row["confirmed"]:
            require(result.get("terminal") == result.get("functional") == "verified" and row.get("artifacts"), "false confirmed outcome")
            if name == PRODUCTS:
                require(result.get("last_url") == "https://about.google/products/", "Products result URL mismatch")
            else:
                require(row.get("oracle") is True and row.get("fixture_observation", {}).get("success") is True,
                        "confirmed result conflicts with independent fixture")
            confirmed += 1
        calls += usage["calls"]
        outcomes.append({"provider": route, "case": name, "run_id": run_id, "confirmed": row["confirmed"], "calls": usage["calls"],
                         "terminal": result["terminal"], "reason": result.get("reason"), "error": row.get("error")})
    require(summary.get("type") == "summary" and summary.get("provider") == route and summary.get("cases") == len(case_names),
            "invalid matrix summary")
    require(summary.get("attempts_per_case") == 1 and summary.get("binary_sha256") == PRODUCT_SHA,
            "summary attempt or product binding mismatch")
    require(summary.get("calls_complete") is True and summary.get("incomplete_usage_cases") == [], "summary usage incomplete")
    require(summary.get("calls") == calls <= ceiling and summary.get("confirmed") == confirmed, "summary counters disagree")
    require(exit_code == (0 if confirmed == len(rows) else 1), "unexpected harness exit status")
    return {"status": "recorded_complete", "provider": route, "case_count": len(rows), "confirmed": confirmed,
            "provider_calls": calls, "provider_call_cap": ceiling, "run_ids": run_ids, "outcomes": outcomes,
            "process_exit_code": exit_code, "semantic_qualification_passed": confirmed == len(rows),
            "billing_verified": False}


def redact(data, secret):
    require(secret, "route secret is absent")
    variants = {secret.encode(), json.dumps(secret, ensure_ascii=False)[1:-1].encode()}
    for needle in sorted(variants, key=len, reverse=True):
        data = data.replace(needle, b"[REDACTED_ROUTE_CREDENTIAL]")
    return data


def execute(route, label, case_names):
    root = root_path()
    prepared = read(root / "state/prepared.json")
    require(prepared["runner_sha256"] == sha(__file__), "runner changed after preflight")
    key_name = KEYS[route]
    require(os.environ.get(key_name), "route credential is absent")
    secret = os.environ[key_name]
    require(not any(os.environ.get(name) for name in KEYS.values() if name != key_name),
            "another route credential reached this route step")
    product, matrix = Path(prepared["product_path"]), Path(prepared["matrix_path"])
    require(sha(product) == PRODUCT_SHA and sha(matrix) == MATRIX_SHA, "frozen executable changed")
    if label.startswith("t18-"):
        prior = read(root / "results" / ("t15-" + route + "-validation.json"))
        require(prior["status"] == "recorded_complete", "T18 requires the original route T15 counters")
        receipts = [read(path) for path in (root / "results").glob("t18-" + route + "-products-*-validation.json")]
        require(prior["provider_calls"] + sum(row["provider_calls"] for row in receipts) + 12 <= CAPS[route],
                "route call budget would be exceeded")
    started = now()
    # An exclusive persistent claim prevents a second execution even after failure.
    claim = root / "state" / (label + ".claimed.json")
    with claim.open("x") as stream:
        json.dump({"label": label, "provider": route, "started": started, "attempt": 1}, stream)
    private = root / "private" / label
    private.mkdir(mode=0o700)
    tmp = root / "tmp" / label
    tmp.mkdir(mode=0o700)
    raw = private / "raw.jsonl"
    command = [str(matrix), str(product), PRODUCT_SHA, route, str(raw), "--synthetic-step-forms"]
    if case_names == [PRODUCTS]:
        command.append(PRODUCTS)
    environment = {"PATH": "/usr/bin:/bin", "TMPDIR": str(tmp), "DECISION_BROWSER_CHROME": prepared["chrome_path"], key_name: secret}
    if "HOME" in os.environ:
        environment["HOME"] = os.environ["HOME"]
    process, failure, code = None, None, None
    try:
        with (private / "stdout").open("wb") as stdout, (private / "stderr").open("wb") as stderr:
            process = subprocess.Popen(command, cwd=root, env=environment, stdout=stdout, stderr=stderr, start_new_session=True)
            code = process.wait(timeout=2700 if len(case_names) == 21 else 120)
    except BaseException as error:
        failure = type(error).__name__
        if process and process.poll() is None:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
        if process:
            code = process.returncode
    finally:
        ended = now()
        window = {"label": label, "provider": route, "start": started, "end": ended, "process_exit_code": code,
                  "original_attempt_only": True, "cost_currency": None, "cost_amount": None, "billing_verified": False}
        save(root / "results" / (label + "-charge-window.json"), window)
        redactions = False
        for source_name, public_suffix in (("stdout", ".stdout.log"), ("stderr", ".stderr.log"), ("raw.jsonl", ".jsonl")):
            source = private / source_name
            if source.is_file():
                original = source.read_bytes()
                clean = redact(original, secret)
                redactions |= clean != original
                (root / "results" / (label + public_suffix)).write_bytes(clean)
        receipt = {"status": "incomplete", "label": label, "provider": route,
                   "failure": failure, "credential_redactions": redactions, "billing_verified": False}
        try:
            require(failure is None and code in (0, 1), "route process failed or exceeded its time bound")
            require(not redactions, "credential unexpectedly appeared in subprocess output")
            receipt.update(validate_jsonl(root / "results" / (label + ".jsonl"), route, case_names, code, product, matrix))
        except Exception as error:
            receipt["validation_error"] = str(error)
        save(root / "results" / (label + "-validation.json"), receipt)
    require(receipt["status"] == "recorded_complete", "paid first outcomes were not structurally complete; inspect sanitized validation receipt")
    print(json.dumps({key: receipt[key] for key in ("label", "provider", "status", "confirmed", "case_count", "provider_calls")}))


def final():
    root = root_path()
    labels = ["t15-" + route for route in KEYS]
    labels += ["t18-" + route + "-products-" + str(attempt)
               for route, count in EXTRA_ATTEMPTS.items() for attempt in range(1, count + 1)]
    receipts = [read(root / "results" / (label + "-validation.json")) for label in labels]
    require(all(row["status"] == "recorded_complete" for row in receipts), "first outcomes incomplete")
    ids = [run_id for row in receipts for run_id in row["run_ids"]]
    expected_attempts = 63 + sum(EXTRA_ATTEMPTS.values())
    require(len(ids) == len(set(ids)) == expected_attempts, "duplicate paid task identity")
    totals = {route: sum(row["provider_calls"] for row in receipts if row["provider"] == route) for route in KEYS}
    require(all(totals[route] <= CAPS[route] for route in KEYS), "approved route call cap exceeded")
    complete = all(row["semantic_qualification_passed"] for row in receipts)
    windows = [read(root / "results" / (label + "-charge-window.json")) for label in labels]
    phase_window = {"start": min((row["start"] for row in windows), key=lambda row: row["epoch_ns"]),
                    "end": max((row["end"] for row in windows), key=lambda row: row["epoch_ns"])}
    proof = {"status": "PASS" if complete else "INCOMPLETE", "execution_records_complete": True,
             "native_phase": PHASE, "phase_charge_attribution_window": phase_window,
             "scope": "native T15 63 first attempts and separately recorded T18 Products attempts",
             "platform": PLATFORM[3], "architecture": PLATFORM[4],
             "product_source_commit": SOURCE, "product_sha256": PRODUCT_SHA, "matrix_sha256": MATRIX_SHA,
             "first_attempts": expected_attempts, "provider_calls": totals, "provider_call_caps": CAPS,
             "confirmed": sum(row["confirmed"] for row in receipts), "billing_verified": False,
             "human_admission": "synthetic_fixture_only", "native_human_acceptance": False,
             "unconfirmed_cases": [{"series": row["label"], **outcome}
                                   for row in receipts for outcome in row["outcomes"] if not outcome["confirmed"]]}
    save(root / "results/qualification.json", proof)
    require(complete, "semantic qualification remains incomplete; all first outcomes are retained")


def collect():
    root = Path(os.environ["PAID_ROOT"])
    results = root / "results"
    results.mkdir(mode=0o700, parents=True, exist_ok=True)
    upload = root / "upload"
    upload.mkdir(mode=0o700)
    for path in sorted(results.iterdir()):
        if path.is_file() and not path.is_symlink():
            shutil.copyfile(path, upload / path.name)
    save(upload / "artifact-manifest.json", {path.name: sha(path) for path in sorted(upload.iterdir()) if path.is_file()})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("audit", "prepare", "route", "t18", "final", "collect"))
    parser.add_argument("--provider", choices=tuple(KEYS))
    args = parser.parse_args()
    if args.mode == "audit":
        print(json.dumps(audit(), indent=2))
    elif args.mode == "prepare":
        prepare()
    elif args.mode == "route":
        require(args.provider, "route must be selected")
        execute(args.provider, "t15-" + args.provider, [row["name"] for row in corpus()])
    elif args.mode == "t18":
        route = args.provider or "luna"
        require(route in EXTRA_ATTEMPTS, "T18 route is outside the selected phase")
        for attempt in range(1, EXTRA_ATTEMPTS[route] + 1):
            execute(route, "t18-" + route + "-products-" + str(attempt), [PRODUCTS])
    elif args.mode == "final":
        final()
    else:
        collect()


if __name__ == "__main__":
    main()
