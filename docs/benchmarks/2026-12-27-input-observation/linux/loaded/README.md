# Linux comparison under concurrent host load

This diagnostic compared the [previous build](../../../2026-12-27-g3-reverse/README.md)
with the optimized build before the idle-host series. Load averages exceeded
150 on an eight-core host. While the benchmark was running, three consecutive
two-second samples reported 0% CPU idle. No other processes were stopped.
The [pilot](pilot/summary.json), [observer control](overhead/summary.json)
and [A/A](aa/summary.json) passed. N1 reached −4.99% in A/A, close to the
5% limit. The run used an independent [frozen schedule](direct-frozen.json).

**The G4 task time exceeded the 5% limit.** The smoke-mode
[report](direct/summary.json) checks completeness, calls and outcomes.
The table also applies the latency and task criteria. Both builds produced
20/20 useful first results and 40 local decisions per case, without any
text generation. The raw [attempts](direct/attempts.jsonl),
[requests](direct/calls.jsonl) and [events](direct/events.jsonl) include
all 120 attempts. No data from these pairs enters the other comparisons.

| Case | Saving, ms | Useful time | p95, ms | Wins | Task time |
| --- | ---: | ---: | ---: | ---: | ---: |
| G4 | 9.2 | −2.55% | 463.7 → 420.8 | 13/20 | **+8.60%** |
| G6 | 6.0 | −1.60% | 424.7 → 403.3 | 12/20 | −5.87% |
| N3 | 11.2 | −2.98% | 596.9 → 399.0 | 15/20 | +1.95% |

## Where the G4 difference appeared

Each cell is the median paired change in milliseconds, optimized minus
previous. Each phase has its own median, so the entries need not add up.
The first request precedes the choice of input and the watched wait.
The useful interval starts when the adapter replies with that choice.

| Case | Start to first request | First adapter reply time | Reply to useful request | Useful request to end | Entire task |
| --- | ---: | ---: | ---: | ---: | ---: |
| G4 | +109.9 | +0.1 | −9.2 | +15.0 | +143.0 |
| G6 | −49.0 | +2.7 | −6.0 | −31.9 | −103.2 |
| N3 | +6.4 | +2.2 | −11.2 | +25.4 | +29.7 |

Most of the G4 difference appeared before input. The journals identify the
phase but cannot establish which competing process or operation caused it.

## Separate comparison against the pre-P1 build

A [second diagnostic series](targets/summary.json) compared the
[original A](targets-frozen.json) with the same B6. The two experiments
ran at different times and load levels. Compare sides within each pair.
A and B6 each recorded 60/60 useful first observations, 120 local decisions
and no text requests in this series. The residual costs below are positive
in all three cases. All three stayed inside the task and useful time limits.

| Case | Extra time, ms | Useful time | p95, ms | Wins | Task time |
| --- | ---: | ---: | ---: | ---: | ---: |
| G4 | 3.7 | +1.12% | 346.0 → 351.1 | 7/20 | −6.68% |
| G6 | 5.0 | +1.55% | 345.0 → 375.1 | 7/20 | +2.42% |
| N3 | 0.9 | +0.28% | 355.0 → 369.8 | 9/20 | +4.88% |
