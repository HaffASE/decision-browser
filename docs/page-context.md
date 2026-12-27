# Repeated page context experiment

The standard build always sends the usual decision context (A). The
`page-context-lab` Cargo feature lets maintainers test whether removing
duplicate link labels reduces the cost of multi-step Luna navigation.
No MCP argument or browser action enables the experiment.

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

The screen compares complete serialized Luna requests before HTTP, including
the escaped input, instructions, history and choices. A local provider has a
different wire format and choice limit. Its request sizes cannot stand in for
Luna's. Count all decisions, including the first one and every fallback.
Stop before a paid pilot if fewer than 10 of 50 tasks have a qualifying
replacement or if total request bytes fall by less than 5%. Passing this
screen establishes neither token savings nor decision quality. Read the
`all` row's `meets_screen_thresholds` flag. A successful test exit only
means that the fixtures and assertions ran. The `no_match_extra_bytes`
estimate describes candidates without matching history and contributes
nothing to the B1 savings.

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

## Lab configuration

Build with `cargo build --locked --features page-context-lab --bin decision-browser`.
For an approved study, set `DECISION_BROWSER_PAGE_CONTEXT` before starting
the experimental binary with Luna. **All three modes can incur provider
charges**, including shadow. The offline commands above use a test-only
transport instead.

| Value | Request |
| --- | --- |
| `a` | Send the baseline with measurement enabled. |
| `shadow` | Compare both bodies locally and send only A. |
| `b1` | Send the eligible shortened body or fall back to A. |

For rollback, unset the variable and start a fresh process, or use the
standard release binary. Keep each study run on one configuration.

Capture the lab's `page_context` JSON events from stderr separately for
each process. Match `attempt` to `received` or `unknown` by session and
ordinal. A candidate size alone does not prove a replacement reached the
provider. Check `transformed` on the received request and reconcile each
attempt with the provider's usage records. Missing events or unresolved
charges prevent a savings claim. These events alone do not supply paired
outcome evidence.

Use isolated navigation with empty `checks` and `values`, no extraction,
visual request or blocked literals. Leave all privacy and admission
policies in place. For a `running` response, follow the same `run_id`
with `get_task`. Confirm the outcome with an independent observer.
The check-free status `completed_unverified` alone cannot establish success.

Use the [paired evaluator](page-context-evaluation.md) to assess the next
decision on identical inputs and the final outcome on independent runs.
Charge every attempt, including failures, to the cost per confirmed success.
Keep A if coverage, usage reconciliation or quality evidence is insufficient.
