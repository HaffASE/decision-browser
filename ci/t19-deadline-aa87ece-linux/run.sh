#!/usr/bin/env bash
set -euo pipefail
driver="$GITHUB_WORKSPACE/ci/t19-deadline-aa87ece-linux"
evidence="$GITHUB_WORKSPACE/t19-deadline-linux-evidence"
if [ ! -d "$evidence" ]; then
  python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --initialize
fi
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
python -B "$driver/validate.py" --payload "$driver"
native_status=0
python -B "$driver/run_native.py" --payload "$driver" --evidence "$evidence" \
  >"$evidence/runtime.stdout" 2>"$evidence/runtime.stderr" || native_status=$?
validation_status=0
python -B "$driver/validate.py" --payload "$driver" --evidence "$evidence" \
  >"$evidence/verification.json" 2>"$evidence/verification.stderr" || validation_status=$?
if [ "$native_status" -ne 0 ]; then exit "$native_status"; fi
exit "$validation_status"
