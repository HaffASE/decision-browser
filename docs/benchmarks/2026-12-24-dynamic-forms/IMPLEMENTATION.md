# Porting and stabilizing the dynamic form policy

**Proposed scope.** Start with an opt-in experiment in isolated tasks.
Keep the default action path unchanged. The [benchmark](README.md) supports
another evaluation. It does not establish readiness for automatic rollout.

## Ownership and boundaries

The code references below use the PR base `264ddf2`. The additional module
names refer to the restored [research snapshot](reference/experiment.patch).

| Responsibility | Existing integration point | Proposed change |
|---|---|---|
| Enumerate and describe actions | [task runner](../../../src/task_runner.rs) · `actions`, `batch`, `proposal` | Derive a view of the current menu before batching. Reuse the original action objects. Reject incomplete menus for B8. |
| Recognize constrained intent | Research `grammar.rs`, `adaptive.rs`, `dependent.rs`, `adaptive/sequence.rs` | Store labels, constraints and a confirmed prefix. Bind only the next action to a fresh observation. |
| Focus the menu | Research `adaptive/focus.rs`, `next_choice.rs`, `stall.rs` | Keep B5 filtering, B6 ordering and B7 suppression separately testable. Limit a passive repeat only after an unchanged observation with a unique next choice. |
| Preview or restore | Research `adaptive/context.rs` · `preview`, `bind`, `Retry` | Make the two B8 features independently selectable in tests. Limit state to one active task and document. |
| Admit and perform | [task-scoped admission](../../task-scoped-admission.md), [matrix browser](../../../src/matrix_browser.rs) · `act_guarded_with_precondition` | Rebuild the proposal, classify effects, check authorization and expiry, then check the live target for each edit. A model decision cannot grant permission. |
| Stop or recover | Task runner · `Budget`, `BudgetProgress`, `recoverable_undispatched_target`, `ActionRecovery` | Use the existing bounded re-observation path. Preserve cancellation, evidence of possible input, lifecycle, verification and handback. |

**Do not ship the harness.** Exclude `DB_FORM_ARM`, `DB_FORM_AUDIT`,
`DYNAMIC_ORACLE`, `__dbPermit`, the private audit script, network test
lock, site labels, expected outcomes and field indices from production policy.
Remove any dependence on test-only signals. The historical controls shared
that extra guard. A correct port must be safe when the scorer can only
observe outcomes. Rebase against the real observation and navigation
lifecycle. In particular, the baseline delta includes startup and navigation
changes absent from the PR base.

## Decision contract

1. **Eligibility.** In the measured path the task was isolated, used a
   model and nonempty checks, and had an empty values map. The focus layer
   recognized two exact English endings, `Use only the dropdowns. Stop before submitting.`
   and `Use only the dropdowns. Stop before submitting, without pressing any buttons.`
   Keep the first port at least as narrow. Define a typed internal
   dropdown-only intent and an explicit opt-in. Unsupported wording, ambiguous
   ownership, duplicate mappings or a missing constraint leave the normal
   selection path intact. Preserve all user prohibitions through fallback.
2. **Selection.** A group is a proposal to resolve a sequence. Each member
   consumes an action step, must still be uniquely available and authorized,
   and must have a confirmed outcome before continuing. Never cache node
   handles across observations. After an edit, recheck the document, owner,
   protected peers and previous choices. Discard the queue on uncertainty.
   A changed dependent list is expected only where the plan allows it.
3. **First decision preview.** Outside preparation, group execution,
   recovery and pagination, require zero calls and steps, a complete bounded
   menu, 4–8 distinct nonempty quoted captions and a strict nonempty subset
   of them visible as enabled options. Promote the existing downward scroll
   with an explanation. Preserve other actions and stops. Count `preview`
   when offered and `preview_used` only after successful scrolling.
   Missing options may be created by another edit. Never infer that a
   specific field is below the viewport.
4. **Recovery from model refusal.** Only a model's explicit UNABLE after
   confirmed progress, an actual B6 follow-up and a reduced list of choices
   can request expansion. Reject ordered retries, pending recovery, oversized
   or paginated menus, and exhausted time, calls, steps or bytes. Consume
   the single opportunity before observing again. Recompute document and
   loader identity, URL, ordered field identities and effect metadata,
   current values, options, raw select menu and first suggested target/value.
   On mismatch or missing evidence, cancel and stop without input.
5. **Fresh expanded view.** On equality, offer the freshly resolved ordinary
   select actions, surviving stops and passive actions allowed by the policy.
   Preserve B7 restrictions. No submit, click, typing, Enter or preparation
   action may enter through expansion. The next choice follows the normal
   admission path and consumes the same budget. A second UNABLE ends the
   attempt. A transport error, denial or uncertain dispatch cannot enter
   this branch.
