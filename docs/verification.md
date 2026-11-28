# Verification

Run verification on the exact tree intended for review or release. Record the
commit, Rust version, operating system, Chrome version and command results.
Cargo.lock pins library resolution. Browser versions and host libraries are
recorded separately.

## Deterministic native checks

Use Rust 1.100.0 or newer, Cargo and an installed compatible Chrome or Chromium.
The browser needs loopback access and a working sandbox. Select a particular
browser executable with `DECISION_BROWSER_CHROME` when comparing measurements.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets -- --include-ignored --test-threads=1
sh scripts/check-python-free.sh
cargo run --locked --bin check-native-release
```

`--include-ignored` runs tests that require Chrome. Their default ignored status
keeps a unit-only run usable on machines without a browser. Capture the full
command output and report the executed count. Deterministic tests use synthetic
credentials or owned loopback fixtures and make no paid model requests.

The Python-free check examines tracked runtime, build and packaging files for
Python sources and active bootstrap commands. A packaged lifecycle check also
starts the native executable with an empty executable search path.

## Page extraction fixtures

Run the contract and artifact-encoding checks without Chrome:

```sh
cargo test --locked --lib tool_contracts::tests::extraction
cargo test --locked --lib page_extraction::tests
```

The stdio integration fixtures exercise all four modes, provider independence,
checks, storage limits, chunk hashes, privacy blocking, redirects, admission
denial and cancellation. They use an installed sandboxed Chrome and loopback
HTTP fixtures; they do not call a model API. Set `DECISION_BROWSER_CHROME` to
the browser executable when it is not found in a standard location, then run:

```sh
DECISION_BROWSER_CHROME=/absolute/path/to/chrome \
  cargo test --locked --test product_mcp extraction_ -- \
  --include-ignored --test-threads=1
```

The `extraction_` filter selects the extraction cases in `tests/product_mcp.rs`.
The tests assert terminal status and artifact IDs; retain the test output with
the tested commit. This command is the local fixture path, not a claim that the
current candidate has passed it.

## UI settlement A/B acceptance

The isolated `ui_settle_ab` example measures the fixed-wait baseline against a
candidate on the same Chrome executable. Use Rust 1.100.0, locked dependencies
and two clean checkouts. The pinned baseline is
`76ae8a4d6da8b65c06a300ff598a91a335efe9a8`. Set `CANDIDATE_REF` to the full
commit SHA under review, and `DECISION_BROWSER_CHROME` to the same absolute
Chrome or Chromium executable for both builds.

These commands build each executable with its source revision embedded, then
run ten alternating pairs per fixture with the default 150 ms fixture delay.
Choose a new absolute path for `output_dir`. Both commit objects must be
available in the local repository.

```bash
set -euo pipefail

repo=$(git rev-parse --show-toplevel)
candidate_ref=${CANDIDATE_REF:?set CANDIDATE_REF to the full candidate commit SHA}
chrome=${DECISION_BROWSER_CHROME:?set DECISION_BROWSER_CHROME to an absolute executable}
baseline_ref=76ae8a4d6da8b65c06a300ff598a91a335efe9a8
work_dir=$(mktemp -d)
output_dir=/absolute/path/new-ui-settle-runs
test ! -e "$output_dir"

git -C "$repo" worktree add --detach "$work_dir/baseline" "$baseline_ref"
git -C "$repo" worktree add --detach "$work_dir/candidate" "$candidate_ref"

for variant in baseline candidate; do
  checkout="$work_dir/$variant"
  revision=$(git -C "$checkout" rev-parse HEAD)
  test -z "$(git -C "$checkout" status --porcelain)"
  (
    cd "$checkout"
    DECISION_BROWSER_SOURCE_REVISION="$revision" \
      DECISION_BROWSER_SOURCE_DIRTY=false \
      CARGO_TARGET_DIR="$work_dir/$variant-target" \
      cargo build --locked --release --example ui_settle_ab
  )
done

DECISION_BROWSER_CHROME="$chrome" \
  "$work_dir/candidate-target/release/examples/ui_settle_ab" compare \
  "$work_dir/baseline-target/release/examples/ui_settle_ab" \
  "$work_dir/candidate-target/release/examples/ui_settle_ab" \
  "$output_dir" 10 150
