#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/preinput-aa87ece-linux"
input="$RUNNER_TEMP/preinput-aa87ece-input"
evidence="$RUNNER_TEMP/preinput-aa87ece-evidence"
mkdir "$evidence"
test "$(uname -m)" = x86_64

python - <<'PY'
import json
import os
from pathlib import Path
import subprocess

event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
assert os.environ["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/preinput-aa87ece-linux-keyless-20261210"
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
    --retry 2 --max-time 130 --output "$RUNNER_TEMP/preinput-aa87ece-codex.tar.gz" "$codex_url"
python - "$RUNNER_TEMP/preinput-aa87ece-codex.tar.gz" "$RUNNER_TEMP/preinput-aa87ece-codex" "$evidence/codex-input.json" <<'PY'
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

fixture_source="$(mktemp -d "$RUNNER_TEMP/preinput-aa87ece-source.XXXXXX")"
git archive aa87ece2878ded0b08362456d49e79d7a4ffd799 | tar -x -C "$fixture_source"
cp "$driver/fixture_host.rs" "$fixture_source/examples/t16_calendar_fixture.rs"
rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 build --locked --manifest-path "$fixture_source/Cargo.toml" \
    --target-dir "$RUNNER_TEMP/preinput-aa87ece-target" --example t16_calendar_fixture \
    > "$evidence/fixture-build.log" 2>&1

export T16_PRODUCT_ARCHIVE="$input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"
export T16_CODEX="$RUNNER_TEMP/preinput-aa87ece-codex"
export T16_CHROME="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
export T16_FIXTURE_HOST="$RUNNER_TEMP/preinput-aa87ece-target/debug/examples/t16_calendar_fixture"
export T16_HOST_SHA="$(sha256sum "$T16_FIXTURE_HOST" | cut -d ' ' -f 1)"
export T16_PREINPUT_EVIDENCE="$evidence"
"$T16_CHROME" --version > "$evidence/chrome-version.txt"
sha256sum "$driver/fixture_host.rs" > "$evidence/fixture-source.sha256"

set +e
python -B "$driver/calendar-form-probe.py" > "$evidence/cancel.json" 2> "$evidence/cancel.stderr"
cancel_status=$?
mkdir "$evidence/synthetic-decline"
python -B "$driver/decline-probe.py" > "$evidence/decline.json" 2> "$evidence/decline.stderr"
decline_status=$?
set -e
python - "$evidence" "$cancel_status" "$decline_status" <<'PY_STATUS'
import json
from pathlib import Path
import sys

(Path(sys.argv[1]) / "command-status.json").write_text(json.dumps({"cancel_before_input": int(sys.argv[2]), "synthetic_decline_before_input": int(sys.argv[3])}, indent=2) + "\n")
PY_STATUS
validation_status=1
if [ "$cancel_status" -eq 0 ] && [ "$decline_status" -eq 0 ]; then
    set +e
    python -B "$driver/validate_receipt.py" --evidence "$evidence" --source "$GITHUB_WORKSPACE" > "$evidence/verification.json" 2> "$evidence/verification.stderr"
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
test "$cancel_status" -eq 0
test "$decline_status" -eq 0
test "$validation_status" -eq 0
