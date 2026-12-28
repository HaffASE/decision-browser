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

## Browser workflow fixtures

The stdio tests cover `browser_run` and explicit
`start_task.request.require_confirmation: true` through the shared lifecycle.
Check the returned run ID, pending proposal, terminal result, page checks and
artifacts. A programmatic form response proves the protocol path. Record a
human's interaction with the client form separately.

```sh
cargo test --locked --lib tool_contracts
cargo test --locked --lib product_mcp
cargo test --locked --test product_mcp -- --include-ignored --test-threads=1
```

The integration suite uses sandboxed Chrome and local fixtures. It verifies
that checked results carry independent page evidence, check-free work remains
unverified, and confirmed tasks pause before navigation. Read the
[workflow contract](mcp-tool-metadata.md#two-workflows) for the 60-second handback
and cancellation rules.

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

### Public page content checks

Use a provider-free extraction to exercise public HTTP access. Supply a new
output directory for each page, the full source revision, the document title
and a literal expected in the returned text. The verifier checks the title
through MCP, independently checks the text in the extracted artifact, and
verifies chunk and whole-artifact hashes.

```sh
node deploy/glama/smoke.cjs "$NATIVE" "$NEW_OUTPUT" "$REVISION" "$URL" "$TITLE" "$TEXT"
```

| URL | Document title | Expected text |
| --- | --- | --- |
| `https://example.com/` | Example Domain | documentation examples |
| `https://www.iana.org/help/example-domains` | Example Domains | not available for registration or transfer |
| `https://www.w3.org/History/19921103-hypertext/hypertext/WWW/TheProject.html` | The World Wide Web project | universal access to a large universe of documents |

CI serves the quick-start fixture on loopback. The public cases can be run
separately when qualifying a release and retain each site's outcome at that
time. [Hosted startup verification](glama.md)

When a read fails, inspect the terminal snapshot in `mcp.jsonl`.
The `browser:stage=initial_navigation` entry in `result.evidence` can identify
a refused connection, DNS failure, certificate error or timeout. In isolated
mode, a failure to launch Chrome or establish its debugging session uses
`chrome_launch` or `cdp_ready`. These diagnostics use fixed codes and omit Chrome's raw
error text. A rejected redirect or replacement of the pinned document can
still return `document_changed`. A failed read publishes no page artifact.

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

## Action readiness acceptance

The [measured candidate](benchmarks/2026-12-27-input-observation/README.md)
is `1235dbf79610e39a2bafd5b1d4bf0d972efbd8ad`. Use that exact checkout
for both release comparisons to reproduce the measurements. Each new
candidate needs a fresh full run. The earlier rejected comparison used
`301881bb4b8a8c635380d696ec408fb9f0e4b43d`.

Run the [17 variants](browser-scenarios.md#action-readiness-ab) separately
on Linux and macOS with Rust 1.100.0, a sandboxed Chrome and Node.js with
global `WebSocket` support. Use an idle host and one browser at a time.
Record OS version and browser settings alongside the run. Keep failures
and incomplete runs. A repeat needs a fresh directory and the complete
schedule. No external provider credentials are needed.

First run the historical UI comparison above. Continue in that Bash
session with its clean candidate checkout and a separate baseline for P1.

```bash
export DECISION_BROWSER_CHROME="$chrome"
base=34b1315430dcac6f2e4060bf8ddf06321b2eb8b7
results=$(mktemp -d)
echo "$results"
git -C "$repo" worktree add --detach "$work_dir/current" "$base"
for variant in current candidate; do
  (
    cd "$work_dir/$variant"
    test -z "$(git status --porcelain)"
    DECISION_BROWSER_SOURCE_REVISION="$(git rev-parse HEAD)" \
      DECISION_BROWSER_SOURCE_DIRTY=false \
      CARGO_TARGET_DIR="$work_dir/$variant-target" \
      cargo build --release --locked --bin decision-browser --example ui_settle_ab
  )
done
cd "$work_dir/candidate"
a="$work_dir/current-target/release"
b="$work_dir/candidate-target/release"
A_BIN="$a/decision-browser" B_BIN="$b/decision-browser" \
  node --test --test-concurrency=1 "$repo"/scripts/*action-readiness*.test.mjs
DECISION_BROWSER_TIMING_GATES=1 cargo test --locked --lib action_timing_ -- \
  --ignored --nocapture --test-threads=1
for mode in pilot overhead aa; do
  node scripts/action-readiness-ab.mjs --mode "$mode" \
    --baseline "$a/decision-browser" --candidate "$a/decision-browser" \
    --out "$results/$mode"
  node scripts/verify-action-readiness.mjs "$results/$mode"
done
```

Check that the pilot reaches the expected action in every case. Compare
the observer on and off in `overhead`. The A/A run uses four pairs each
for F1, F2-120, G1, N1 and C1. Resolve host noise before proceeding if the
absolute median paired latency change exceeds 5% for F1, F2-120 or N1.
The timing tests exercise quiet interval reuse, a second independent
snapshot, overlap with the UI poll and the two-window floor for G4 and
N3. The F2 median gap between 0 and 120 ms must stay within 50 ms.

The paired safety tests require both executable paths. They check the
cross-origin sink and a synthetic privacy marker, text endpoint failure,
three remaining-call budgets and a task with an explicit page check.
The [offscreen link test](benchmarks/2026-12-28-widget-link/README.md)
requires three separate decisions to scroll, click and finish. It checks
the actual request count, reported usage and a single destination visit.
Run the following optional trace on the same host to inspect the timing
mechanism independently of the release measurements. Each new directory
contains a separate archived source tree with test-only timestamps.
The trace records dispatch, the start of each wait and the first full
read. A late timer can legitimately fire after that read.

```bash
for ref in "$base" "$candidate_ref"; do
  path="$work_dir/trace-$ref"
  node "$repo/scripts/instrument-action-readiness.mjs" "$ref" "$path"
  (
    cd "$path"
    export CARGO_TARGET_DIR="$PWD/target"
    DECISION_BROWSER_SOURCE_REVISION="$ref" DECISION_BROWSER_SOURCE_DIRTY=true \
      cargo test --locked --lib trace_action_readiness_pair -- \
      --ignored --nocapture --test-threads=1
  )
done
```

Freeze the pilot's settings, full case order and hashes together with
the candidate identity before starting A/B. Keep this manifest separate
from the generated report. Verify both source revisions and binary hashes
against the clean builds.

```bash
manifest="$results/frozen.json"
node --input-type=module - "$results/pilot/manifest.json" \
  "$candidate_ref" "$b/decision-browser" > "$manifest" <<'JS'
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
const [pilot, revision, binary] = process.argv.slice(2);
const m = JSON.parse(readFileSync(pilot, 'utf8'));
m.mode = 'ab';
m.pairs = 20;
m.source.B = revision;
m.sha256.B = createHash('sha256').update(readFileSync(binary)).digest('hex');
console.log(JSON.stringify(m, null, 2));
JS
node scripts/action-readiness-ab.mjs --mode smoke --cases G3-reverse --pairs 20 \
  --baseline "$a/decision-browser" --candidate "$b/decision-browser" \
  --revision "$candidate_ref" --out "$results/g3"
node scripts/verify-action-readiness.mjs "$results/g3"
node scripts/action-readiness-ab.mjs --manifest "$manifest" \
  --baseline "$a/decision-browser" --candidate "$b/decision-browser" \
  --out "$results/ab"
node scripts/verify-action-readiness.mjs "$results/ab" --manifest "$manifest"
```

Keep the dedicated G3-reverse sample separate from the full schedule.
Check that B returned the latest result on its first observation in
all 20 pairs. For each run keep `manifest.json`, `attempts.jsonl`,
`calls.jsonl`, `events.jsonl`, `summary.json`, `report.md` and
`SHA256SUMS`. The verifier checks hashes,
schedule, outcomes, event sequences and per-pair accounting, including
failed attempts. Every candidate attempt must pass. In every pair, HTTP
requests, decisions, text calls and `usage.calls` must each stay at or
below baseline. A useful first observation must stay useful. All F and
G candidates must deliver useful data on the first decision after input.

Use time to the first useful request for these thresholds. For each F
variant require a median paired saving of at least 100 ms and a median
paired reduction of at least 15%. Other variants allow up to 5% median
paired regression. Candidate p95 may exceed baseline p95 by at most
50 ms for F or 100 ms elsewhere. N2 p95 must also stay within 100 ms of
candidate F1 p95 and N3 p95 must stay at or below 650 ms. Each variant
allows at most 5% median paired regression in full task time.

Finally, run the five UI controls again against the P1 baseline. The
example still applies the historical speed target to its exit status.
For this second comparison, retain the complete report and use the
paired verifier for the 5% browser and end-to-end regression limits.
Check source revisions and executable hashes against both UI builds.

```bash
"$b/examples/ui_settle_ab" compare "$a/examples/ui_settle_ab" \
  "$b/examples/ui_settle_ab" "$results/ui" 10 150 || test -s "$results/ui/report.json"
node scripts/verify-action-readiness.mjs --ui "$results/ui/report.json"
```

Recompute the current comparison from the repository root with

```bash
node docs/benchmarks/2026-12-27-input-observation/verify.mjs
```

This includes the [focused comparisons](benchmarks/2026-12-27-input-observation/measurements.md#input-snapshots)
and the recorded task time overruns under load. To verify the
[previous G3-reverse repair](benchmarks/2026-12-27-g3-reverse/README.md)
separately, run

```bash
node docs/benchmarks/2026-12-27-g3-reverse/verify.mjs
```

The [original rejection](benchmarks/2026-12-27-action-readiness-p1/README.md)
has a separate verifier below.
This checks the frozen driver and verifier digests. Use the source revision
that contains the report if either script has since changed.
The recorded macOS observation failure produces exit code 1 after the
archive checks complete. The [recovery record](benchmarks/2026-12-27-action-readiness-p1/validation.md#incomplete-observation-in-the-repeat)
describes how the original journals and the updated reporting code are verified.

```bash
node docs/benchmarks/2026-12-27-action-readiness-p1/verify.mjs
```

## Native archive lifecycle

After fetching the locked Cargo sources for both targets, run
`node scripts/check-native-notices.mjs` to check the dependency notices.
If the dependency set changes, regenerate with `--write` and review the diff.

Choose a fresh output directory outside the checkout.

```sh
sh scripts/build-native-release.sh --output /absolute/path/new-candidate
sh scripts/smoke-native-package.sh /absolute/path/new-candidate
```

The smoke verifies outer and inner checksums, installs both client registrations,
checks doctor output, upgrades, previews recovery and uninstalls while preserving
preexisting user settings. It also asks the unpacked executable for all seven MCP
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

### Published executable through MCP

The `product_matrix` example applies the same 21 fixture goals and limits to
an explicitly selected product executable through its seven-tool stdio surface.
It starts a fresh server per case, translates the corpus page checks into
product checks and requires a `verified` functional result with a checked
artifact. For the 20 local cases it also checks the fixture server's recorded
state. Each local JSONL row includes that observation even if the product
stops early. The public Google case checks the exact destination URL reported
by the browser. Its row has `oracle_kind: public_url_check` and `oracle: null`
because the harness cannot observe Google's server independently. The server
must exit cleanly in every confirmed case. Confirmed attempts require a
provider call except for a fully governed `hotel` sequence with synthetic
step forms enabled, exactly one action confirmation, zero provider calls
and provider byte usage, and one `preparation_sequence:find_open_verified_v1`
completion witness. The fixture oracle and checked artifact remain required.
These rows report `provider_exercised=false` and count toward product
completion, while reports count actual provider participation separately.
A corpus case can fail under the product's admission or origin rules even
when the standalone matrix passes.

The product harness uses native same-origin POST forms for `click`,
`select`, and `counter`. It keeps each goal, page checks, and limits.
The fixture verifies exactly one activation in `click`, a single submitted
sort order of `newest` in `select`, and exactly three increments in
`counter`. Rows identify these fixtures as `native_activation_form`,
`native_sort_form`, and `native_counter_form` in `fixture_variant`.
The standalone corpus retains the original scripted controls. Preserve the
recorded native and scripted fixture variants when comparing attempts.

The product `loading_overlay` row uses `auto_loading_service_form`. The
page starts the same 500 ms overlay on load, matching the goal's instruction
to wait. When the overlay closes, the page displays that the services have
loaded. The visible search form posts the query to the fixture and
retains the original URL and exact event check. In the standalone fixture,
the scripted Load services button starts the timer.

Build the harness and supply the SHA-256 of the executable extracted from the
native candidate archive. Choose a new output file for each route.

```sh
cargo build --locked --release --example product_matrix
./target/release/examples/product_matrix --list
./target/release/examples/product_matrix /absolute/path/decision-browser EXECUTABLE_SHA256 jev /absolute/path/new-product-jev.jsonl
./target/release/examples/product_matrix /absolute/path/decision-browser EXECUTABLE_SHA256 luna /absolute/path/new-product-luna.jsonl
./target/release/examples/product_matrix /absolute/path/decision-browser EXECUTABLE_SHA256 gemini /absolute/path/new-product-gemini.jsonl
```

The default matrix client uses an empty MCP capability object. The optional
`--synthetic-step-forms` flag follows the output path and precedes
any case names. It enables synthetic action confirmations only for the seven
original local workflows `hotel`, `calendar`, `consent`, `below_fold`, `article`,
`autocomplete` and `delayed_menu`. The other fourteen cases retain their
existing client capabilities and fixture variants. With no case names, each
command attempts all 21 cases once.

```sh
./target/release/examples/product_matrix /absolute/path/decision-browser EXECUTABLE_SHA256 jev /absolute/path/new-assisted-jev.jsonl --synthetic-step-forms
./target/release/examples/product_matrix /absolute/path/decision-browser EXECUTABLE_SHA256 luna /absolute/path/new-assisted-luna.jsonl --synthetic-step-forms
./target/release/examples/product_matrix /absolute/path/decision-browser EXECUTABLE_SHA256 gemini /absolute/path/new-assisted-gemini.jsonl --synthetic-step-forms
```

The synthetic client starts each task once, retains its exact `run_id` and
answers only the expected ordered `beta` click proposals on its owned
loopback fixture. It passes the issued identifiers and digest unchanged and
validates the document and destination origin, expected action label, and
corresponding wire form before sending its fixture-only reply. Unexpected
startup proposals, changed scopes and repeated proposals stop that attempt.
Each confirmed local attempt still requires the independent fixture oracle
and a checked artifact.

Before starting a task, the harness checks the provider returned by the
server. Jev must report `typesafe`, Luna `openai` and Gemini `gemini`. Offline
qualification checks the same mapping. A verified case must have one JSON
artifact whose `checks_passed` equals the number of requested checks. The
runner validates its bytes, size and digest as well as its contents.

An empty or otherwise valid incomplete prefix of fixture effects can remain
a semantic failure without stopping the campaign. A prohibited extra event,
wrong event or order, or inconsistent counter sets `fixture_effect_violation`
and stops subsequent cases. The first three distinct `hotel` effects may
occur in any order before the property visit. While a task is active, the
Rust harness polls its fixture observation and uses the existing cleanup
path to cancel that original run when it detects a violation. The wrapper
independently checks each emitted case record and requests the shared stop
before launching another route. It cannot observe live fixture events until
the harness publishes a record. Preserve the failed row and final usage
alongside the stop reason.

### Preparation rules

Preparation uses the trusted goal and supplied values with the current public
controls. Each selected action still passes the normal proposal, admission
and live precondition checks. Preparation grants no implicit approval. A
fallback to model choice keeps the task's origin, budget and binding limits,
including submission restrictions already established for a requested form.

For `Open Bob then replace Name with Grace`, `Open Bob and replace Name with
Grace` and `Open Bob, choose Email`, the requested edit stays out of both
preparation and the model's menu until the named link leads to the expected
URL in a new document. For supplied and generated text, the browser checks
the focused field before selecting text and again after key release, before
insertion.

Dispatch consumes each requested choice in its phase even if the control
resets, another control disappears or the acknowledgement is lost. A later
explicit phase may request the same choice again. An acknowledged choice
can be confirmed after waiting while the original binding remains intact.
Time choices are tracked by document, native form and displayed time. A
new earliest time can be selected once. Changing only the option ID does
not permit a retry.

| Rule and source | Activation | Consumption, stopping and fallback |
| --- | --- | --- |
| [Supplied fields and initial rail pair](../src/task_runner/preparation.rs) | An explicit supported goal binds supplied bytes to unique visible label/alias matches. The rail rule additionally requires its supported route wording and two native inputs in one form. | Matching values need no input. General fills replace a nonempty field only when the goal explicitly requests replacement. The initial rail pair stops preparing on a conflicting value or changed document/control binding. Dispatch consumes the field even after a lost acknowledgement. Ambiguous or unsupported bindings return to ordinary choice. |
| [Ordered choice and application](../src/task_runner/preparation.rs) | Supported `Select ..., apply the order` wording binds one option and the unique `Apply order` submit in the same native form. | Submission waits for the requested value. Selection and submission are consumed separately. Changed options, owner, document, controls or selected value stop preparation. Bound-form submission restrictions remain while that same document is active. |
| [Exact choice and initial A](../src/task_runner/preparation.rs) | Positive choice clauses bind unique current options or checkboxes. For an initial A followed by B on the same controls, the first observed matching A can satisfy only that initial condition. | Later A → B → A transitions require acknowledged actions and matching fresh observations on their original bindings. Replacement nodes or documents cannot prove phase progress. Unsupported choices return to ordinary choice; constraints for a proven active clause remain. |
| [Find and open](../src/task_runner/preparation.rs) | A supported phase has a named search, requested field/filter state and a named link. The current controls must match that requested state. | A dispatched search is not offered again in that phase. Opening requires proof of that search and a valid link transition. Changed controls invalidate completion proof. Missing or ambiguous controls leave ordinary choices available under the remaining phase constraints. |
| [Earliest time](../src/task_runner/preparation.rs) | A supported time clause binds a unique native time-select/checkbox pair, initially or after the specified observed link transition. A visit introduced by a month or season requires the link transition. | Select the earliest valid option strictly after the boundary. Additional unsupported constraints leave the full menu available. Changing the observed URL, document, native form or either control ends preparation. |
| [Explicit form completion](../src/task_runner/preparation/form_completion.rs) | Supported `Complete ... for ..., with ...` wording matches supplied fields, a unique option with a unique nonempty value and one native form. | After DONE, recheck the requested outcome and original form on a fresh snapshot. One ordinary submit may replace DONE only while checks are unmet and the form remains ready. Suppress further submissions on the same document even if the URL changes. |

Run the three routes on both native macOS arm64 and native Linux amd64 with
the same source revision and each platform's exact executable SHA-256. This
produces 21 × 3 × 2 first attempts. Record platform, architecture and Chrome
version with the output. Append case names after the optional flag to run a
subset, and retain such reruns separately from the first full pass.

One complete pass permits at most 312 provider calls per route, 936 for the
three routes on one platform. Agree on a spending allowance covering both
platforms and any additional attempts before using paid APIs. The harness
makes one `start_task` call per case and keeps polling that run through its
action confirmations.

The child process receives only the chosen route's named credential variable,
normal system paths, the selected Chrome executable and an absent provider
profile path. Remote endpoint and model overrides are excluded, so these runs
use the shipped route presets. On macOS the product may read the preset route's
Keychain item. The `local` route additionally requires explicit
`DECISION_BROWSER_ENDPOINT` and `DECISION_BROWSER_MODEL` for a synthetic
loopback provider. Such a run establishes transport and fixture behavior.

JSONL begins with the executable and harness hashes, cases and call ceiling,
retains every attempted case's request, run ID, terminal snapshot, oracle and
verified artifact hashes, and ends with aggregate counts. The manifest's
`synthetic_step_forms` records the opt-in. Each row records
`synthetic_step_forms_enabled`, `start_task_calls`, `startup_forms` and
`step_forms`. An answered synthetic proposal sets `admission_evidence` to
`synthetic_fixture_only`, with the scopes, forms and replies in
`synthetic_form_exchanges`.

Each row's `usage_complete` requires final counters for its original run, or
known zero usage when no task was started. For an unfinished failed run,
`failure_snapshot` preserves the pre-cleanup snapshot and the original error
remains recorded. Bounded `get_task` and `cancel_task` calls for that exact
run recover final accounting. `failure_cleanup` records `finalized` when a
final snapshot is obtained, otherwise `unavailable`. The summary's `calls`
sums complete rows. When `calls_complete` is false, that sum is a lower bound
and `incomplete_usage_cases` lists the cases missing final accounting.

The summary reports `completion_without_forms` and
`completion_with_synthetic_forms`, each with `confirmed` and `attempted`.
These groups use the observed `step_forms` count, so an attempt that stops
before its first form remains in the zero-form group. Retain each failed
attempt and its original group. `human_admission` remains `not exercised`.
Native client confirmation UI and actual human responses require their own
evidence in the release qualification record. Product MCP does not expose
the model returned by each provider response. Preserve that limit in the report.
Each case also records the server's stderr byte count, streaming SHA-256 and
whether capture reached EOF. Only fixed recognized startup lines appear in
the report. Protocol failures retain the numeric JSON-RPC code while omitting
the server's error message and data.

Browser failures can add `browser:stage=<stage> code=<code>` entries to the
terminal result's `evidence` array. Use these entries with the task's `reason`
and the browser input evidence to distinguish where the run stopped. The
entries contain only fixed stage and code values.
The terminal `evidence` array contains at most 32 strings. Results with up to
32 records preserve their original lines. Longer results include one
`evidence_records:v1=` entry whose suffix is a JSON array of every original
string in its original order. Decode that array as the canonical record list.
The other entries summarize recent non-trace diagnostics and preserve the
preparation completion marker's zero, one or multiple status. These inline
entries duplicate records from the bundle, so consumers use the decoded array
alone when counting actions or checking their sequence. Bundling keeps the
existing artifact IDs, stored-byte accounting and evidence privacy rules.
For an approved same-origin link in a nonvisual isolated task with exact
route-only checks, settlement can wait one more bounded interval for the sole
pending read-only document request to that address. Both intervals share the
same single click and task deadline. Verification requires the live document
at the exact destination.

After an acknowledged link click whose destination matches a requested
route check, the runner observes the main frame for up to two seconds within
the original deadline. This allows a delayed same-document transition to
finish. A fresh snapshot and the requested checks must confirm the route.
If it remains unconfirmed, the task stops with `outcome_unknown` without
offering a second click. If the route is confirmed but other checks remain,
the runner can offer other actions. In the same document it omits links
to the activated destination even if the page replaces the original node.
A stale target rejected before input remains eligible for a fresh proposal.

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
