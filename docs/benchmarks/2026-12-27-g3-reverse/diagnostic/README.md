# Reproducing the lost observation

The original [macOS attempt 49](../../2026-12-27-action-readiness-p1/validation.md#incomplete-observation-in-the-repeat)
ended about 239 ms after the fill with two cancelled GETs. That journal
does not identify the failing browser command. A fresh [20-pair run](before/summary.json)
of the very same release binaries completed normally. It cannot rule out
an intermittent scheduling problem.

## What we could reproduce

A short optional UI poll could reach its deadline **after** the WebSocket
library accepted a small frame into its write buffer and **before** the
first flush. At that point the old client had to treat the socket as
uncertain. It stopped the task after the input. Chrome closed the pending
connections before the page could display the final result.

In the [regression test](https://github.com/HaffASE/decision-browser/blob/e8f4730b5d8fd1973a376066162240c5d2eda292/src/browser.rs#L5503) the first two
checks succeed. The third check runs at the cutoff. Before the repair this
produced `CDP probe write deadline exceeded`. After the repair the probe
times out normally and the next read on the same connection returns
`current`, even with the earlier response still in transit.

[The transport change](https://github.com/HaffASE/decision-browser/blob/e8f4730b5d8fd1973a376066162240c5d2eda292/src/browser.rs#L1533) uses one nonblocking
send including the first flush for optional UI probes. The guard and
deadline still apply before queueing and while waiting for a reply.
If the write would block, only the buffered frame can be flushed.
[Real socket backpressure](https://github.com/HaffASE/decision-browser/blob/e8f4730b5d8fd1973a376066162240c5d2eda292/src/browser.rs#L5677) must still
produce a hard error on expiry for both write paths. Input, mandatory
Fetch commands and the route probe retain their previous checks. No
deadline, model budget or permission changed.

## Controlled scheduling experiment on macOS

The [instrumenter](../../../../scripts/instrument-g3-poll.mjs) builds
disposable archives. A poll of the settlement observer with **two allowed
GETs still pending** pauses at the third guard until the original deadline
or 35 ms past it. It then records a marker in the attempt's private
directory and invokes the real guard. The identical diagnostic driver
records and checks the marker before cleanup. The normal binaries have
no such hook. The archive verifier checks each marker journal against a
pinned digest and the complete side and attempt schedule.

| Delay | Candidate | Markers on B | Successful B | First useful B | HTTP per B |
| --- | --- | ---: | ---: | ---: | ---: |
| To deadline | [B3](delay-old-0/failures.txt) | 4/4 | 0/4 | 0/4 | 1 |
| To deadline | [B4](delay-new-0/calls.jsonl) | 4/4 | 4/4 | 4/4 | 2 |
| 35 ms past deadline | [B3](delay-old-35/failures.txt) | 4/4 | 0/4 | 0/4 | 1 |
| 35 ms past deadline | [B4](delay-new-35/calls.jsonl) | 4/4 | 4/4 | 4/4 | 2 |

All 16 corresponding A controls completed with three requests each and
zero markers. Every attempt produced exactly one fill. B3 consistently
reported `action_outcome_unknown` at `action_settlement` with input
completed and `ui_settlement_failed`. In three of the four cutoff trials
both GETs were cancelled. In the remaining five failures the server
recorded an end for GET 2 and cancellation for GET 1. B4 completed GET 2 before GET 1
in every trial and returned the latest generation on the first decision.
The single request on a failed task only selected the input. It cannot
serve as the cost of a successful task.

The earlier exploratory [cutoff](cutoff-before/summary.json) and
[overshoot](fault-before/summary.json) series retained here did not
record markers. Neither contributes to the table. All diagnostic runs are
separate from the ordinary release comparison. The experiment establishes
a sufficient cause of this failure pattern. The missing command-level
data from attempt 49 prevents a definitive attribution of that event.

## Repeat the experiment

Use the environment and clean baseline A described in the [report](../README.md).
Set `A_BIN` to its absolute executable path. Run from the repository root
with `DECISION_BROWSER_CHROME` set and Rust 1.100.0 on PATH. The revision in
each manifest identifies the source before instrumentation. See
[build fingerprints](builds.json) for the modified source and binary digests.

```bash
work=$(mktemp -d)
for revision in 301881bb4b8a8c635380d696ec408fb9f0e4b43d e8f4730b5d8fd1973a376066162240c5d2eda292; do
  for delay in 0 35; do
    dest="$work/$revision-$delay"
    node scripts/instrument-g3-poll.mjs "$revision" "$dest" "$delay"
    (cd "$dest" && CARGO_TARGET_DIR="$dest/target" cargo build --locked --release --bin decision-browser)
    node "$dest/scripts/g3-diagnostic.mjs" --mode smoke --cases G3-reverse --pairs 4 \
      --baseline "$A_BIN" --candidate "$dest/target/release/decision-browser" \
      --revision "$revision" --out "$dest/results"
    node scripts/verify-action-readiness.mjs "$dest/results"
  done
done
```

B3 should produce a nonzero comparison result. Inspect its failures and
markers before comparing with B4.
