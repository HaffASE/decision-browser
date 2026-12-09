#!/usr/bin/env bash
set -euo pipefail
: "${NATIVE_EVIDENCE:?}"
: "${NATIVE_SOURCE:?}"
: "${NATIVE_TRANSPORT_ROOT:?}"
: "${NATIVE_SMOKE_PACKAGE:?}"
: "${DECISION_BROWSER_CHROME:?}"
export RUSTUP_TOOLCHAIN=1.100.0
unset TYPESAFE_API_KEY OPENAI_API_KEY OPENCODE_API_KEY
cd "$NATIVE_SOURCE"
failed=0
run_check() {
  local name=$1
  shift
  set +e
  "$@" 2>&1 | tee "$NATIVE_EVIDENCE/$name.log"
  local statuses=("${PIPESTATUS[@]}")
  set -e
  local result=${statuses[0]}
  if [[ ${statuses[1]} -ne 0 ]]; then result=${statuses[1]}; fi
  printf '%s\t%s\n' "$name" "$result" >> "$NATIVE_EVIDENCE/gate-results.tsv"
  if [[ $result -ne 0 ]]; then failed=1; fi
}
run_check python-free sh scripts/check-python-free.sh
run_check rustfmt cargo fmt --check
run_check clippy cargo clippy --locked --all-targets -- -D warnings
run_check rust-tests cargo test --locked --all-targets --no-fail-fast -- --include-ignored --test-threads=1
run_check headed-background env DECISION_BROWSER_TEST_HEADED=1 xvfb-run -a cargo test --locked --lib browser::matrix_browser::tests::headed_background_task_ -- --ignored --test-threads=1
run_check node-tests node --test scripts/t15-qualification.test.mjs npm/test/*.test.cjs deploy/glama/smoke.test.cjs
run_check native-release cargo run --locked --bin check-native-release
run_check archive-smoke sh scripts/smoke-native-package.sh "$NATIVE_SMOKE_PACKAGE"
run_check t17-lifecycle bash "$NATIVE_TRANSPORT_ROOT/ci/qualification-fe39a3c/native/t17-lifecycle.sh"
exit "$failed"
