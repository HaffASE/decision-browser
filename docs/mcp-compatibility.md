# MCP compatibility

The workflow additions, retention changes and the `server_version` and
`published_form_evidence` fields below are in the development build. Published
0.4.0 retains one run and its artifacts until expiry.

Decision Browser implements JSON-RPC stdio MCP in Rust. The server advertises
protocol version `2025-11-25` and seven tools. The six existing tools preserve
their public fields with an optional positive confirmation request on
`start_task`. Discovery derives the added `browser_run` tool from that task
contract. Read [the two workflows](mcp-tool-metadata.md#two-workflows) for the
flat call, 60-second handback and per-task scope confirmation. Older servers
may omit both `browser_run` and `capabilities.workflows`.

`capabilities.server_version` identifies the responding process build and
matches `initialize.serverInfo.version`. It can differ from the newly installed
binary until the client restarts its MCP connection. Older servers may omit it.

`capabilities.published_form_evidence` lists manual form checks for specific
published binaries. Each record identifies the release and executable SHA-256,
platform, architecture, client version, admission and browser modes, observed
`reviewed` values and repository-relative report path. On macOS arm64, Codex
CLI 0.172.0 completed a task after a manual `true` and stopped it with
`admission_declined` after a manual `false` on the published 0.4.0 executable.
[Qualification report](benchmarks/2026-12-01-product-0.4.0/report.md#supplementary-client-checks)

For the current connection, `capabilities` performs prerequisite checks.
Its legacy `native_human: NOT_RUN` marker and `form_candidate_unverified`
flag report the absence of a native-form test by this diagnostic.
Use the identity fields in each published record to determine which setup
it covers. A development executable can share the published version string
while having different bytes.

Arguments use strict JSON types and reject unknown fields. A JSON-encoded object
inside a string fails validation. An omitted or JSON-null `get_task.run_id`
recovers the current run, or the most recent completed run. Earlier completed
runs require their exact IDs. Tool domain errors use `isError: true` and the
fixed `{"error": "code"}` envelope.
Callers should coordinate lost-response recovery. Another caller can start a
newer task before recovery, so the ID-less snapshot alone cannot identify the
original goal.

Development builds accept an optional top-level pair `idempotency_key` and
`server_instance_id` on `start_task`, alongside `request`. Copy the current
instance ID from `capabilities` and choose a key of 1–128 ASCII letters,
digits, underscores or hyphens. The pair is required together. Invalid types,
an incomplete pair or invalid task arguments receive JSON-RPC `-32602` before
any worker starts.

The server hashes the validated task after normalizing JSON member order,
goal whitespace, schema defaults and the numeric time limit. Repeating the
same pair with that canonical task returns its original run snapshot, including
during execution, cleanup and result retention. The lookup precedes `busy` and
capacity checks. A changed task with the same key receives
`idempotency_conflict`. The key is consumed before worker startup after start
preconditions pass. Rejected starts leave the key available.

`capabilities.server_instance_id` identifies the live process instance.
`capabilities.idempotency` reports its 4096-key capacity and consumed count.
The server keeps consumed-key records until the process ends. Once a run's
120-second result retention expires, its key returns `idempotency_expired`.
New keys at capacity return `idempotency_capacity`. Existing-key lookups,
task reads, cancellation and retained artifacts remain available. A restart
changes the instance ID, so an old pair returns `server_instance_mismatch`
before browser work. The caller must reconcile an interrupted task's effects
before choosing a new key. Calls using the original unkeyed argument shape
keep their existing startup behavior.

After browser cleanup, the next task can start while prior results and
artifacts remain readable for 120 seconds after completion. The server admits
one active task and retains at most 32 runs with a 100 MiB artifact reservation
limit. `busy` means a task is active or cleaning up. `retention_limit` means
starting another task would exceed the retained run count or artifact capacity.
Ordinary tasks reserve `max_stored_bytes`; extraction reserves the smaller of
that limit and `extract.max_bytes`.
Preserve needed evidence and wait for completed runs to expire before starting
again. Cancelling a completed run returns its final snapshot without affecting
another run. Restarting the server loses the retained state.

Version 0.4.0 defaults to `task_scope`, which starts ordinary tasks
without an admission form. The development build can pause an eligible
unresolved action in isolated Chrome for one confirmation in the same `run_id`.
`capabilities.action_confirmation` reports single-action support and the
negotiated client form capability. The worker revalidates the original document
and DOM element before input. Each confirmation covers one operation within the
original limits and deadline. Its `effect_guarantee` is `unknown` while the
handler's external effect lacks independent verification.

Structured `result.recovery` uses version 1, the exact `run_id`, a numeric
`action_ordinal`, dispatch and reconciliation states, `continuation_available`
and a fixed `next_action`. These fields contain protocol terms and counts.
Once the worker finalizes, continuation is unavailable and any suggested live
continuation becomes `inspect_result`. Inspect the saved result and reconcile
possible effects before another task. Legacy recovery text and null remain
valid outputs.

Structured recovery can additionally include `proof` version 1. It binds the
action to its source snapshot and hashed target, and retains the hashed proposal
correlation when a form produced one. `proposal_binding` distinguishes that
correlation, an ordinary action without a form correlation, and unavailable
information. Input phase, input acknowledgements and released-control status are
captured before browser cleanup. CDP and origin-guard verification are labelled
with their observation time. A configured origin filter is reported as
`configured`. Successful narrow route reconciliation records
`responsive_at_reconciliation`, `verified_at_reconciliation` and
`exact_native_route`, together with its pending-document or aborted-document
replacement basis. Other missing observations remain `unknown`. Fixed failure
stage and code fields retain the reason for reconciliation. The existing final
worker continuation rules also apply to responses containing proof.

Development results can include output-only `verification` evidence.
`page_checks` is `not_run` before execution, `verified` when functional checks
passed and their result artifact survived publication limits, privacy and
cleanup, or `not_established` for other outcomes. `external_effect` remains
`unknown` in the legacy product result. The qualification harness can independently
prove exact external events through its fixture oracle. Existing result
fields and the raw `{"checks_passed": N}` artifact keep their formats.

## Version 2 business verification

Check `capabilities.verification_v2` before starting a strict task. Its closed
object contains `version: 2` and a boolean `business_observer`. The flag reports
whether the operator configured a trusted observer in this host. Every business
task also needs a matching host-owned plan. A model, page or tool caller cannot
supply a verifier URL, executable or success assertion.

Opt in with `start_task.request.verification_goal` or the flat
`browser_run.verification_goal`. The field accepts `business`, `page` or
`unspecified` and has no default. A business request without a matching trusted
plan receives the domain error `verification_unavailable` before browser input.
The `page` and `unspecified` modes permit observation only. Combining this field
with `extract` is an invalid argument. Removing the field after a
rejection and automatically retrying can repeat an effect and is unsafe.

Version 2 results contain the following closed `verification` object. Lifecycle
snapshots and final responses use the same schema across `browser_run`,
`start_task`, `get_task`, `present_admission` and `cancel_task`.

| Field | Values |
| --- | --- |
| `version` | `2` |
| `goal` | `page`, `business`, `unspecified` |
| `page_checks` | `not_run`, `verified`, `not_established` |
| `data` and `history` | `verified`, `failed`, `unknown`, `not_applicable` |
| `external_effect` | `verified`, `failed`, `unknown` |
| `reasons` | Array of diagnostic strings |

A business task reaches `verified` only after the page checks, direct comparison
of stored data and complete operation history all pass. The result artifact
must survive publication limits and privacy checks. A proven violation yields
`verification_failed`. Missing evidence leaves the result unverified. An
uncertain dispatch retains `outcome_unknown`, and cancellation, admission and
budget failures retain their execution state. A model choosing DONE never
establishes a business effect. `{"checks_passed": N}` continues to describe
page evidence alone.

The observer takes a before snapshot and independently reads final data and
the full operation window after browser cleanup. It detects extra changes,
wrong destinations and duplicate operations, including saves that change
nothing. A correct operation history cannot conceal a change made outside
that history. The initial adapter supports isolated local test boards. Other
applications need an operator-provided adapter with scoped read access.

The host plan binds each permitted input to its logical operation. After the
first possible save dispatch, the runner only observes and reconciles. It
does not propose another save or request another form for that operation,
including after a lost reply or document replacement. Separate planned actions
can each require consent. Application-side idempotency is still needed to
deduplicate effects across tasks, process restarts and network retries.

Omitting `verification_goal` preserves the legacy result object and its page
success meaning. Clients requiring business evidence must fail closed when
version 2 is unavailable. Existing clients should treat legacy `verified` as
page evidence.

### Reproduce the isolated board checks

The normal `serve` command has no business observer. It rejects a business
request before input. The [business_boards host](../examples/business_boards.rs)
uses the same stdio server with an in-process observer. This dedicated host
accepts only its own one-use business requests, so dropping the field cannot
bypass the guard. The host authorizes the next operation in a known sequence.
The model can select it or stop. This measures verification and enforcement
within a plan. It does not measure unrestricted target selection.

Build the host with `cargo build --locked --example business_boards`. Configure
a form-capable MCP client to launch `target/debug/examples/business_boards`
with a fresh private output directory as its sole argument and a configured
provider. Use the client's own human form handling. After initialization,
check provider readiness, the observer and the standard form channel. For
each case send the entire matching value from `ready.json` to `start_task`
once. Continue the same run through `get_task` and `present_admission`.
Compare final evidence with the run-bound `<case>.server.json`. A normal
run requests one save per board, plus the sort on S6. Never resubmit a
write when an answer is lost or the resulting screen disagrees.

The offline regression uses Chrome, a local provider and a synthetic MCP
peer. Run it separately from human trials and the existing product matrix.

```sh
cargo build --locked --example business_boards
cargo test --locked --test business_verification -- --include-ignored --test-threads=1
```

Standard-form admission is optional and uses
`elicitation/create`. The client must support form
elicitation. Each response binds its form ID, pending proposal, digest and
expiry, with strict `reviewed: true` content. Decline, cancel and expiry retain
their terminal reason after worker cleanup. URL-only clients receive an explicit
unsupported-grant result.

## Completion and budget evidence in development builds

For a model-driven task with explicit completion checks, the runner verifies
the checks after each browser step. If the model chooses `DONE` while a check
is still unmet, the runner reads the page and checks it again. With enough
time, calls, steps and bytes remaining, it tells the model that verification
failed and asks it to choose from the current actions. The extra decision
uses the task's original limits. `result.evidence` records
`model:done_reconsidered` when the runner attempts this decision. A subsequent
`DONE` choice tells the model the latest checks failed. The runner observes
the page once more after a final `DONE`, including when the call budget is
exhausted. `DONE` or `UNABLE` can still end in `verification_failed`. Actions continue
through the configured admission mode.

For model-driven tasks that stop with `budget_limit` or `output_limit`,
`result.evidence` includes the first three entries below.

| Prefix | Meaning |
| --- | --- |
| `budget:exhausted=` | The limiting resource: `steps`, `provider_calls`, `steps+provider_calls`, `input_bytes`, `output_bytes`, `provider_timeout`, `deadline`, or `unknown` when the cause is unavailable. |
| `budget:steps` | Counts of wait, scroll, menu pagination (`more_controls`) and other browser input steps. |
| `budget:progress` | Browser steps followed by an unchanged complete observation, repeated identical actions within that state by type, and the longest such streak. |
| `budget:repeated_input` | When browser input repeated, its counts by operation: submit, enter, click, fill and select. |

The comparison uses the document, observed page and controls, and scroll
position. A changed or incomplete observation clears the streak. Repeated
actions can have server-side effects even when both observations match. The
public counters contain only fixed labels and numbers. Provider byte totals
count successfully parsed responses and their requests. A timed-out request
can count as a call with unknown byte usage.

When a visible required text field is empty and the caller supplied its value,
an ordinary native submit button on that form can offer a preparatory choice.
The choice names the button and the field and performs one admitted fill.
The next observation determines whether the form needs another field or is
ready to submit. The actual submission requires its own decision and step.
Direct fills, buttons on other forms and buttons that bypass native validation
remain available. Field values stay out of the preparatory caption.

The model's submit choice can also show the current settings of that form.
When these settings are visible in the caption, the native button's
`Submit` choice explains that it applies the displayed settings. The
keyboard choice describes pressing Enter.
For a visible single-select control it uses the displayed label of the
selected option. Empty placeholders, disabled options and ambiguous matches
are omitted. Checkbox settings appear alongside the selected label. The
caption uses the existing privacy checks and input-byte budget.

If a visible native text field on the form is still empty and the caller
supplied a nonempty value for it, the submit caption names the field and
describes it as empty. The caption omits the supplied value.
The same status can appear on an Enter choice for that form. An optional
field can still be left blank and submitted.

When a native single-select and a checkbox share a form, the optional form
instruction asks the model to compare the available options against the
goal's conditions and ordering before changing or keeping a selection.
If that instruction exceeds the input budget or matches blocked text, the
runner tries the shorter checkbox instruction under the same checks.

After two attempts at the same native submit leave the observation unchanged,
the runner can temporarily omit that submit from the choices. This requires
active native validation and a visible invalid field in the same form with a
concrete fill or select action available. The submit becomes available again
when the observation changes. If this guard fires, `guard:repeated_invalid_submit=N`
counts the submit options omitted across decisions.

After two waits leave the same complete observation unchanged, the wait option
can mention a visible invalid form field when the current menu offers a
concrete action to edit it. The model can still wait. Additional wording
uses the existing input-byte and privacy checks.

## Optional model-free extraction

Page extraction uses the existing `start_task` request and `read_artifact`
response. It adds no MCP tool: it extends the `start_task` input and
`capabilities` output schemas; the other four tool schemas stay unchanged.
`request.extract` is optional; when present, it must be an object containing a
required `mode` (`main`, `text`, `links` or `tables`) and optional integer
`max_bytes`. The object is closed to unknown fields. The default limit is
64,000 bytes; the maximum is 1,000,000 bytes, further bounded by the task's
stored-artifact budget. Mode-specific structural minimums are 146, 150, 152
and 154 bytes, respectively.

Set `values` to `{}` and leave `visual` false (or omit it). Keep the required
`checks`, `limits` and `privacy` fields. The selected admission mode applies.
Under `standard_form`, the extraction proposal lists only `navigate` and `read`.
A rejected or expired
admission does not start page capture. Extraction does not call a configured
provider, and works when no provider is ready. If `extract` is omitted, the
existing model-provider requirement remains.

The initial requested HTTP(S) URL identifies the document to read. A redirect,
history URL change or document replacement invalidates capture, including a
same-origin redirect. Extraction does not follow links or inspect frames or
Shadow DOM. It captures only the page's main-document light DOM and returns a
version 1 `page_extract` JSON artifact through the existing artifact channels.
Use `capabilities` to discover the advertised extraction modes and limits.

Run native stdio and lifecycle tests after changing the protocol.

```sh
cargo test --locked --test product_mcp
cargo test --locked --test protocol
```

The [Codex acceptance example](../examples/codex_acceptance.rs) exercises the
actual client transport and programmatically responds to forms. Native user
interaction requires a separately observed client acceptance test.
[Discovery schemas](../contracts/generated-tools.json)
