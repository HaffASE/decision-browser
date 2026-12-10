#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/t19-common-chrome-aa87ece-linux"
evidence="$GITHUB_WORKSPACE/t19-native-evidence"
python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --initialize
exec 3>&2
exec 2>"$evidence/runner.stderr"
finish() {
    original_status=$?
    trap - EXIT
    set +e
    python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --exit-code "$original_status"
    seal_status=$?
    cat "$evidence/runner.stderr" >&3
    if [ "$original_status" -ne 0 ]; then exit "$original_status"; fi
    exit "$seal_status"
}
trap finish EXIT
python -B "$driver/validate_probe.py" --payload "$driver" --handoff-only
python - "$evidence" <<'PY_HOST'
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
assert os.environ["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/t19-common-chrome-aa87ece-linux-keyless-v2-20261210"
assert os.environ["GITHUB_JOB"] == "t19-common-chrome-linux-amd64"
assert os.environ["GITHUB_RUN_ATTEMPT"] == "1" and event["before"] == "0" * 40
assert event["after"] == os.environ["GITHUB_SHA"]
assert subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], text=True).split() == [os.environ["GITHUB_SHA"], "aa87ece2878ded0b08362456d49e79d7a4ffd799"]
assert subprocess.check_output(["git", "rev-parse", "HEAD^1^{tree}"], text=True).strip() == "7b18e392343d29fada3923189b6623b280e08cb1"
assert platform.system() == "Linux" and platform.machine() == "x86_64"
assert platform.freedesktop_os_release()["ID"] == "ubuntu" and platform.freedesktop_os_release()["VERSION_ID"] == "22.04"
assert os.getuid() != 0 and not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
(Path(sys.argv[1]) / "native-host.json").write_text(json.dumps({
    "system": platform.system(), "machine": platform.machine(), "kernel": platform.release(),
    "ubuntu": platform.freedesktop_os_release()["VERSION_ID"], "uid": os.getuid(),
    "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
    "github_job": os.environ["GITHUB_JOB"], "github_run_attempt": 1,
}, indent=2) + "\n")
PY_HOST

runtime="$(mktemp -d /tmp/ct19.XXXXXX)"
python -B "$driver/prepare_chrome.py" --evidence "$evidence" --scratch "$runtime" > "$evidence/chrome-binary.txt"
python - "$driver" "$evidence" "$runtime" <<'PY_PROBE'
import json
import os
from pathlib import Path
import signal
import subprocess
import sys

driver, evidence, runtime = map(Path, sys.argv[1:])
binary = (evidence / "chrome-binary.txt").read_text().strip()
assert Path(binary).resolve(strict=True).is_relative_to(runtime.resolve(strict=True))
profile_root = runtime / "profiles"
profile_root.mkdir(mode=0o700)
temp_root = runtime / "t"
temp_root.mkdir(mode=0o700)
environment = {name: os.environ[name] for name in ("PATH", "LANG", "LC_ALL") if name in os.environ}
environment["TMPDIR"] = str(temp_root)
node = subprocess.check_output(["sh", "-c", "command -v node"], env=environment, text=True).strip()
assert node and Path(node).is_file()
features = subprocess.check_output([node, "-e", 'if(Number(process.versions.node.split(".")[0])<22||typeof fetch!=="function"||typeof WebSocket!=="function"||typeof AbortSignal.timeout!=="function")process.exit(1);console.log(JSON.stringify({node:process.version,fetch:true,WebSocket:true,abort_timeout:true}))'], env=environment)
(evidence / "node-runtime.json").write_bytes(features)
command = [node, str(driver / "owned-fixture-probe.mjs"), "--chrome", binary,
           "--profile-root", str(profile_root), "--output", str(evidence / "dom")]
with (evidence / "probe.stdout").open("xb") as stdout, (evidence / "probe.stderr").open("xb") as stderr:
    process = subprocess.Popen(command, env=environment, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, start_new_session=True)
    try:
        exit_code = process.wait(timeout=100)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=8)
        exit_code = 124
(evidence / "probe-command.json").write_text(json.dumps({"command": command, "exit_code": exit_code,
    "environment_keys": sorted(environment), "temporary_runtime": str(runtime)}, indent=2) + "\n")
PY_PROBE

set +e
python -B "$driver/validate_probe.py" --payload "$driver" --evidence "$evidence" > "$evidence/verification.json" 2> "$evidence/verification.stderr"
validation_status=$?
set -e
python - "$evidence" "$runtime" <<'PY_SEAL'
import hashlib
import json
from pathlib import Path
import shutil
import sys

evidence, runtime = map(Path, sys.argv[1:])
assert runtime.resolve(strict=True).parent == Path("/tmp").resolve() and runtime.name.startswith("ct19.")
profile = runtime / "profiles" / "profile"
profile_remaining = profile.exists()
(evidence / "runtime-cleanup.json").write_text(json.dumps({"temporary_runtime":str(runtime), "profile_remaining":profile_remaining}, indent=2) + "\n")
if not profile_remaining:
    shutil.rmtree(runtime)
assert not any(path.suffix in (".zip", ".exe") for path in evidence.rglob("*"))

PY_SEAL
test "$validation_status" -eq 0
