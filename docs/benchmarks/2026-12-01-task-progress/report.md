# Task progress and budget follow-up

The final agreed pass confirmed 17/24 workflows, compared with 15/24 at baseline. It confirmed 7/12 on macOS and 10/12 on Linux amd64 under Rosetta. All three stages are retained below. These are unreleased development artifacts.

| Platform | Stage | Confirmed | Provider calls | Browser steps |
| --- | --- | ---: | ---: | ---: |
| macos | 11d3f04 baseline | 7/12 | 199 | 196 |
| macos | 5f7700b intermediate | 4/12 | 173 | 164 |
| macos | 5a2d1c6 final | 7/12 | 162 | 154 |
| linux | 11d3f04 baseline | 8/12 | 211 | 210 |
| linux | 5f7700b intermediate | 7/12 | 187 | 181 |
| linux | 5a2d1c6 final | 10/12 | 187 | 185 |

Live attempts use MCP `task_scope` with isolated browsers. The returned model identity is not exposed by the product. Source commits are `11d3f040745460714de518a81ea17a59764e8597`, `5f7700b95f341c4dbcb5882842fad2dba87215ff` and `5a2d1c677ecaeeb277fa1d7ebbff47b771a8b51a`. Each stage uses one agreed comparative attempt for each of four workflows and three providers per OS. The separately recorded two-pair pilot informed final source selection. These development observations retain that selection history. Separate model decisions and environments limit attribution of individual outcomes to code. No latency ranking is made.

The changes add bounded reconsideration after premature completion, fixed budget diagnostics and a guard for repeated invalid native submissions. The final stage adds short unmet-check and repeated-wait hints within the existing byte and privacy checks. These behaviors are described in [MCP compatibility](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds).

| Stage | Platform | Unconfirmed outcomes |
| --- | --- | --- |
| 11d3f04 baseline | macos | `budget_limit` 2, `verification_failed` 3 |
| 11d3f04 baseline | linux | `budget_limit` 3, `verification_failed` 1 |
| 5f7700b intermediate | macos | `action_outcome_unknown` 1, `budget_limit` 2, `verification_failed` 5 |
| 5f7700b intermediate | linux | `budget_limit` 1, `verification_failed` 4 |
| 5a2d1c6 final | macos | `action_outcome_unknown` 1, `budget_limit` 1, `verification_failed` 3 |
| 5a2d1c6 final | linux | `verification_failed` 2 |

| Platform | Workflow | Baseline | Intermediate | Final |
| --- | --- | ---: | ---: | ---: |
| macos | `rail_itinerary` | 0/3 | 0/3 | 2/3 |
| macos | `equipment_pickup` | 2/3 | 2/3 | 2/3 |
| macos | `support_handoff` | 2/3 | 1/3 | 1/3 |
| macos | `exhibit_planner` | 3/3 | 1/3 | 2/3 |
| linux | `rail_itinerary` | 1/3 | 0/3 | 2/3 |
| linux | `equipment_pickup` | 2/3 | 2/3 | 3/3 |
| linux | `support_handoff` | 2/3 | 2/3 | 3/3 |
| linux | `exhibit_planner` | 3/3 | 3/3 | 2/3 |

Seven final attempts remained unconfirmed. Jev chose `UNABLE` before the
first rail event on both platforms. Luna followed all nine exhibit actions
on both platforms but chose 13:00 for the requested 12:30 entry slot.
On macOS, Jev's first equipment request timed out before any browser action,
Luna's support run returned `action_outcome_unknown` after four of eight
events, and Gemini's eight support events included the Access queue where
the task required Network.

## Rail server events

The five expected events are Find trains, Express 09:20, Apply preferences, Add platform and Save itinerary. A complete event sequence still needs matching page checks and the independent fixture oracle.

| Platform | Route | Baseline events | Intermediate events | Final events | Final reason and markers |
| --- | --- | ---: | ---: | ---: | --- |
| macos | jev | 0/5 | 0/5 | 0/5 | verification_failed, model:unable, guard:repeated_invalid_submit=1 |
| macos | luna | 3/5 | 3/5 | 5/5 | verified, model:done_reconsidered |
| macos | gemini | 0/5 | 0/5 | 5/5 | verified |
| linux | jev | 0/5 | 0/5 | 0/5 | verification_failed, model:unable, guard:repeated_invalid_submit=1 |
| linux | luna | 3/5 | 3/5 | 5/5 | verified |
| linux | gemini | 5/5 | 0/5 | 5/5 | verified |

