# Development MCP qualification, 1 December 2026

The development build at `5751fad20b317e7e66473a5272d40627f6ec8978` confirmed **15/63** first attempts through the public MCP interface with `task_scope` on macOS. The published `0.4.0` baseline confirmed **8/63** in its earlier macOS run. Each run used the same 21-case corpus with three live provider routes.

The separate Linux amd64 run confirmed **15/63** first attempts. It ran under Docker Desktop with amd64 emulation on an arm64 host.

| Provider | Release macOS | Development macOS | Development Linux | Calls, macOS / Linux |
| --- | ---: | ---: | ---: | ---: |
| TypeSafe Jev | 2/21 | 3/21 | 3/21 | 148 / 148 |
| OpenAI Decision Luna | 3/21 | 6/21 | 7/21 | 100 / 109 |
| Gemini Decision | 3/21 | 6/21 | 5/21 | 140 / 169 |

All six matrix commands recorded every one of their 21 attempts and exited
with code 1 after reporting unconfirmed cases.

Of the eight provider-and-scenario pairs confirmed in the macOS release baseline, the development run confirmed seven on macOS and six on Linux.
The runs used different model decisions and times. These outcomes support neither per-attempt attribution to code changes nor a latency ranking. Product MCP exposes the configured provider and usage, while the response model identifier is unavailable.

The harness now captures fixture state after process exit, labels public URL checks, and requires verified artifacts. These validation changes limit direct causal comparisons. The hotel oracle uses its existing order-tolerant filter rule.

## Evidence for the 55 baseline attempts

| Baseline category | Attempts | Confirmed in development macOS | Confirmed in development Linux |
| --- | ---: | ---: | ---: |
| Policy-consistent scope stop | 28 | 0 | 0 |
| Budget exhausted | 8 | 1 | 1 |
| Uncertain action outcome | 8 | 5 | 4 |
| Independent verification failed | 10 | 2 | 4 |
| Execution failed | 1 | 0 | 0 |

