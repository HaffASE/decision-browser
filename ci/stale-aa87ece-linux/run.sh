#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/stale-aa87ece-linux"
input="$RUNNER_TEMP/stale-aa87ece-input"
evidence="$RUNNER_TEMP/stale-aa87ece-evidence"
mkdir "$evidence"
python -B "$driver/validate_handoff.py" --payload "$driver"
test "$(uname -m)" = x86_64

python - <<'PY'
import json
import os
from pathlib import Path
import subprocess

event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
assert os.environ["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/stale-aa87ece-linux-keyless-20261210"
assert os.environ["GITHUB_RUN_ATTEMPT"] == "1" and event["before"] == "0" * 40
assert event["after"] == os.environ["GITHUB_SHA"]
parents = subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], text=True).split()
assert parents == [os.environ["GITHUB_SHA"], "aa87ece2878ded0b08362456d49e79d7a4ffd799"]
assert subprocess.check_output(["git", "rev-parse", "HEAD^1^{tree}"], text=True).strip() == "7b18e392343d29fada3923189b6623b280e08cb1"
assert not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
PY

cp "$input/t17-inputs.json" "$evidence/t17-inputs.json"
codex_url='https://github.com/openai/codex/releases/download/rust-v0.175.0/codex-x86_64-unknown-linux-musl.tar.gz'
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --retry 2 --max-time 130 --output "$RUNNER_TEMP/stale-aa87ece-codex.tar.gz" "$codex_url"
python - "$RUNNER_TEMP/stale-aa87ece-codex.tar.gz" "$RUNNER_TEMP/stale-aa87ece-codex" "$evidence/codex-input.json" <<'PY'
import hashlib
import json
from pathlib import Path, PurePosixPath
import shutil
import sys
import tarfile

source, executable, evidence = map(Path, sys.argv[1:])
assert source.stat().st_size == 117338284
digest = hashlib.sha256(source.read_bytes()).hexdigest()
assert digest == "9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42"
with tarfile.open(source, "r:gz") as archive:
    entries = archive.getmembers()
    assert 0 < len(entries) <= 8
    for item in entries:
        path = PurePosixPath(item.name)
        assert not path.is_absolute() and ".." not in path.parts and "\\" not in item.name
        assert item.isdir() or item.isfile()
    binary, = [item for item in entries if item.isfile()
               and PurePosixPath(item.name).name in {"codex-x86_64-unknown-linux-musl", "codex"}]
    assert 0 < binary.size <= 512 * 1024 * 1024
    with archive.extractfile(binary) as src, executable.open("xb") as dst:
        shutil.copyfileobj(src, dst)
executable.chmod(0o700)
evidence.write_text(json.dumps({
    "release": "openai/codex@rust-v0.175.0", "archive_bytes": source.stat().st_size,
    "archive_sha256": digest, "binary_sha256": hashlib.sha256(executable.read_bytes()).hexdigest(),
}, indent=2) + "\n")
PY

export T16_PRODUCT_ARCHIVE="$input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"
export T16_CODEX="$RUNNER_TEMP/stale-aa87ece-codex"
export T16_CHROME="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
export T16_PREINPUT_EVIDENCE="$evidence"
export T16_STALE_SCRATCH="$(mktemp -d /tmp/ds.XXXXXX)"
export T16_NODE="$(command -v node)"
"$T16_CHROME" --version > "$evidence/chrome-version.txt"
"$T16_NODE" -e 'if (Number(process.versions.node.split(".")[0]) < 22 || typeof fetch !== "function" || typeof WebSocket !== "function" || typeof AbortSignal.timeout !== "function") process.exit(1); console.log(JSON.stringify({node:process.version,fetch:true,WebSocket:true,abort_timeout:true}));' > "$evidence/node-runtime.json"
python - "$evidence" <<'PY_HOST'
import json
import os
from pathlib import Path
import platform
import sys

scratch = Path(os.environ["T16_STALE_SCRATCH"]).resolve(strict=True)
assert scratch.parent == Path("/tmp").resolve() and scratch.name.startswith("ds.")
# Chromium may append its private singleton socket directory beneath TMPDIR.
maximum_socket = str(scratch / "i-xxxxxxxx" / "t" / ".org.chromium.Chromium.xxxxxx" / "SingletonSocket")
assert len(os.fsencode(maximum_socket)) < 108
(Path(sys.argv[1]) / "native-host.json").write_text(json.dumps({
    "system": platform.system(), "machine": platform.machine(), "kernel": platform.release(),
    "ubuntu": platform.freedesktop_os_release()["VERSION_ID"],
    "github_run_id": int(os.environ["GITHUB_RUN_ID"]), "github_sha": os.environ["GITHUB_SHA"],
    "github_run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
    "temporary_root": str(scratch), "maximum_singleton_socket_bytes": len(os.fsencode(maximum_socket)),
}, indent=2) + "\n")
PY_HOST

set +e
python -B "$driver/stale-target-probe.py" > "$evidence/probe.stdout" 2> "$evidence/stale.stderr"
probe_status=$?
python - "$evidence" <<'PY_CLEANUP'
import json
import os
from pathlib import Path
import sys

scratch = Path(os.environ["T16_STALE_SCRATCH"]).resolve(strict=True)
assert scratch.parent == Path("/tmp").resolve() and scratch.name.startswith("ds.")
remaining = sorted(str(path.relative_to(scratch)) for path in scratch.rglob("*"))
(Path(sys.argv[1]) / "scratch-cleanup.json").write_text(json.dumps({"temporary_root":str(scratch), "remaining":remaining}, indent=2) + "\n")
assert remaining == []
scratch.rmdir()
PY_CLEANUP
cleanup_status=$?
set -e
python - "$evidence" "$probe_status" "$cleanup_status" <<'PY_STATUS'
import json
from pathlib import Path
import sys

(Path(sys.argv[1]) / "command-status.json").write_text(json.dumps({"stale_target": int(sys.argv[2]), "owned_scratch_cleanup": int(sys.argv[3])}, indent=2) + "\n")
PY_STATUS
validation_status=1
if [ "$probe_status" -eq 0 ] && [ "$cleanup_status" -eq 0 ]; then
    set +e
    python -B "$driver/validate_receipt.py" --evidence "$evidence" --payload "$driver" --source "$GITHUB_WORKSPACE" > "$evidence/verification.json" 2> "$evidence/verification.stderr"
    validation_status=$?
    set -e
fi
python - "$evidence" <<'PY_SUMS'
import hashlib
from pathlib import Path
import sys

root = Path(sys.argv[1])
files = sorted(path for path in root.rglob("*") if path.is_file())
with (root / "SHA256SUMS").open("x") as output:
    for path in files:
        assert not path.is_symlink()
        output.write(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + str(path.relative_to(root)) + "\n")
PY_SUMS
test "$probe_status" -eq 0
test "$validation_status" -eq 0
test "$cleanup_status" -eq 0
