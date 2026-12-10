#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/human-t16-818cff5-linux"
input="$RUNNER_TEMP/human-t16-818cff5-input"
evidence="$RUNNER_TEMP/human-t16-818cff5-evidence"
python -B "$driver/test_payload.py"
python - <<'PY'
import json
import os
from pathlib import Path
import subprocess

event = json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_text())
assert os.environ['GITHUB_REPOSITORY'] == 'HaffASE/decision-browser'
assert os.environ['GITHUB_REF'] == 'refs/heads/codex/human-t16-818cff5-linux-keyless-20261211'
assert os.environ['GITHUB_RUN_ATTEMPT'] == '1' and event['before'] == '0' * 40
assert event['after'] == os.environ['GITHUB_SHA']
assert subprocess.check_output(['git', 'rev-list', '--parents', '-n', '1', 'HEAD'], text=True).split() == [
    os.environ['GITHUB_SHA'], '818cff58f1db11a4ad80440168cd6987c4cea61c']
assert subprocess.check_output(['git', 'rev-parse', 'HEAD^1^{tree}'], text=True).strip() == 'a83a674f10d9f9527a5e733b73ace7a9232b3787'
assert not os.environ.get('GH_TOKEN') and not os.environ.get('GITHUB_TOKEN')
PY
mkdir "$evidence"
cp -R "$driver/." "$evidence/"
cp "$input/t17-inputs.json" "$evidence/t17-inputs.json"
codex_url='https://github.com/openai/codex/releases/download/rust-v0.175.0/codex-x86_64-unknown-linux-musl.tar.gz'
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --retry 2 --max-time 130 --output "$RUNNER_TEMP/human-t16-818cff5-codex.tar.gz" "$codex_url"
python -B "$evidence/extract_codex.py" "$RUNNER_TEMP/human-t16-818cff5-codex.tar.gz" \
    "$RUNNER_TEMP/human-t16-818cff5-codex" "$evidence/codex-input.json"
rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 build --locked --manifest-path "$driver/fixture/Cargo.toml" \
    --target x86_64-unknown-linux-gnu --target-dir "$RUNNER_TEMP/human-t16-818cff5-target" \
    > "$evidence/harness-build.log" 2>&1
python -B "$evidence/prepare_native.py" \
    --archive "$input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz" \
    --codex "$RUNNER_TEMP/human-t16-818cff5-codex" \
    --fixture-helper "$RUNNER_TEMP/human-t16-818cff5-target/x86_64-unknown-linux-gnu/debug/human-t16-818cff5-fixture" \
    > "$evidence/prepare.stdout" 2> "$evidence/prepare.stderr"
python -B "$evidence/harness/launch.py" --self-test --output "$evidence/self-test" \
    > "$evidence/self-test.stdout" 2> "$evidence/self-test.stderr"
python -B "$evidence/validate_native.py" > "$evidence/validation.stdout" 2> "$evidence/validation.stderr"
python - "$evidence" <<'PY'
import hashlib
from pathlib import Path
import sys

root = Path(sys.argv[1])
files = sorted(path for path in root.rglob('*') if path.is_file())
with (root / 'SHA256SUMS').open('x') as output:
    for path in files:
        assert not path.is_symlink()
        output.write(hashlib.sha256(path.read_bytes()).hexdigest() + '  ' + str(path.relative_to(root)) + '\n')
PY
