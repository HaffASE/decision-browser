#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/t16b-f936ae0-linux"
input="$RUNNER_TEMP/t16b-f936ae0-input"
evidence="$RUNNER_TEMP/t16b-f936ae0-evidence"
mkdir "$evidence"
test "$(uname -m)" = x86_64

python - <<'PY'
import json
import os
from pathlib import Path
import subprocess

event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
assert os.environ["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/t16b-f936ae0-ubuntu-20261212"
assert os.environ["GITHUB_RUN_ATTEMPT"] == "1" and event["before"] == "0" * 40
assert event["after"] == os.environ["GITHUB_SHA"]
parents = subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], text=True).split()
assert parents == [os.environ["GITHUB_SHA"], "f936ae02488c2540cd3931f57ba6a176701bfa30"]
assert subprocess.check_output(["git", "rev-parse", "HEAD^1^{tree}"], text=True).strip() == "c5dbaafb63655e339c0dab0fecfec4a82d377547"
assert not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
PY

cp "$input/t17-inputs.json" "$evidence/t17-inputs.json"
codex_url='https://github.com/openai/codex/releases/download/rust-v0.175.0/codex-x86_64-unknown-linux-musl.tar.gz'
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --retry 2 --max-time 130 --output "$RUNNER_TEMP/t16b-f936ae0-codex.tar.gz" "$codex_url"
python - "$RUNNER_TEMP/t16b-f936ae0-codex.tar.gz" "$RUNNER_TEMP/t16b-f936ae0-codex" "$evidence/codex-input.json" <<'PY'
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

fixture_source="$(mktemp -d "$RUNNER_TEMP/t16b-f936ae0-source.XXXXXX")"
git archive f936ae02488c2540cd3931f57ba6a176701bfa30 | tar -x -C "$fixture_source"
cp "$driver/fixture_host.rs" "$fixture_source/examples/t16_calendar_fixture.rs"
rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 build --locked --manifest-path "$fixture_source/Cargo.toml" \
    --target-dir "$RUNNER_TEMP/t16b-f936ae0-target" --example t16_calendar_fixture \
    > "$evidence/fixture-build.log" 2>&1

export T16_PRODUCT_ARCHIVE="$input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"
export T16_CODEX="$RUNNER_TEMP/t16b-f936ae0-codex"
export T16_CHROME="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
export T16_FIXTURE_HOST="$RUNNER_TEMP/t16b-f936ae0-target/debug/examples/t16_calendar_fixture"
export T16_HOST_SHA="$(sha256sum "$T16_FIXTURE_HOST" | cut -d ' ' -f 1)"
export T16_CLIENT_EVIDENCE="$evidence"
"$T16_CHROME" --version > "$evidence/chrome-version.txt"
sha256sum "$driver/fixture_host.rs" > "$evidence/fixture-source.sha256"

set +e
python -B "$driver/after-dispatch-probe.py" > "$evidence/after-dispatch.json" 2> "$evidence/after-dispatch.stderr"
after_status=$?
python -B "$driver/calendar-expiry-probe.py" > "$evidence/expiry.json" 2> "$evidence/expiry.stderr"
expiry_status=$?
python -B "$driver/calendar-cancel-probe.py" > "$evidence/before-cancel.json" 2> "$evidence/before-cancel.stderr"
cancel_status=$?
set -e
python - "$evidence" "$after_status" "$expiry_status" "$cancel_status" <<'PYI'
import json
from pathlib import Path
import sys
output=Path(sys.argv[1])
status=dict(zip(("after_dispatch","calendar_expiry","calendar_cancel"),map(int,sys.argv[2:])))
(output/"command-status.json").write_text(json.dumps(status,indent=2)+"\n")
PYI
validation_status=1
if [ "$after_status" -eq 0 ] && [ "$expiry_status" -eq 0 ] && [ "$cancel_status" -eq 0 ]; then
 set +e
 python -B "$driver/validate_receipts.py" --evidence "$evidence" --source "$GITHUB_WORKSPACE" > "$evidence/verification.json" 2> "$evidence/verification.stderr"
 validation_status=$?
 set -e
fi
python - "$evidence" <<'PY'
import hashlib
from pathlib import Path
import sys

root = Path(sys.argv[1])
files = sorted(path for path in root.rglob("*") if path.is_file())
with (root / "SHA256SUMS").open("x") as output:
    for path in files:
        assert not path.is_symlink()
        output.write(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + str(path.relative_to(root)) + "\n")
PY
test "$after_status" -eq 0
test "$expiry_status" -eq 0
test "$cancel_status" -eq 0
test "$validation_status" -eq 0
