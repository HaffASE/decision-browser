# Jev support handoff after Apply routing

The [full product matrix](../2026-12-01-full-product-matrix/report.md)
recorded a Linux Jev failure on `1bb58a3` at port 36237. The fixture received
five correct events, including Apply routing to Network Operations with the
On-call rotation enabled. The last page the product observed was the routing
form at `/support_handoff/stage/4`. After 11 decisions and 11 browser steps
the task returned `action_outcome_unknown` with
`browser:input_may_have_been_dispatched`. Add note, Review handoff and Save
handoff draft were absent. [Fixture](../../../fixtures/cases.json)

## Reproduction

Three fresh instrumented Linux runs of the original revision at the same
port completed all eight events. A macOS diagnostic run on `93aedf0` also
completed the handoff. In that trace step 11 submitted Apply routing,
step 12 selected Diagnosis, step 13 filled the note, and step 14 submitted
Add note. A separate macOS replay made 40 successful native form submissions
against a local server with response delays of 0, 20, 40 and 48 ms.

A Linux timing test at the original origin isolated a failure in the
browser transport. It marked the response to the genuine routing POST at
`/support_handoff/stage/5` and delayed handling of its CDP
`Fetch.getResponseBody` reply by 70 ms when it arrived during a short UI
poll. The case, provider choices, network messages and browser actions
were real. In the first attempt the reply arrived with 10.7 ms left in
the poll. On resumption the compulsory `Fetch.fulfillRequest` write
returned `CdpWriteNotStarted`. Chrome could not display the next page.
The runner stopped with the same last URL, 11 calls, 11 steps, 25,956
input bytes and the same five correct server events as the matrix failure.
In the second attempt the reply did not cross the short poll and all
eight events completed.

This reproduces a timing defect with the observed failure signature. The
original matrix row retained no inner CDP error, so it cannot identify the
original timing or rule out another transport error.

## Change

On `37fa9fed88048f27147e94ad2b7d43923748323a`, UI polling keeps its own
read and write deadline. A network callback received during a poll uses the
network settlement budget of up to three seconds, capped by the task
deadline. After servicing that callback, the transport restores the poll's
socket deadline. The existing cancellation and network policy checks apply
to the callback. No browser input is replayed.
[UI settlement behavior](../../browser-scenarios.md#ui-settlement-ab)

The transport regression exercises a document POST response at an expired
UI cutoff, verifies exactly one fulfillment, and checks that the pending
request drains. The companion cancellation test checks that cancellation
prevents the write and restores the socket deadline. The fulfillment test
failed on the old handler and passed with the fix.

## Whole-workflow checks

Two clean Jev attempts per platform used the product MCP server,
`task_scope`, an isolated browser and the checked-in limits. Each platform
used the historical Linux fixture origin first and a fresh origin second.
Only the fixture bind port changed on the fixed-origin harness.

| Platform | Ports | Verified | Provider calls / browser steps per run | Exact events per run |
| --- | --- | ---: | --- | ---: |
| macOS arm64, Google Chrome 158.0.8127.89 | 36237, 52058 | 2/2 | 16 / 16 | 8/8 |
| Linux amd64 under Rosetta, Debian Chromium 156.0.8078.114 | 36237, 43231 | 2/2 | 16 / 16 | 8/8 |

Each server recorded a single Apply routing and a single Add note with
`Compare edge counters` tagged Diagnosis, followed by Review handoff and
Save handoff draft. Each run returned a verified artifact and its product
server exited cleanly.

Two additional Linux runs repeated the 70 ms delay on the fixed build.
Both exercised the targeted callback, with 3.4 ms and 14.0 ms left in the
UI poll respectively. Each completed all eight expected events in 16 calls
and 16 browser steps, including exactly one routing submission and one
note. Both produced a verified draft.

The local Rust suite passed all 291 tests, including the two new transport
regressions and the existing lost-input-acknowledgement test. The Node
suite passed all 14 tests. Formatting, Clippy and the Python-free repository
check passed.
