# MCP compatibility

This guide covers the 1.0.x series. Decision Browser uses
JSON-RPC over stdio and continues to advertise MCP protocol version
`2025-11-25`.

## Upgrading from 0.4.0

- The six existing tool names and their unkeyed request shapes still work.
  Version 1.0.0 adds `browser_run`, optional scope confirmation on
  `start_task` and retry-safe startup using a key pair. Detect support from
  live discovery before sending new arguments to an older server.
- Update strict result decoders to accept an object in `result.recovery`
  alongside the legacy string and null. Allow `unknown` in
  `result.effect_guarantee` and accept the optional `result.verification`
  object.
- Version 0.4.0 holds one run and its artifacts until expiry. Version 1.0.0
  can serve completed results while a newer run is active.
  Persist the returned `run_id` for polling, cancellation and artifact reads.

[Discovery schemas](../contracts/generated-tools.json) · [Workflow details](mcp-tool-metadata.md#two-workflows)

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
Match the identity fields in each published record to the setup it covers.
Verify the executable's SHA-256 when comparing builds with the same version.

Arguments use strict JSON types and reject unknown fields. A JSON-encoded object
inside a string fails validation. An omitted or JSON-null `get_task.run_id`
recovers the current run, or the most recent completed run. Earlier completed
runs require their exact IDs. Tool domain errors use `isError: true` and the
fixed `{"error": "code"}` envelope.
Callers should coordinate lost-response recovery. Another caller can start a
newer task before recovery, so the ID-less snapshot alone cannot identify the
original goal.

`start_task` accepts an optional top-level pair `idempotency_key` and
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

The default `task_scope` policy starts ordinary tasks without an admission
form. Version 1.0.0 can pause an eligible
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

Task results can include output-only `verification` evidence.
`page_checks` is `not_run` before execution, `verified` when functional checks
passed and their result artifact survived publication limits, privacy and
cleanup, or `not_established` for other outcomes. `external_effect` remains
`unknown` in the product result. The qualification harness can independently
prove exact external events through its fixture oracle. Existing result
fields and the raw `{"checks_passed": N}` artifact keep their formats.

Standard-form admission is optional and uses
`elicitation/create`. The client must support form
elicitation. Each response binds its form ID, pending proposal, digest and
expiry, with strict `reviewed: true` content. Decline, cancel and expiry retain
their terminal reason after worker cleanup. URL-only clients receive an explicit
unsupported-grant result.

## Completion and budget evidence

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

The optional [guarded action batches](action-batches.md) experiment preserves
that single-field choice. A server started with
`DECISION_BROWSER_ACTION_BATCHES=fields` or `mixed` can also offer one
explicit list of two to five edits. Each edit still needs its own admission,
browser step and fresh observation. A native submit or Enter always needs a
separate current model choice in these modes and in the `strict` control.
The default `off` keeps the existing completion rules, including the
documented continuation after DONE.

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
concrete action to edit it. Otherwise, two consecutive waits with unchanged
observations can prompt the model to use relevant search matches or scroll
for missing information. The runner only mentions matches included in the
current request and only suggests scrolling when offered. A change in the
displayed search results resets this streak. The model can still wait for
pending changes. Additional wording uses the existing input-byte and privacy
checks.

After a directional scroll, the runner compares the vertical offset on
complete observations of the same document and URL. Only the matching
scroll option can suggest continuing if information is missing. The offset
must advance in that direction and the option must still be offered.
The first advancing scroll after at least two unchanged waits can prompt
the model to continue now if the current evidence is insufficient. The
hint gives the smaller of remaining step and provider call counts, including
the current decision. Other limits can end the task sooner. It suggests
keeping a decision for the answer. With only one decision left, the runner
does not encourage another scroll. It never reserves or dispatches an action
on the model's behalf. Further movement in the same direction refreshes
the hint with the remaining budget. A new pair of unchanged waits followed
by another advancing scroll adds a cycle reminder. Reversing direction,
updated search results, a change while waiting, a stalled scroll or another kind
of action breaks the cycle. A virtualized table may replace rows without
moving the scroll position. The two-wait reminder takes priority if the
request budget cannot accommodate both hints.

After two advancing scrolls in a recovery sequence, the first unchanged
wait can cause Wait to be omitted from the next model decision. This only
applies to a complete, unpaginated menu with a further scroll in the same
direction and more than one remaining decision. The runner removes the
label and its action together after projecting search evidence and checking
the new request against privacy rules. It keeps the other actions in order.
The next scroll makes the first wait available again. No extra browser
input or provider request is issued by the restriction itself.

A pending document, unsettled network activity, a tracked Fetch or XHR in
the current loader, `aria-busy="true"` or an indeterminate progress indicator
can suppress this guidance. The existing bounded page scan collects the DOM
signals. The runner tracks up to 256 concurrent data requests for this hint
without extending network settlement. A wait spanning the end of loading
does not count toward the next two unchanged waits, even if the viewport
looks the same. These signals are approximate. A timer
may have no indicator, and a background request may keep the ordinary wait
label in place. The model always retains the wait choice.

## Optional model-free extraction

Page extraction uses the optional `extract` request field in `start_task`
or `browser_run`. Read the captured artifact with `read_artifact` and discover
supported extraction modes and limits with `capabilities`.
`request.extract` is optional; when present, it must be an object containing a
required `mode` (`main`, `text`, `links` or `tables`) and optional integer
`max_bytes`. The object is closed to unknown fields. The default limit is
64,000 bytes; the maximum is 1,000,000 bytes, further bounded by the task's
stored-artifact budget. Mode-specific structural minimums are 146, 150, 152
and 154 bytes, respectively.

Set `values` to `{}` and leave `visual` false (or omit it). Keep the required
`checks`, `limits` and `privacy` fields. The selected admission mode applies.
Under `standard_form`, the extraction proposal lists `navigate` and `read`.
A matching [network rule](mcp-tool-metadata.md#extraction-network-rules)
adds either the `websocket` operation and endpoint or the `redirect` operation
with the destination in `redirect` or the parameter name in `append_query`.
A rejected or expired admission does not start page capture. Extraction
does not call a configured provider and works when no provider is ready.
Model-driven tasks still require a ready provider. In isolated mode their
initial proposal can also include an exact `redirect` destination.

Existing Chrome extraction rejects redirects. In isolated mode the
initial HTTP(S) GET may follow one 301 or 308 that only
removes a single trailing slash from a non-root path without a query or
fragment. Route checks and the artifact use the resulting URL. Redirects
outside the permitted scope, history URL changes and document replacements
invalidate capture. Extraction does not follow links or inspect frames or
Shadow DOM. It captures only the main document's light DOM and returns a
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
