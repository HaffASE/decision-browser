# Gemini queue selection in the support handoff

The user goal specifies ticket R-214 in the Network queue. The first page
offers Access, Network and Storage. The independent fixture checks the
queue submitted by Search tickets and seven subsequent events, ending with
Save handoff draft. [Fixture](../../../fixtures/cases.json) ·
[Earlier macOS and Linux matrix](../2026-12-01-task-progress/report.md)

## Reproduction on macOS

The archived macOS run of `5a2d1c6` reached the summary page with Access.
It retained the eight server events and aggregate usage. A fresh
instrumented run of that revision on its original loopback port, 54814,
reproduced the same events and usage (19 provider calls, 17 browser steps,
51,532 input bytes and 9,932 output bytes). Its decision trace captured
the following sequence.

| Provider call | Action | Result |
| ---: | --- | --- |
| 1 | Select Network | Browser reported Network as selected |
| 2 | Fill Ticket number | Browser reported R-214 and Network |
| 3 | Select Access | Browser reported Access as selected |
| 4 | Click Search tickets | Server received R-214 in Access |

At call 3, the full goal, recent actions and dropdown alternatives identified
Network. The button read `Click "Search tickets"` and Enter read
`Press Enter in "Ticket number"`. Neither submission action showed the queue
it would send. All seven later events matched, including routing to Network
Operations. Two earlier diagnostic runs on fresh ports, one on `5a2d1c6`
and one on `6e32467`, each submitted Network and verified in 16 steps. The
original archived run has no per-call trace. The sequence above comes from
the new reproduction.

## Same decision with the selected queue visible

The registered comparison used the shipped Gemini preset. The old Network
arm matched the failing call 3 exactly, including the URL, goal, recent
actions and ordered action labels. The updated arm changed only the captions
of the two submission actions, adding `"Queue" selected "Network"`.
No browser actions were executed in these probes.

| State | Captions | Decision in three calls |
| --- | --- | --- |
| Empty queue, empty ticket | Original | Select Network, 3/3 |
| Network selected, ticket filled | Original | Change to Access, 3/3 |
| Same Network state | Updated | Click Search tickets with Network, 3/3 |
| Constructed Access state, ticket filled | Original | Change to Network, 3/3 |
| Same constructed Access state | Updated | Change to Network, 3/3 |

The existing fix in `f2ac90d` gives both submission actions the displayed
option label from their own form. The new regression in `9ed8ec7` exercises
the ticket-search form with a filled input, each queue in turn, and both
submission actions. The other queue remains selectable. Adding just this
test to `5a2d1c6` reproduced the old bare Enter caption and failed the test.
The test passed on `9ed8ec7`. [Submission caption behavior](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds)

## Full workflow on macOS and Linux

All four final attempts used a clean build of
`9ed8ec79795ea583cb6319064c5954830d4b15b0`, the shipped Gemini preset, the
product MCP server, an isolated browser and task-scope admission. Each
platform scheduled two attempts in advance. The first macOS fixture harness
bound to port 54814 to reproduce the original origin. The other three used
the standard harness and fresh ephemeral ports.

| Platform and browser | Port | Calls | Steps | Submitted queue | Exact events |
| --- | ---: | ---: | ---: | --- | ---: |
| macOS arm64, Google Chrome 158.0.8127.89 | 54814 | 16 | 16 | Network | 8/8 |
| macOS arm64, Google Chrome 158.0.8127.89 | 51345 | 16 | 16 | Network | 8/8 |
| Linux amd64 under Rosetta, Debian Chromium 156.0.8078.114 | 35445 | 18 | 18 | Network | 8/8 |
| Linux amd64 under Rosetta, Debian Chromium 156.0.8078.114 | 45417 | 16 | 16 | Network | 8/8 |

Each run ended `verified` with a stored artifact. The independent fixture
matched every event and field, including the initial ticket search, fault
classification, routing, note and saved draft. All four product servers
exited cleanly. These results cover this workflow on the two environments.

The full macOS Rust suite passed all 289 tests across 13 executables with
ignored tests enabled. All 14 Node tests passed. Rust formatting, all-target
Clippy with warnings denied and the Python-free packaging check also passed.

## Evidence

Raw runs and decision traces are retained locally under
`.review/gemini-support-followup/`.

| Artifact | SHA-256 |
| --- | --- |
| Reproduced run JSONL | `687e9df56ebd923ba2f64f91994e61a32e131bff4110bc9f3ba1ac6a875277d3` |
| Reproduced decision trace | `9227f7c47fbb8901b22a2bf41054cdfbb68f35050038d262ad42f27e9580814f` |
| Fixed-state comparison inputs | `82407a35fece7761db3394a848f7a7eec8ab743406d1e7f0a2e101e8192785be` |
| Fixed-state comparison results | `d5d3e4a9da681cf2cf753e165644120f54f75fe5de60e8b289da2a85e51b33ce` |
| macOS final JSONL on port 54814 | `e820239b33d987c4ba86ecae4a665d9af074feb646cf77a922c2c20de5f2d6ad` |
| macOS final JSONL on port 51345 | `4208384b743e6f7fa9651ba2efd30990eb8c6d6a5a5bab8d2b32af324cc24bbe` |
| Linux final JSONL on port 35445 | `40b94e618272e030ffbb80bef5daac5e9a65964c416dae575e73fa7632d11e41` |
| Linux final JSONL on port 45417 | `9c4ff54dd09fce4d186b36f85c5b666b15ed82b71d2b1715a03bd15802fabdf4` |
