# Luna exhibit selection

Development candidate `f2ac90dd55d89156064631d2e6ccdf764a0ea152` adds the
current single-select option to the model's form-submission caption. This
follow-up checks Luna's `exhibit_planner` selection of the earliest slot after
noon. The fixture offers 11:45, 12:30 and 13:00, so the correct selection is
12:30. [Fixture definition](../../../fixtures/cases.json)

## Reproduced decision

An instrumented macOS run of `5a2d1c677ecaeeb277fa1d7ebbff47b771a8b51a`
recorded this sequence on the visit-options form.

| Provider call | Selected action |
| --- | --- |
| 10 | Select 12:30 |
| 11 | Check Step-free access |
| 12 | Change the slot to 13:00 |
| 13 | Submit visit options |

At call 12 the full goal still specified the earliest slot after noon.
The alternative select captions and recent actions both showed the existing
12:30 selection. The submission caption showed only the checkbox setting.
The server recorded all nine workflow events with the wrong 13:00 slot,
and the independent oracle correctly returned `verification_failed`.
The attempt used 21 provider calls and 19 browser steps.

A preceding instrumented attempt on
`ba2f7af4205448132a35dbad58535f5406d41e0c`, whose product code is `d5f5338`,
completed with 12:30 in 18 calls and 18 steps. These observations establish
variable model behavior and an unnecessary change after a correct selection.
The trace does not expose the model's internal reason for that change.

## Fixed-state comparison

The probe reused the exact failing call-12 goal and page state. Nine provider
calls used rotating arm order ABC, BCA and CAB. The probe performed no browser
actions. Every arm retained the same action positions and possible outcomes.

| Arm | Caption change | Three decisions |
| --- | --- | --- |
| A | Original captions | Changed 12:30 to 13:00 in 3/3 |
| B | Submission lists current Entry slot 12:30 and checked Step-free access | Submitted in 3/3 |
| C | B plus explicit change-from/to captions for slot alternatives | Submitted in 3/3 |

The implementation uses B. It describes the actual visible selection using
its option label and the native form owner. Empty placeholders, ambiguous
value matches, disabled options and multiple-select controls are excluded.
The expanded caption uses the existing byte-budget and privacy fallback.
The chosen value remains a model decision, and the fixture oracle remains an
independent check. [Caption behavior](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds)

## Final whole-workflow checks

Two fresh Luna attempts were scheduled per platform before execution. Each
uses the stock product MCP surface, isolated browser, `task_scope` admission,
a fresh fixture and product server, and the unchanged corpus limits. The
limits are 24 provider calls, 24 browser steps and 180 seconds. The source is
`f2ac90dd55d89156064631d2e6ccdf764a0ea152` in every final build.

All four attempts completed with all nine exact events, the 12:30 slot,
Step-free access enabled and a stored verification artifact. Their product
and fixture servers exited cleanly. Together they used 72 provider calls and
72 browser steps.

| Platform | Attempt | Result | Calls | Steps | Slot | Exact events |
| --- | ---: | --- | ---: | ---: | --- | ---: |
| macOS arm64 | 1 | verified | 18 | 18 | 12:30 | 9/9 |
| macOS arm64 | 2 | verified | 18 | 18 | 12:30 | 9/9 |
| Linux amd64 under Rosetta | 1 | verified | 18 | 18 | 12:30 | 9/9 |
| Linux amd64 under Rosetta | 2 | verified | 18 | 18 | 12:30 | 9/9 |

macOS used Google Chrome 158.0.8127.89 on arm64. Linux used Debian Chromium
156.0.8078.114 on amd64 under Rosetta, with an unprivileged browser and seccomp.
The final runs used the shipped Luna preset. Product MCP does not expose the
model version returned by each provider response.

## Local transport and privacy checks

Fourteen expected outcomes passed through Codex App Server, MCP and Chrome
on the final macOS executable. Four alternate forms used shuffled time labels,
a disabled earlier candidate, mixed time and non-time labels, and a second
form. Each produced one correct POST and a verified artifact. The submit
caption identified the current same-form label and excluded the other form.
Opaque option values and hidden fixture reference text stayed out of every
captured provider request.

