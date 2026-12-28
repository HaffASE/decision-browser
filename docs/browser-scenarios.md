# Browser scenarios

The native matrix runner serves the checked-in loopback fixtures, uses a real
sandboxed Chrome through CDP, and verifies both page checks and server-recorded
events. The public `public_google_products` case clicks Products in the main
navigation of [About Google](https://about.google/) and independently verifies
[the exact destination](https://about.google/products/). The corpus has 21 goals
with finite limits.

```sh
cargo build --locked --release --bin browser_matrix
./target/release/browser_matrix --list
./target/release/browser_matrix jev /absolute/path/new-jev.jsonl
./target/release/browser_matrix luna /absolute/path/new-luna.jsonl
./target/release/browser_matrix gemini /absolute/path/new-gemini.jsonl
```

A case name after the output path selects a targeted run. Output paths must be
fresh. Every attempted case writes a row with confirmation, elapsed time,
provider time, observed actions, checks, event oracle and error. Keep failures
when summarizing timing. List reruns as subsequent attempts.

The matrix is a standalone native runner. The Codex product test adds the MCP
start, polling, approval and artifact lifecycle. [Verification](verification.md)

For the background-tab scenario, use the native control at
`/counter/?control=native` in a selected, visible Chrome. The fixture records
three increment events. The browser witness records which tab stays selected
and which tab closes. [Headed Chrome acceptance](verification.md#headed-chrome-acceptance)

## UI settlement A/B

The separate `ui_settle_ab` runner compares the pinned fixed-wait baseline
`76ae8a4d6da8b65c06a300ff598a91a335efe9a8` with a clean candidate build on
the same Chrome executable. It uses deterministic loopback pages, fixed
actions, fresh browser processes and profiles, and zero provider calls. The
default run uses ten alternating baseline/candidate pairs per case and a
150 ms fixture delay on Ubuntu 22.04 and macOS 15. Every sample is retained.
There are no automatic input retries.

| Case | Exact server event sequence | Final page check |
| --- | --- | --- |
| `counter` | Three `increment` events | `#status` is `Count: 3` |
| `autocomplete` | `selected`, query `orbital` | `#status` is `Selected: Orbital mechanics` |
| `delayed_menu` | `open`, then section `science` | `#status` is `Science headlines` |
| `loading_overlay` | `load`, then `confirm` | `#status` is `Result confirmed` |
| `background_stream` | Three `increment` events while SSE and DOM updates continue | `#status` is `Count: 3` |

For ordinary actions, semantic UI settling waits at most 50 ms for relevant
DOM or geometry changes. Filling a control inside a `role="combobox"` can wait
up to 200 ms for its referenced suggestion list to open, change or close. Both
windows can end early when the probe finds a relevant state change or document
change, and each stays within the task deadline. When a window expires, the
runner resumes ordinary observation and checks actionability again before
another input.

If Chrome delivers a paused network request or document response during a
UI poll, the runner services that event under its three-second network
budget, bounded by the task deadline and cancellation. A short UI timeout
can therefore end the poll while the submitted form's response is still
being handled. The runner sends the browser input only once.

The explicit `wait` action retains its separate bounded 300 ms wait and
cancellation and deadline checks. It does not use the 50 ms or 200 ms semantic
window.

Qualification requires at least ten complete pairs on each operating system.
Every baseline and candidate sample must pass both its page check and exact
server-event oracle. Candidate browser-only median must be at most 90% of
baseline for `autocomplete` and `delayed_menu`. Candidate end-to-end median
must be no more than 105% of baseline for each of the five cases. The comparison
publishes p95 diagnostics, but p95 does not decide pass or fail. These
thresholds do not establish a speed claim until the comparison passes on both
operating systems. See [the A/B build and verification procedure](verification.md#ui-settlement-ab-acceptance).

## Action readiness A/B

The [current comparison](benchmarks/2026-12-27-input-observation/README.md)
includes separate G4, G6 and N3 runs against the previous P1 build and
the original baseline. Both platforms also repeat G3-reverse. The
[previous report](benchmarks/2026-12-27-g3-reverse/README.md) retains the
[controlled reproduction](benchmarks/2026-12-27-g3-reverse/diagnostic/README.md)
of a UI probe expiring during the original wait.

The [loopback fixtures](../scripts/action-readiness-fixtures.mjs) exercise
the [simple isolated path](browser-control-stage-one.md#readiness-after-fill-and-select)
through MCP with no requested checks. A local adapter chooses from the
actual action menu and receives the same public observation a provider
would see. A separate browser session observes fixture events. The local
HTTP servers record requests, overlapping responses and cancellations.
Each run uses a fresh browser profile.

| Cases | Trigger | What the first decision after input should see |
| --- | --- | --- |
| F1, F2-0, F2-120 | Combobox updates synchronously or on a 0 or 120 ms timer | New suggestions |
| F3 | Native selection, linked panel busy for 25 ms | Updated panel |
| G1, G2 | Fetch with a 700 ms response or XHR after a 300 ms debounce and 400 ms response | Final suggestions |
| G3, G3-reverse | Two overlapping GETs in both completion orders | Latest generation after the busy state clears |
| G4, G5, G6 | An open GET replaces a local list, focus opens an old list, or temporary options disappear | Final options, with exactly one input |
| N1, N2, N3 | Plain field, pre-existing long poll with SSE and hidden mutations, or new hanging GET | Filled field, new suggestions, or stable local choices after both waits |
| C1 | Fill from the local text endpoint | New suggestions after exactly one generation |
| C2, C2-spa | Native link or delayed same-document route | Expected URL and destination text after one click |

Each operating system runs 20 alternating pairs per variant, 340 pairs
in all. The driver measures time from sending the action response (the
generated text for C1) to the first decision request and to the first
request containing the expected result. A wait before useful data arrives
counts as a real local decision. This separates promptness from usefulness.
See [qualification commands and thresholds](verification.md#action-readiness-acceptance).
These fixtures measure a deterministic adapter. They cannot predict how a
live model will choose actions on other pages.

## Recorded results

### 0.3.0 qualification

Jev 1.14.0, OpenAI Decision Luna and Gemini Decision 1 each confirmed all 21
cases on the first attempt of the same 0.3.0 build. The report records
per-case outcomes, durations, call counts and earlier failed attempts.
[Live 0.3.0 qualification](benchmarks/2026-11-28-live-0.3.0/report.md)

### Rust cutover

The Rust cutover run attempted all 63 cells on macOS arm64 with Chrome for
Testing 151.0.7922.34. The three routes ran concurrently. Medians cover every
first attempt, including browser cleanup and API failures.

| Route | First attempts confirmed | Median elapsed | Confirmed including reruns |
| --- | ---: | ---: | ---: |
| Jev | 16/21 | 5.516 s | 21/21 |
| OpenAI Decision Luna | 13/21 | 8.941 s | 21/21 |
| Gemini Decision | 16/21 | 5.730 s | 21/21 |

Sixteen first attempts reached the page and event checks but could not confirm
process-group cleanup. Two stopped on provider errors. Targeted repeats confirmed
each remaining cell. The last Luna `equipment_pickup` repeat passed in 12.473 s
after the owned Chrome process-group probe fix. [Cutover attempts and reruns](../fixtures/rust-cutover-matrix-2026-11-28.json)

### Earlier Rust candidate

The second 28 November 2026 run confirmed 60 of 63 cells. Jev and Gemini reached
the limit on `article`, and Luna reached it on `rail_itinerary`. Targeted reruns
after progress fixes confirmed the remaining cases. The evidence retains the
first failures and a Gemini HTTP 400 encountered during a rerun.
[All attempts](../fixtures/live-matrix-followup-2026-11-28.json)

Historical series under `docs/benchmarks` retain the original dates, browser
versions, provider routes and outcome rules. The migration's copied source files
are available in [the pinned Git tree](https://github.com/HaffASE/decision-browser/tree/7babeb4114130e1bf97bd0f23599405b70965372/docs/benchmarks/2026-11-17-browser-matrix/capture-source).
