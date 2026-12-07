# Native form checkbox follow-up

This check compares development `5751fad20b317e7e66473a5272d40627f6ec8978` with candidate `11d3f040745460714de518a81ea17a59764e8597` on four long workflows, three provider routes and two platforms.

| Platform | Build | Checkbox on | Checkbox off | Form not reached | End-to-end confirmed |
| --- | --- | ---: | ---: | ---: | ---: |
| macOS arm64 | baseline | 4/15 | 9/15 | 2/15 | 2/12 |
| macOS arm64 | candidate | 13/15 | 0/15 | 2/15 | 7/12 |
| Linux amd64 under Rosetta | baseline | 6/15 | 6/15 | 3/15 | 4/12 |
| Linux amd64 under Rosetta | candidate | 14/15 | 0/15 | 1/15 | 8/12 |

The 15 expected fields on each platform cover `Quiet coach`, `Protective case`, `On-call rotation`, `Audio guide` and `Step-free access` once per provider. Every expected state is on. The state comes from the recorded form submission. Form not reached means the expected submission was absent.

End-to-end confirmation additionally requires all page checks, the complete fixture oracle, verified artifact hashes and clean server exit. A correct checkbox submission can precede a later workflow failure. These first attempts used separate model decisions, so the comparison describes observed outcomes without assigning each difference to the code change.

A separate deterministic Codex App Server check enabled and disabled `Keep cold`, preserved the other checkbox settings and verified one POST for each trial. Both trials used two provider calls and two steps, with verified artifacts. A tight-input-budget trial used one call, performed zero steps and sent zero additional POSTs. All three local trials made zero external model calls.

The full candidate validation passed 276 Rust tests with zero failures or skips and 14 Node tests. Log hashes are recorded with the results.

The [machine-readable results](results.json) retain the named field states, per-attempt run IDs, original-row and source-file hashes, artifact hashes and platform-specific binary identities. Full task text and unrelated submitted values remain outside this report. The [earlier development qualification](../2026-12-01-development-mcp/report.md) records the full baseline matrix.