The 28 baseline scope stops span 11 scenarios and are consistent with the policy for opaque controls. Their exact denied targets were not retained, so this is a group-level interpretation. On each development platform, all 28 scope stops report `operation=click cause=unresolved_effect`. [Admission policy](../../task-scoped-admission.md#task-scope)

All ten baseline `verification_failed` attempts had a false fixture oracle, including five at a summary route. Seven of eight budget failures hit their call or step ceiling. Gemini `navigate` recorded zero browser steps and one attempted provider call, with its underlying cause unresolved.

Five baseline uncertain actions had successful fixture oracles. These were `styled_filter` on all routes and `profile_form` on Luna and Gemini. Their effects were observed while acknowledgement remained uncertain. The three public Google attempts comprised two uncertain outcomes and one execution failure, without independent server oracles.

A passing Chrome regression exercises both fixtures when the page reads headers without consuming the response body. It covers the repaired completion mechanism. The original attempts retain the evidence limits above. [Regression source](../../../src/matrix_browser.rs)

The [results](results.json) link all 55 baseline attempts to their original hashes and development outcomes. Local rows summarize events, counters and mismatch field names without publishing form values or pages. Sequence equality supplements the fixture oracle and can differ for valid hotel filter permutations.

## Development outcome details

| Platform | Unconfirmed terminal reason | Jev | Luna | Gemini |
| --- | --- | ---: | ---: | ---: |
| macOS arm64 | `action_outcome_unknown` | 1 | 0 | 1 |
| macOS arm64 | `budget_limit` | 5 | 1 | 3 |
| macOS arm64 | `execution_failed` | 0 | 1 | 0 |
| macOS arm64 | `task_scope_expansion_required` | 10 | 10 | 8 |
| macOS arm64 | `verification_failed` | 2 | 3 | 3 |
| Linux amd64 | `action_outcome_unknown` | 1 | 1 | 1 |
| Linux amd64 | `budget_limit` | 4 | 1 | 5 |
| Linux amd64 | `task_scope_expansion_required` | 10 | 11 | 7 |
| Linux amd64 | `verification_failed` | 3 | 1 | 3 |

| Platform | Provider and case | Events, observed / expected | Mismatch fields or missing events |
| --- | --- | ---: | --- |
| macOS arm64 | jev / `profile_form` | 0 / 1 | 1 expected event absent |
| macOS arm64 | jev / `exhibit_planner` | 6 / 9 | `Audio guide`, `Step-free access` |
| macOS arm64 | luna / `rail_itinerary` | 3 / 5 | 2 expected events absent |
| macOS arm64 | luna / `equipment_pickup` | 7 / 7 | `Protective case` |
| macOS arm64 | luna / `exhibit_planner` | 9 / 9 | `Step-free access` |
| macOS arm64 | gemini / `autocomplete` | 0 / 1 | 1 expected event absent |
| macOS arm64 | gemini / `rail_itinerary` | 5 / 5 | `Quiet coach` |
| macOS arm64 | gemini / `support_handoff` | 8 / 8 | `On-call rotation` |
| Linux amd64 | jev / `profile_form` | 0 / 1 | 1 expected event absent |
| Linux amd64 | jev / `support_handoff` | 5 / 8 | `On-call rotation` |
| Linux amd64 | jev / `exhibit_planner` | 9 / 9 | `Audio guide`, `Entry slot`, `Step-free access` |
| Linux amd64 | luna / `rail_itinerary` | 3 / 5 | 2 expected events absent |
| Linux amd64 | gemini / `autocomplete` | 0 / 1 | 1 expected event absent |
| Linux amd64 | gemini / `library_research` | 5 / 7 | 2 expected events absent |
| Linux amd64 | gemini / `support_handoff` | 8 / 8 | `On-call rotation` |

| Platform | Owned-fixture confirmations | Public URL confirmations |
| --- | ---: | ---: |
| macOS arm64 | 15/60 | 0/3 |
| Linux amd64 | 15/60 | 0/3 |

Local confirmations require independent fixture checks. Public confirmations use the browser-observed URL. Each attempt starts a fresh process and verifies executable and artifact hashes. Server exit, browser cleanup and task completion are separate results. All failures and unknowns remain in the totals.

## Build and platform evidence

- Development source commit `5751fad20b317e7e66473a5272d40627f6ec8978`.
- Corpus SHA-256 `15d593fb5d0789bb9b69cf0fdfeae02b47a13b67b66b6f335b911f6238223b8e`.
- macOS arm64 browser Google Chrome 158.0.8127.89.
- macOS arm64 product SHA-256 `9dab9c0c36f35f37c568a5ca750a765d615974f1e863f77041df8bb4d42e5155`.
- macOS arm64 harness SHA-256 `6fd74ab551b2662ebe51f038b9dee7ad2249a030db7c8088d2ba524af0052197`.
- Linux amd64 browser Chromium 156.0.8078.114 Debian bookworm.
- Linux amd64 product SHA-256 `91cc33890b9b92b53306377916cd618632bdddb71b9bd1ce99fd852248acbf45`.
- Linux amd64 harness SHA-256 `7e7e81b0f50f7eb58a2ad8d9ad7a5b356fe1af14d299f7395792baf2acb0f945`.

macOS validation passed 273 Rust tests without failures or skips and 14 Node tests. That run used `e846143ab66a024af5fa0ea3e8c1b4d58b76abcb` with a test-only fixture synchronization change. The live artifacts remain bound to `5751fad20b317e7e66473a5272d40627f6ec8978`.

Three routes ran one attempt per case in isolated browser mode with `task_scope`. Each route has a 312-call corpus ceiling.

Linux execution status is **completed**. The runs used Debian Chromium 156.0.8078.114 in isolated amd64 containers under Rosetta on an arm64 Mac. The qualified configuration used the recorded Playwright seccomp profile and the container SYS_CHROOT capability for the Chromium sandbox. The browser ran as UID 10001 with no effective capabilities and no-new-privileges enabled. Initial probes under the default Docker policy failed namespace creation. The qualified configuration kept the browser sandbox enabled.

The machine-readable results retain source-file and original-row hashes, all first-attempt projections, platform status and baseline triage. Raw local evidence remains outside the public report. The [published release report](../2026-12-01-product-0.4.0/report.md) records the earlier run. [Verification procedure](../../verification.md#published-executable-through-mcp)
