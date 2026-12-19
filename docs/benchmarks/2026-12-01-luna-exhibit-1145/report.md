# Luna changes the museum entry time after selecting 12:30

The [full matrix](../2026-12-01-full-product-rerun/report.md) recorded
Luna submitting 11:45 on Linux at revision `56419ac`. The task asked for
the earliest entry after noon and step-free access. The form offered 11:45,
12:30 and 13:00. The server received all nine events. The time submitted
in the sixth event, Set visit options, was the only incorrect field.
[Scenario and expected events](../../../fixtures/cases.json)

## Reproduction

On the historical Linux origin (loopback port 43225), an instrumented
product build reproduced the failure on its first independent attempt on
both Linux and macOS. Both traces recorded the same decisions.

| Provider call | Decision | Resulting state |
| ---: | --- | --- |
| 10 | Check Step-free access | Checkbox checked, slot still empty |
| 11 | Select 12:30 | Both requested settings now match |
| 12 | Select 13:00 | Later than the earliest eligible slot |
| 13 | Select 11:45 | Earlier than noon |
| 14 | Submit Set visit options | The server records 11:45 and step-free access |

The submission caption on call 12 showed 12:30 and the checked box.
The alternative actions offered changes to 11:45 and 13:00. The product
executed the model's selected action each time. The previous form
instruction asked the model to match checkbox settings and leave unrelated
settings alone. It gave no direction for comparing the current selection
with the ordering in the goal.

Each reproduction matched the original Linux row's nine observed events,
22 provider calls, 20 browser steps, 74,001 input bytes and 11,201 output
bytes. On reaching the summary, Luna chose DONE twice. The product
reported `verification_failed` and stored no verification artifact.
The traces establish which choices caused the wrong submission. They
do not expose the model's internal reasoning.

## Change and fixed-state checks

Revision `74368b2002ed19fc7c947afe6e7cf918a8eb5351` adds optional
guidance when an observed native single-select and checkbox share a form.
It asks the model to compare options for each requested field with that
field's conditions and ordering, preserve matching selections, and leave
unrelated settings alone. If privacy or input size prevents the expanded
instruction, the shorter checkbox instruction gets its own check.
[Implementation](../../../src/task_runner.rs) · [MCP behavior](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds)

The fixed-state replays used the captured goal, page, recent actions and
options at port 43225. On call 12 the original wording led Luna to change
12:30 to 13:00 in three of three decisions. In two repetitions per state
the final wording produced the following decisions.

| Captured state | Decisions with final wording |
| --- | --- |
| Empty slot, checkbox unchecked | Select 12:30, 2/2 |
| Empty slot, checkbox checked | Select 12:30, 2/2 |
| Slot 12:30, checkbox checked | Submit 12:30, 2/2 |
| Slot 13:00, checkbox checked | Change to 12:30, 2/2 |
| Slot 11:45 after the two erroneous changes, checkbox checked | Submit 11:45, 2/2 |

The fix addresses the first unnecessary change while the selection is
correct. Recovery from the already erroneous 11:45 state remains
unreliable. The independent completion checks continue to reject a saved
route with the wrong time.

Nine additional Jev decisions checked the rail preferences form with the
final wording at its historical Linux origin. Jev selected Window, checked
Quiet coach, and submitted the ready form in all three repetitions of
each state. These replays use saved provider inputs and execute no
browser actions.

## Whole-workflow verification

All six independent attempts on `74368b2` used the product MCP server,
the shipped Luna preset, an isolated browser, `task_scope` and the corpus
limits. The first two attempts per platform used the historical Linux and
macOS origins. Only the fixture harness's bind port differed for these
runs. The third used the stock harness on a new port.

| Platform | Fixture ports | Confirmed | Calls / steps per attempt | Exact events per attempt |
| --- | --- | ---: | ---: | ---: |
| macOS arm64, Google Chrome 158.0.8127.89 | 43225, 59318, 53642 | 3/3 | 18 / 18 | 9/9 |
| Linux amd64 under Rosetta, Debian Chromium 156.0.8078.114 | 43225, 59318, 42637 | 3/3 | 18 / 18 | 9/9 |

Every server recorded exactly one Set visit options with Entry slot 12:30
and Step-free access on, followed by the expected route, owner and save.
Each product verified the final page checks, stored a 19-byte artifact
validated by the harness, and exited cleanly. The preceding intermediate
build `8843f1b` also passed three attempts on each platform.

The repeated macOS Rust suite passed all 292 tests, including ignored
browser tests and the new mixed-form guidance regression. In the first
suite run, one existing-tab test reported `initial navigation failed`. It
passed both on its own and in the repeated full suite. All 14 Node tests,
Rust formatting, all-target Clippy and the Python-free packaging check
passed.

## Retained evidence

The raw records and local validation logs are under
`.review/luna-exhibit-1145/`.

| Artifact | SHA-256 |
| --- | --- |
| Original-revision Linux diagnostic trace | `0168244f01ab3823f2f35191276c1685660ba03e2a22ca0d15e16f1ddf3900e6` |
| Original-revision macOS diagnostic trace | `ad79435b2a96cc0ea32ee1e4a9b524e32ffe53883b6abac810429b8de1eb9a61` |
| Final Linux results | `4778f31fd429d0c1984e3fd2b66b60d3103b1b9644b22e7e7d66b25b10dd0f2c` |
| Final macOS summary | `0b63cd13fc0897374443ab2c4a14f9f0026af4202f71ca3a71babf2d9502fea3` |
