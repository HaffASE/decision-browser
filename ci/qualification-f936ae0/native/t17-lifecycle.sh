#!/usr/bin/env bash
set -euo pipefail
: "${NATIVE_EVIDENCE:?}"
: "${NATIVE_TRANSPORT_ROOT:?}"
: "${NATIVE_T17_PYTHON:?}"
: "${NATIVE_T17_WORK:?}"
: "${NATIVE_INPUTS:?}"
: "${NATIVE_BUILD_PINS:?}"
: "${DECISION_BROWSER_CHROME:?}"
set +e
"$NATIVE_T17_PYTHON" "$NATIVE_TRANSPORT_ROOT/ci/qualification-f936ae0/native/qualify.py" \
  --inputs "$NATIVE_INPUTS" \
  --candidate-pins "$NATIVE_BUILD_PINS" \
  --output "$NATIVE_T17_WORK/e" \
  --chrome "$DECISION_BROWSER_CHROME" \
  --host-attestation 'GitHub-hosted Ubuntu22.04 Linux x86_64 VM on GitHub amd64 infrastructure'
result=$?
set -e
if [[ -d "$NATIVE_T17_WORK/e" ]]; then
  cp -a -- "$NATIVE_T17_WORK/e" "$NATIVE_EVIDENCE/t17"
fi
exit "$result"
