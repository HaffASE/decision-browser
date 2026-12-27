# Repeated page context experiment

**STOP — keep A.** The offline experiment missed both thresholds for a
paid pilot. Every product build uses the standard decision context (A).
B1 and shadow comparisons exist only in tests. The `page-context-lab`
Cargo feature enables the ignored 50-task test. It adds no runtime
switch, provider telemetry or MCP option.

## Offline result

On macOS at `20cee862`, the [Chrome screen](../src/task_runner/page_context_chrome.rs)
ran 50 synthetic tasks with 110 scripted decisions. It compared full
serialized Luna request bodies before HTTP on the same fixed paths,
including the first decision and all fallbacks.

| Measure | Observed | Required to continue |
| --- | --- | --- |
| Tasks with a qualifying replacement | 6 of 50 | At least 10 of 50 |
| Reduction in total request bytes | 0.80% | At least 5% |

Six requests qualified. The candidate total was 186,405 bytes versus
187,914 for A, a difference of 1,509 bytes. Twelve other requests lacked
a matching prior block. Their potential 3,018 bytes are excluded.
The complete run had zero Chrome setup retries. Earlier interrupted
attempts are separate and contribute no measurements to these totals.

The scripted paths cannot show whether a model would make more calls,
choose the right action or finish the task. Token usage, cost per success
and decision quality remain unmeasured. The [paired evaluator](page-context-evaluation.md)
describes the evidence a future experiment would need.

## Check it offline

Use the [native verification environment](verification.md#deterministic-native-checks)
with a sandboxed Chrome and loopback access. These checks need no provider
credentials and make no paid calls.

```sh
cargo clippy --locked --all-targets --features page-context-lab -- -D warnings
cargo test --locked --lib --features page-context-lab page_context -- --test-threads=1
cargo test --locked --lib page_context_chrome::ordinary_navigation -- --ignored --nocapture --test-threads=1
node --test scripts/page-context-ab.test.mjs
```

The Chrome regression validates and normalizes `browser_run` arguments and
calls the task runner directly with scripted decisions. It bypasses stdio.
It checks that the second request can be shortened after an ordinary link
transition, reconstructs the original text from that request and checks
that built-in completion checks keep the full text.

Linux CI runs the 50-task screen only for pull requests from this
repository's `codex/page-context-ab` branch. The native verification
artifact includes `native-evidence/page-context.log`. CI requires a
complete 50-task summary even when savings fall below the thresholds.
To reproduce the screen locally, run the following command.

```sh
cargo test --locked --lib --features page-context-lab page_context_chrome::shadow_screen -- --ignored --nocapture --test-threads=1
```

The screen runs ten synthetic cases each for documentation, catalogs,
articles, scrolling and route changes. It follows a fixed path in each
case and checks the actual visits against a loopback server log. These
related fixtures cannot establish a real-world success rate.

The screen reports setup retries as `chrome_restarts`. Each case permits
up to two fresh Chrome launches after a `cdp_ready` connection failure
or endpoint timeout, only before the first fixture request or provider
call. Once a task has started, the screen never retries it.

Read `meets_screen_thresholds` in the `all` row. A successful test exit
means the fixtures and assertions ran. A false flag stops the experiment.

## How B1 works

The first decision gets the full visible text. On adjacent complete
observations, B1 looks for a repeated prefix of 5–32 unique link labels
totalling 250–4,096 UTF-8 bytes before separators. The labels must match
the first offered actions in order and retain their destinations. A marker
points to those labels in the current request. The rest of the text stays
intact, so even a model with no prior conversation can read it.

The candidate must save at least 128 bytes and 3% of the full request.
The original request must fit the budget. Only ordinary same-origin links
and scrolling qualify alongside the usual wait and stop choices. Duplicate
labels, marker collisions, incomplete observations, form controls and
missing transition evidence keep A. Only an in-memory fingerprint of the
block is needed to compare it with the next observation.
The browser still uses its original snapshot for checks, history and
action dispatch. The experiment never requests another decision to
recover the omitted lines.