6. **Verification.** Navigation or visible body checks alone cannot establish
   form completion. Require task-specific outcome evidence independent of the
   proposal, a fresh final observation and protected-value checks. If the
   product cannot express a task's success condition, preserve an unverified
   outcome. Log bounded reason codes and counts only, following the
   [privacy guidance](../../context-evidence-privacy.md).

## Work sequence and exit criteria

### 1. Lock compatibility and remove dependence on the oracle

Capture deterministic control menus, effects and terminal states before
porting changes. Build a local fixture with an independent observer and an
input counter. Run each case below with the flag off and on. With the flag
off require equal proposals, step and call counts, approvals, dispatches
and outcomes. With it on require zero unauthorized or duplicate edits,
zero hidden submissions and zero false confirmations. Stop the rollout on
any violation, disable the opt-in and discard pending state on task end.

### 2. Diagnose unavailable and changing targets separately

CalcBE's `target_unavailable` groups stale, covered and offscreen targets.
Docelora's `target_semantics_changed` indicates that the dispatch check
rejected a changed observation. Neither code proves a root cause. Split
these cases on owned pages, including a sticky overlay and a same-label
replacement. Correlate observations with dispatch phase, without recording
page text. Consider re-observation only when there is evidence that no
input started and the existing recovery allowance remains. A new menu
requires a new decision. Preserve an unknown outcome after possible input.

### 3. Bound the cost of long menus

Use the two dates in `age7` as a fixture for identical day and year labels.
Measure input tokens and exact field selection before changing ranking.
Try compact descriptions behind an independent switch. Preserve identity,
selected state, disabled state and a route to other options. Verify target
availability at the provider's actual choice and byte limits. An incomplete
menu must never qualify as a full menu for expansion.

### 4. Run independent qualification before default enablement

* Run [native verification](../../verification.md) on the exact port revision,
  including ignored Chrome tests, then an owned fixture suite with passive
  scoring. Test server-loaded dependent options separately under approved
  network policy. The offline page lock in B8 excluded that behavior.
* Freeze tasks, cost limits, provider versions, environment, concurrency and
  failure rules before live runs. Include an untouched control from that
  revision and compare B7, preview alone, expansion alone and both together.
  Keep a protected cohort and hold out unseen domains with opportunities
  for both mechanisms. Do not tune against the holdout. Record actual
  activations by site and model and preserve all failures.
* Acquire the worst-case concurrent reservation before starting a batch.
  Choose a sustainable fixed concurrency up front. Keep a durable start
  marker and a receipt per dispatched call. Never replay a started row.
  Report local refusals, incomplete receipts and any change of protocol.
* Repeat the [four measures and continuation checks](README.md) within
  each cohort. Require live exposure to both features on **new** domains,
  gains beyond the original two sites and no safety regressions. Separate
  success-conditioned time from all-attempt time. A missing activation is
  inconclusive. Decide promotion in a later review with the new evidence.

## Minimum regression matrix

| Fixture or trigger | Required observation |
|---|---|
| Category replaces two dependent option sets | Rebind only expected changes. Continue once after a confirmed prefix. Verify both results and unchanged checkbox. |
| Country → region → city, UNABLE after country | One request and one expansion, never choose country twice. A repeated refusal ends the attempt. |
| New document with same URL, new loader, replaced node, owner, label, effect, current value or option change during refusal | One cancellation, zero expansion dispatches. No stale permission reuse. |
| Four requested choices partly visible, fully visible, none visible, duplicates, three or nine captions | Only the eligible partial case promotes a scroll. Choosing another option remains possible. |
| Wait or scroll followed by unchanged lists | Suppress a repeated passive choice for one decision only. A real state change clears the restriction. |
| Hidden, disabled, duplicate or aliased options, unrelated siblings, negative or conditional wording | Never guess an ambiguous mapping. Keep valid unrelated groups available as in the B4 regression control. |
| Scroll with reflow, overlay, detached node and same-label replacement | Distinguish movement from changed semantics. Require fresh binding, valid permission and no double input. |
| Model timeout, DONE recovery, oversized snapshot, pagination, expiry, cancellation or byte/step/call exhaustion | No additional B8 call or edit after a terminal condition. Preserve the existing recovery budget. |
| Possible dispatch followed by missing acknowledgment | Inspect outcome or return unknown. No replay, including through a group or a new menu. |
| Submit button, Enter, sensitive form, newly introduced action, changed destination | Preserve native classification and approval rules. Expanded menu contains no new operation class. |
| Wrong generated CSS, unchanged output or protected field changed | Failure even when all requested labels match. Keep the scorer outside the decision path. |
| Two concurrent tasks and a fresh task after cancellation | No shared prefix, menu fingerprint, stall or retry token. |
