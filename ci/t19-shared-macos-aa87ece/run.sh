#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/t19-shared-macos-aa87ece"
evidence="$GITHUB_WORKSPACE/t19-shared-macos-evidence"
python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --initialize
finish() {
    original_status=$?
    trap - EXIT
    set +e
    python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --payload "$driver" --exit-code "$original_status"
    seal_status=$?
    if [ "$original_status" -ne 0 ]; then exit "$original_status"; fi
    exit "$seal_status"
}
trap finish EXIT

python -B "$driver/validate_shared.py" --payload "$driver"
set +e
python -B "$driver/shared_runner.py" --payload "$driver" --evidence "$evidence" \
    > "$evidence/runner.stdout" 2> "$evidence/runner.stderr"
runtime_status=$?
python -B "$driver/validate_shared.py" --payload "$driver" --evidence "$evidence" \
    > "$evidence/verification.json" 2> "$evidence/verification.stderr"
verification_status=$?
if [ "$runtime_status" -ne 0 ]; then exit "$runtime_status"; fi
exit "$verification_status"
