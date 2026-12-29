# Guarded action batches

An opt-in MCP server experiment lets a model choose several predictable edits
in one decision. The driver executes one edit at a time. For example, a form
with five eligible fields can take two decisions and six browser steps. The
first decision selects five fills. After checking the filled form, the model
can choose a separate submit.

## Enable or roll back

Set `DECISION_BROWSER_ACTION_BATCHES` on the **server process** before
starting it. The server reads it once. An unknown nonempty value fails at
startup. The request schema, idempotency keys, provider response format and
admission policy stay unchanged.

| Value | Model choices | Submission policy |
|---|---|---|
| Unset, empty or `off` | Ordinary choices and existing local preparation | Existing behavior, including the limited DONE continuation |
| `strict` | Ordinary choices only, used as the A/B control | Fresh model choice |
| `fields` | Also offers groups of supplied fields | Fresh model choice |
| `mixed` | Also offers native filter groups | Fresh model choice |

Tasks with an explicit `find` query keep individual decisions so the model
can inspect fresh matches after each action. Strict submission checks still
apply in `strict`, `fields` and `mixed` modes.

For example, start a new server with `DECISION_BROWSER_ACTION_BATCHES=fields decision-browser serve --admission task_scope`.
The selected non-default mode appears on stderr. A page, task or provider
response cannot change it. To stop offering groups, drain or cancel current
runs, check their outcomes and restart with `strict`. If the submission
guard itself is suspect, stop the experiment and inspect possible effects
before any retry. Switching to `off` also restores the old DONE behavior.

## What the model can choose

A model-backed, isolated task with independent completion checks can get
**one extra option** at the end of its usual menu. For example,

```text
Batch 2 without submitting: Fill "First name"; Fill "Last name"
```

The model can choose this index or any usual option, including an individual
fill or Prepare. Supplied field values stay out of the new caption. When a
complete caption cannot fit the provider's choice or byte limit, or would
conflict with privacy rules, the ordinary menu stays intact.

* Fields must be visible, empty, required native text inputs or textareas
  with unique labels and unambiguous caller-supplied values. Supported input
  types are text, email, tel, search and url. No generated or replacement text.
* Filter groups require a whole, explicit goal such as
  `Set filters: In stock=on, Delivery=Express`. Match visible names and option
  labels exactly. Use `on` or `off` for checkboxes. A single-select must
  have one available nonempty alternative. Controls already in the requested
  state are left alone.
* Each group uses one form with a unique ordinary validating submit button.
  It covers the first two to five eligible edits in observation order.
  More edits require a fresh decision. Existing preparation sequences,
  ambiguous or incomplete observations, paginated menus and insufficient
  budgets keep their single-step paths.
* No groups for attached Chrome tabs, extraction, visual tasks, tasks
  without checks, or DONE and UNABLE recovery. Navigation, repeated
  button clicks, arbitrary scripts, keyboard shortcuts and submission
  cannot be batched. Three counter increments that submit forms require
  three separate decisions.

## Safety and partial results

The selected group grants no admission. Every edit gets a fresh proposal,
scope and permission check, deadline check, live target validation, browser
step and observation. The task must still have budget to continue. It stops
early if checks pass and the expected state matches. The driver rechecks
the bound form, including hidden controls and other fields, after focus or
hover and checks the result even after the final edit. A separate CDP
observer detects intervening requests and document changes.

In all three strict modes a model-backed task requires an explicit current
choice to activate a native submit button or use Enter. Enter is offered
only with an unambiguous default submitter. A local preparation rule,
an empty queue, DONE, UNABLE and a human admission cannot supply that choice.
A trusted native submission event must still match the bound form and
submitter during the permitted operation. The usual admission policy also
applies to opaque actions such as a script-backed search button.

The edits are **not atomic**. They have no automatic rollback. A site can
write on focus, input or change, or submit by script without a native submit
event. An observed unexpected request or an uncertain dispatch stops the
group. Inspect the actual page and application state before retrying. A
stale target detected before any dispatch can use the existing one-shot
reobservation. A confirmed prefix is never replayed automatically.

If a group was offered, result evidence can include aggregate counts for
`offered`, `selected`, `planned`, `confirmed` and `stopped`. Use the terminal
reason and recovery proof to investigate a stop. No form contents or DOM
identifiers are added to these counters. The public effect guarantee stays
unchanged. See [MCP compatibility](mcp-compatibility.md) for recovery and
budget semantics.

## Reproduce the paired benchmark

Use Node.js 24, the pinned Rust toolchain and a sandboxed Chrome. Set
`DECISION_BROWSER_CHROME` to its executable. Choose a new output directory
for every run. The harness uses synthetic data, local HTTP fixtures and a
deterministic loopback provider. No API key is needed.

```sh
cargo build --locked --release --bin decision-browser
node --test scripts/*action-batches*.test.mjs
node scripts/action-batches-ab.mjs --binary target/release/decision-browser \
  --phase smoke --seed 27122026 --out .omx/batch-smoke
node scripts/verify-action-batches-ab.mjs --dir .omx/batch-smoke
```

For a separate qualification run with the same Node.js and Chrome setup, use
`cargo test --locked --lib action_batches_qualify_admissions_and_dom -- --ignored --test-threads=1`.
It runs F2/F3/F5/F6 and G2/G3/G4 in each of `strict`, `fields` and `mixed`.
A test-only journal correlates each admission ordinal, permit check, input
dispatch and snapshot with ordered events from the same trusted fixture.
The fixture server checks for exactly one valid form POST or no filter POST.
These automatic admissions do not establish native client approval. Release
runs lack the per-action journal and full DOM history. Compare their shared
outcomes separately and use only release runs for benchmark measurements.

Smoke exercises 32 ordinary pairs and 11 fault pairs. Repeat with
`--phase full` and a new directory for timed qualification on each OS.
Full runs use 1,280 measured pairs, 128 warmup pairs and 55 fault pairs.
Every arm starts a new MCP process, an isolated browser and a reset fixture.
The adapter chooses the exact group whenever available and otherwise
selects the same individual edits. It can only select an offered index.
The verifier rebuilds pairings, compares usage with requests, checks
effect order and detects incomplete or altered reports.

| Set | Coverage |
|---|---|
| F | Forms with two, three, five and six required fields |
| G | Two to four checkbox and select edits, including a matching control |
| C | Single edit, competing forms, rail, hotel, profile after DONE, counter and pagination |
| D | Replaced sibling, hidden mutation, cancellation, lost HTTP response, autosave and changed options |

Compare `strict` with `fields` and `mixed`. The extra `fields` to `mixed`
comparison isolates filters. The separate `off` to `strict` comparison
measures the cost of explicit choices. Runs record a manifest, starts,
attempts, event codes, paired CSV, JSON summary, Markdown report and checksums.
A fault or interrupted run must remain visible. Do not replace failed arms.

The full timing gate uses balanced AB/BA order at 0 and 300 ms of provider
delay. It requires correct outcomes, at least 40% fewer calls on each
eligible set and a negative upper bound on the paired 95% latency interval
for delayed fields and filters. The tolerance for other comparable p95
times is the larger of 100 ms or 10% of the control p95. Smoke alone cannot
establish a speedup. Neither run estimates real model adoption or cost.
Keep the feature opt-in pending separate qualification and rollout review.