Five inspection cases omitted selected-option captions for ambiguous values,
a disabled selected option, a multiple-select control, a hidden control and
an unlabelled control. A privacy case rejected a blocked option before any
provider request. Blocking only the new caption wording fell back to the
original shorter action caption. The same fallback fit exactly within 2,054
input bytes, while a 2,053-byte ceiling stopped before the second request.
These runs made 20 received loopback requests and zero external provider
requests. Product usage counted 21 attempted calls because one attempt was
rejected by the local byte limit.

## Provenance

Raw diagnostic and final JSONL files remain in the local evidence directory.
The hashes below identify the retained artifacts.

| Artifact | SHA-256 |
| --- | --- |
| Successful pre-fix diagnostic executable | `6ee0a662cceae3a34b8e57106df7b261a0361bd78a3d3546cb632c7dba0e2955` |
| Successful pre-fix diagnostic JSONL | `02024a470b2f4a21db59ac113bf7561ee8330aa5862e609316553090fcb28043` |
| Failing 5a2d1c6 diagnostic executable | `18bfd79d5e956e7d63e583964027a598c047acb300630b14f33c5aba25ef13a6` |
| Failing 5a2d1c6 diagnostic JSONL | `8ce7c21ae25b6a74c41a5a5b1b5f0e04fbc5a1d4ba696ea6b8d080a44b4ecb47` |
| Failing decision trace | `098cdfdd6e255d3f65154293e267183dc017e17af5f8964021b4e19e96eb1d1b` |
| Fixed-state probe inputs | `0146fc23cbb1b050c7dc9243c417acbd2406de7b4ca2d3dd170948951a4b9555` |
| Fixed-state probe results | `0f00e6e014dd14f9b7d98e2904dce8d3bc2f27b2fd7b429c7268b92dcf696e29` |
| Final source archive | `cb0f274cc2d616995abb10f691fbd46398664623e74e90004103e70820ea75e7` |
| Final macOS executable | `2b3926e2f785d93203e51663754449bf676f18dd399ce0269200e76bd8f45bb4` |
| Final macOS harness | `46047e9d3f9742a013750065a9bf73c10139d89c08321881d027eff544a2660c` |
| Final macOS attempt 1 JSONL | `a63c8ebbe646fbf0ee367eff9b580c626d465ae04f3cecc8cc71a7c90e474748` |
| Final macOS attempt 2 JSONL | `1c72cfdb939a55fe25599cf0d42553daa4783eb98501111eb3d22f804a1fa5e4` |
| Final wire summary | `fe0cb002f67621f7311644992fdef8e38531e30b865974465471fce874eace57` |
| Final Linux executable | `046aa318710b4575bd2945b451e5105a7f966c502db804d907c298de2bd0e459` |
| Final Linux harness | `a841cbfa182defd89a0ee4af860ab0dd01f1f7f054b3c556a255981418d1f07a` |
| Final Linux attempt 1 JSONL | `805d3a9eafd57988719f0a48cda4d8bee877d3a0513443c5285108a78e76d029` |
| Final Linux attempt 2 JSONL | `df35d394514fe7181065c61bb03f168d2cd6e24e3424ac7d5297be3c3b1897a4` |
| Linux cleanup | `a31b0ee4e315599a1ca3c53b19bd67572fecfc224f2649377bebeafe7bf96612` |

The Linux runner removed its test image tags and volumes, then returned Docker
Desktop to its initial stopped state.

The exact candidate source passed 288 Rust tests across 13 executables with
zero failures or skips. The full command was
`cargo test --locked --all-targets --no-fail-fast -- --include-ignored --test-threads=1`.
All 14 Node tests passed. Formatting, all-target Clippy with warnings denied,
JavaScript syntax, Python-free packaging and native version checks passed.

| Validation log | SHA-256 |
| --- | --- |
| Rust suite | `65d022707e9908c99ee683dbe88114118240c5fae457d9db1c782dcbda4e81c0` |
| Node suite | `faaf0dbc43973098f508a44e13354dce22d852b7d96e6a9870767d29f1d60cb1` |

Four whole-workflow repetitions establish the observed result for this
fixture. This follow-up covers one workflow on development builds. The
preceding wider comparison is retained in the
[task progress report](../2026-12-01-task-progress/report.md).
