#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/t16-6d42054-linux"
input="$RUNNER_TEMP/t16-linux-input"
evidence="$RUNNER_TEMP/t16-linux-evidence"
mkdir -p "$evidence"
test "$(uname -m)" = x86_64
test "$(git rev-parse HEAD^)" = 6d42054adeec251d04a9828b1cc3003f1c12926d

python - <<'PY'
import json
import os
from pathlib import Path
import subprocess

root = Path.cwd()
event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
assert os.environ["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/t16-6d42054-linux-keyless-20261210"
assert os.environ["GITHUB_RUN_ATTEMPT"] == "1" and event["before"] == "0" * 40
assert event["after"] == os.environ["GITHUB_SHA"]
assert subprocess.check_output(["git","rev-parse","HEAD^1"], text=True).strip() == "6d42054adeec251d04a9828b1cc3003f1c12926d"
parents = subprocess.check_output(["git", "rev-list", "--parents", "-n", "1", "HEAD"], text=True).split()
assert len(parents) == 2
assert subprocess.check_output(["git","rev-parse","HEAD^1^{tree}"], text=True).strip() == "1298ab54495397bc5cd1f811dcdfa50e8ecb6bf7"
expected = {".github/workflows/t16-6d42054-linux-keyless.yml"} | {
    "ci/t16-6d42054-linux/" + name for name in
    ("app-server-installed-probe.py", "calendar-form-probe.py", "calendar-expiry-probe.py",
     "fetch_t17.py", "fixture_host.rs", "run.sh")
}
changed = set(subprocess.check_output(["git", "diff", "--name-only", "HEAD^", "HEAD"], text=True).splitlines())
assert changed == expected
PY

cp "$input/t17-inputs.json" "$evidence/t17-inputs.json"
codex_url='https://github.com/openai/codex/releases/download/rust-v0.175.0/codex-x86_64-unknown-linux-musl.tar.gz'
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --retry 2 --max-time 130 --output "$RUNNER_TEMP/t16-codex.tar.gz" "$codex_url"
python - "$RUNNER_TEMP/t16-codex.tar.gz" "$RUNNER_TEMP/t16-codex" "$evidence/codex-input.json" <<'PY'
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
    binary, = [item for item in archive.getmembers() if item.isfile()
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

source="$(mktemp -d "$RUNNER_TEMP/t16-source.XXXXXX")"
git archive HEAD^ | tar -x -C "$source"
cp "$driver/fixture_host.rs" "$source/examples/t16_calendar_fixture.rs"
rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 build --locked --manifest-path "$source/Cargo.toml" \
    --target-dir "$RUNNER_TEMP/t16-target" --example t16_calendar_fixture

export T16_PRODUCT_ARCHIVE="$input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"
export T16_CODEX="$RUNNER_TEMP/t16-codex"
export T16_CHROME="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
export T16_FIXTURE_HOST="$RUNNER_TEMP/t16-target/debug/examples/t16_calendar_fixture"
export T16_HOST_SHA="$(sha256sum "$T16_FIXTURE_HOST" | cut -d ' ' -f 1)"
"$T16_CHROME" --version > "$evidence/chrome-version.txt"
python -B "$driver/calendar-expiry-probe.py" > "$evidence/expiry.json"
(
    cd "$evidence"
    sha256sum chrome-version.txt codex-input.json expiry.json t17-inputs.json > SHA256SUMS
)
python - "$evidence/expiry.json" <<'PY'
import json
import sys
with open(sys.argv[1]) as file:
    receipt = json.load(file)
print(json.dumps({key: receipt[key] for key in ("status", "run_id", "source_commit", "host", "codex_version")}))
PY