## Budget evidence

These counters cover only attempts that emitted fixed budget markers. The baseline has no such diagnostics. Missing counters do not establish zero repetition.

| Stage | OS | Diagnosed attempts | Wait | Scroll | More controls | Inputs | Unchanged | Max streak |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 5f7700b intermediate | macos | 2 | 13 | 0 | 0 | 11 | 16 | 13 |
| 5f7700b intermediate | linux | 1 | 9 | 0 | 0 | 15 | 11 | 9 |
| 5a2d1c6 final | macos | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| 5a2d1c6 final | linux | 0 | — | — | — | — | — | — |

| Stage | OS | Exhaustion markers | Repeat-input detail | Invalid-form guard |
| --- | --- | --- | --- | --- |
| 5f7700b intermediate | macos | steps+provider_calls 1, provider_timeout 1 | None reported | 3 runs, 11 submit-option omissions |
| 5f7700b intermediate | linux | steps+provider_calls 1 | None reported | 2 runs, 10 submit-option omissions |
| 5a2d1c6 final | macos | provider_timeout 1 | None reported | 2 runs, 2 submit-option omissions |
| 5a2d1c6 final | linux | None reported | None reported | 1 run, 1 submit-option omission |

An exhaustion marker is retained literally, including `unknown`. The counters describe observations and attempted operations, while fixture POSTs and task verification establish effects. Full typed markers, limits, usage, run IDs and hashes are in [results.json](results.json).

The earlier exploratory Jev macOS run confirmed 0/3 with 46 provider calls. Its source and binary identities are separate, and its rows are outside the agreed comparison.

The later label-hint pilot confirmed 2/2 with 32 provider calls on its separately identified patched build. These two pilot observations are also excluded from the comparison.

## Deterministic checks

Local Codex App Server checks use `standard_form`, their own executable hashes and programmatic accepted form responses.

| Artifact | Trial | Terminal | Calls | Steps | Rail events |
| --- | --- | --- | ---: | ---: | ---: |
| baseline | rail | verification_failed | 8 | 7 | 3 |
| intermediate | rail | verified | 11 | 10 | 5 |
| candidate | rail | verified | 11 | 10 | 5 |
| candidate | done-twice | verification_failed | 2 | 0 | — |
| candidate | unable | verification_failed | 1 | 0 | — |
| candidate | one-call | verification_failed | 1 | 0 | — |
| candidate | no-check | completed_unverified | 1 | 0 | — |
| candidate | unknown | outcome_unknown | 1 | 1 | — |
| candidate | repeat-input | limit_exceeded | 4 | 4 | — |
| candidate | repeat-wait | limit_exceeded | 4 | 4 | — |
| candidate | required-field | verified | 4 | 4 | — |
| candidate | formnovalidate | verified | 5 | 5 | — |
| candidate | last-done-page-completes | verified | 1 | 0 | — |
| candidate | wait-repair | verified | 4 | 4 | — |

The final executable matched all 12 expected terminal outcomes using 39 loopback calls and zero external provider calls. Expected rejection and uncertainty outcomes count as passing checks.

Earlier debug byte-boundary checks retain their own hash. Their results are not transferred to the final executable.

A separately frozen wire-test binary `a9394a55bff3632d85eb84028a7eebc39038251f41ec0fb1cc40c737693f1871` completed ten exact-byte and privacy cases with zero external provider calls. The JSON records request sizes and which requests were sent, while omitting the blocked strings and choice text.

The first full final-source test run exited 101 with 284 passed and 1 failed. The failure was `existing_mode_preserves_foreign_tab_and_browser_after_owned_click`, reporting `owned Chrome group termination failed: Operation not permitted (os error 1)`. Its isolated recheck passed. The cause of the first failure remains unestablished. Both log hashes are retained.

The 5f7700b intermediate validation passed 284 Rust tests with no failures or skips, and 14 Node tests. Log hashes are retained in JSON.

The 5a2d1c6 final full repeat passed 285 Rust tests with no failures or skips, and 14 Node tests. Log hashes are retained in JSON.

The [checkbox follow-up](../2026-12-01-form-checkboxes/report.md) records the earlier targeted run. Raw task values and pages remain local.
