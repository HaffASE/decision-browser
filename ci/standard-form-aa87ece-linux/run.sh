#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/standard-form-aa87ece-linux"
input="$RUNNER_TEMP/standard-form-aa87ece-input"
evidence="$RUNNER_TEMP/standard-form-aa87ece-evidence"
python -B "$driver/validate_payload.py"
mkdir "$evidence"
cp -R "$driver/." "$evidence/"
cp "$input/t17-inputs.json" "$evidence/t17-inputs.json"

rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 build --locked --manifest-path "$driver/harness/Cargo.toml" \
    --target-dir "$RUNNER_TEMP/standard-form-aa87ece-target" \
    > "$evidence/harness-build.log" 2>&1
export STANDARD_FORM_CHROME="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
"$STANDARD_FORM_CHROME" --version > "$evidence/chrome-version.txt"

set +e
python -B "$evidence/run_installed.py" > "$evidence/runtime.stdout" 2> "$evidence/runtime.stderr"
runtime_status=$?
python -B "$evidence/validate_receipt.py" > "$evidence/verification.json" 2> "$evidence/verification.stderr"
verification_status=$?
set -e
python - "$evidence" "$runtime_status" "$verification_status" <<'PY'
import hashlib
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
with (root / "command-status.json").open("x") as output:
    json.dump({"runtime": int(sys.argv[2]), "verification": int(sys.argv[3])}, output, indent=2)
    output.write("\n")
files = sorted(path for path in root.rglob("*") if path.is_file())
with (root / "SHA256SUMS").open("x") as output:
    for path in files:
        assert not path.is_symlink()
        output.write(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + str(path.relative_to(root)) + "\n")
PY
test "$runtime_status" -eq 0
test "$verification_status" -eq 0