```

The comparison writes `report.json`, every raw sample and each sample's stderr
log. The report records source revisions, executable SHA-256 values, OS,
architecture, Chrome version, fixture delay and sampling order. Keep failed
samples. The runner does not retry a dispatched mutation. A lost CDP reply
remains an unknown input outcome and fails the sample's exact-oracle check.

The fixtures and exact event sequences are listed in
[browser scenarios](browser-scenarios.md#ui-settlement-ab). Each sample also
checks the final page text independently. A comparison passes only when every
sample verifies, there are at least ten pairs per fixture on each OS, candidate
median end-to-end time is at most 1.05 times the baseline for every fixture,
and candidate browser-only median time is at most 0.90 times the baseline for
both `autocomplete` and `delayed_menu`. P95 values are diagnostic and do not
affect qualification.

The `workflow_dispatch` inputs select the baseline SHA, candidate ref, pair
count and fixture delay. Defaults are the pinned baseline, ten pairs and
150 ms. CI runs the comparison on Ubuntu 22.04 and macOS 15. These thresholds
are acceptance criteria, not a measured speed improvement. A speed claim
requires passing results from both operating systems. This deterministic
loopback run makes zero provider calls and remains separate from the 21-case
live-model matrix.

## Native archive lifecycle

Choose a fresh output directory outside the checkout.

```sh
sh scripts/build-native-release.sh --output /absolute/path/new-candidate
sh scripts/smoke-native-package.sh /absolute/path/new-candidate
```

The smoke verifies outer and inner checksums, installs both client registrations,
checks doctor output, upgrades, previews recovery and uninstalls while preserving
preexisting user settings. It also asks the unpacked executable for all six MCP
tool definitions. The optional npm wrapper has its own launcher tests.

```sh
node --test npm/test/*.test.cjs
```

## Codex App Server acceptance

The Rust example starts an isolated Codex App Server client, presents standard
MCP forms and checks an owned counter independently. It responds to test forms
programmatically. Native user-click acceptance needs its own client run.

```sh
cargo build --locked --bins --examples
./target/debug/examples/codex_acceptance \
  ./target/debug/decision-browser /absolute/path/new-jev-evidence jev --product
```

The routes `luna` and `gemini` select the other recorded live providers. Each
run uses a fresh evidence directory. It records tools, forms, task status,
provider usage and artifact reads. Run paid acceptance only within the approved
provider allowance.

Use `--product-existing` with an explicitly selected disposable Chrome for the
same counter in an existing context. Set `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT`
to that browser's absolute `DevToolsActivePort` file first. Use
`--product-public` for the harness's read-only navigation to Google Products.
The selected live provider may receive observed page text. Keep the observed outcomes and
approval source with the [native host record](../tests/native/README.md).

### Headed Chrome acceptance

Start Chrome with a disposable profile and a local debugging port. Open two
test tabs in one visible window and select the first. Record their IDs, URLs
and visibility states. Observe visibility changes for both tabs throughout the
run. Use the existing tabs as witnesses that either task-page focus path leaves
the selected tab unchanged.

Use a fresh Codex session with the candidate MCP executable running
`serve --admission task_scope`. Set `DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT`
to the disposable profile's absolute `DevToolsActivePort` path. Start one
`existing_chrome` task on the fixture's `/counter/?control=native` URL and
request exactly three Increase clicks with the check `#status` equals
`Count: 3`. Verify three fixture events, zero Decision Browser forms and a
`verified` result. Confirm the task opened and closed a third tab in the
same window, with the first tab still selected and both initial IDs intact.
Record the Chrome version and platform alongside the result.

Linux Verify runs both task-page focus paths under Xvfb, with no model calls.
The fallback test forces the unsupported-focus branch in headed Chrome. Both
runs check tab selection, three fixture events and task-tab cleanup.

```sh
DECISION_BROWSER_TEST_HEADED=1 xvfb-run -a cargo test --locked --lib \
  browser::matrix_browser::tests::headed_background_task_ \
  -- --ignored --test-threads=1
```

## Timed browser matrix

The standalone matrix uses the checked-in 21-case corpus, real CDP inputs,
independent page checks and fixture-side event oracles. It selects all cases
unless case names follow the output path.

```sh
cargo build --locked --release --bin browser_matrix
./target/release/browser_matrix --list
./target/release/browser_matrix jev /absolute/path/new-jev.jsonl
./target/release/browser_matrix luna /absolute/path/new-luna.jsonl
./target/release/browser_matrix gemini /absolute/path/new-gemini.jsonl
```

Every attempted case contributes a result row, including failures. Report
confirmation rate beside elapsed time. Keep targeted reruns as additional
attempts, and preserve original full-run failures. This standalone matrix tests
the matrix runner. Use the Codex product acceptance for MCP confirmation and
artifact lifecycle evidence.

## Hosted checks and releases

CI executes native formatting, Clippy, Rust tests and package lifecycle checks
on Linux x64 and macOS arm64. Read the exact commit's job results before promotion.
A candidate built for one operating system does not establish browser or
installer acceptance on another. Cross-compiled external executables need
native target validation before publication.

A release requires a Python-free source tree, successful full native checks,
live acceptance, exact version metadata and reviewed artifacts. See the
[release checklist](public-release-checklist.md) and [release procedure](releasing.md).

## Historical evidence

Reports under `docs/benchmarks` retain earlier Python and native measurements
with their original dates and environments. The pre-migration verifier and
source tests remain in [the pinned migration base](https://github.com/HaffASE/decision-browser/tree/7babeb4114130e1bf97bd0f23599405b70965372).
