# G3-reverse recovery and P1 qualification

**The repaired candidate passed the paired browser criteria on both systems.**
The fix removes a scheduling race in a short UI probe. In the full comparison,
all 40 G3-reverse tasks on the candidate completed the two GETs in reverse
order, performed one fill and returned the latest result on the first
observation. Another 40 dedicated candidate attempts had the same outcome.
The [earlier failure](../2026-12-27-action-readiness-p1/README.md) remains
in the historical record. One unrelated Linux link test still fails.

| Full comparison, A → B4 | macOS | Linux |
| --- | ---: | ---: |
| Successful attempts | 340 → 340 | 340 → 340 |
| Useful first observations | 240 → 340 | 240 → 340 |
| Local HTTP requests = reported usage | 800 → 700 | 800 → 700 |
| Decisions | 780 → 680 | 780 → 680 |
| Text requests | 20 → 20 | 20 → 20 |
| Pairs with an increase in any call counter | 0 | 0 |
| G3-reverse median paired saving | 163.2 ms | 163.2 ms |
| G3-reverse paired time to useful result | −16.77% | −16.57% |
| G3-reverse p95 time to useful result | 985.7 → 829.7 ms | 991.0 → 827.3 ms |
| G3-reverse paired task time | −8.75% | −11.86% |

On macOS the first post-input request in G3-reverse moved from 514 to 814 ms
(medians). A requested a decision while the result was still pending,
then asked again at 975 ms. B4 waited for the useful result and requested
a decision once at 814 ms. Both sides also requested the original fill.
The reduction of one decision is measured against successful baseline tasks.

The [measurements](measurements.md) include all 17 cases on each system,
the dedicated runs, A/A noise checks, UI controls and timing traces.
F1, both F2 variants and F3 saved 140–273 ms across the two systems.
The largest slowdown in median paired useful latency was 4.34% for G4 on
Linux, within the 5% limit. The largest full task increase was 2.90% for
N3 on Linux. Three Linux cases merit monitoring. B4 lost all 20 useful
latency comparisons in G4 (+4.34%), G6 (+4.09%) and N3 (+3.94%).
These cases retain conservative waiting behavior. Linux C2 had two
timing clusters. The median paired change was +0.38% even though the
separate medians were 191 and 260 ms. No pair was dropped, retried or
substituted.

## Why G3-reverse could fail

The [previous comparison](../2026-12-27-action-readiness-p1/validation.md#incomplete-observation-in-the-repeat)
lost one result after a fill. The browser closed two overlapping GETs.
The original log lacks the failing command, so the exact cause of that
attempt remains unconfirmed. An ordinary repeat on the old binary also
completed all 20 pairs.

We reproduced the same class of failure by interrupting a UI poll after
a WebSocket write buffered its command and before the first flush.
The [repair](../../../src/browser.rs#L1533) sends and flushes that
optional command together on the nonblocking socket. An overdue reply to
a fully sent command can be discarded by ID. When a partial write stalls,
the client still stops on deadline. No input or network command is retried.

The [controlled experiment](diagnostic/README.md) exercised that boundary
at two offsets. B3 lost the observation in 8 of 8 triggered trials. B4
delivered the correct result in 8 of 8, with exactly one fill per attempt.
All 16 A controls completed without triggering a delay. These runs are
excluded from all performance figures.

## Reproduction and scope

- A is the previous wait strategy at `34b1315430dcac6f2e4060bf8ddf06321b2eb8b7`.
- B3 is the previously rejected accelerated build at `301881bb4b8a8c635380d696ec408fb9f0e4b43d`.
- The transport repair is `fde0ecc9e53815ecbe1466bc430c6386984bf5ec`.
  B4, `e8f4730b5d8fd1973a376066162240c5d2eda292`, enables the four
  readiness changes using the internal switch. This is the measured
  release candidate.
- The historical UI baseline is `76ae8a4d6da8b65c06a300ff598a91a335efe9a8`.

We used locked dependencies and Rust 1.100.0. The [Mac binaries](macos/builds.json)
ran on macOS 27.2.1 arm64 with Google Chrome 159.0.8154.113 and Node 26.15.1.
The optimized Mac builds completed with the previous LLVM symbol stripping
warning. The [Linux binaries](linux/builds.json) ran under Docker Desktop
on Ubuntu 24.04.4 arm64 with Chromium 151.0.7922.34 and Node 24.18.1.
The container used the non-root browser user, Chromium sandbox, Playwright
seccomp profile and no external network.

The release comparisons ran serially on the shared machine with one
sandboxed, headless browser and a fresh profile per attempt. The
[Mac](macos/frozen.json) and [Linux](linux/frozen.json) manifests fix
the executable and harness hashes, schedule and limits of eight provider
calls and six steps. Each of 20 rounds ran 17 cases in fixed order.
The two sides alternate AB and BA by round. All attempts count. The
dedicated 20-pair G3-reverse run on each OS uses the same executables in
smoke mode and stays outside the main sample.

The [acceptance procedure](../../verification.md#action-readiness-acceptance)
checks every pair for outcome, first useful result, HTTP requests,
`usage.calls`, decisions and text generation. It checks latency and task
time per case. No threshold, fixture, budget or production deadline was
changed for this comparison. A loopback adapter chose actions from real
MCP observations. There were no calls to an external model. This measures
the tested fixtures and scripted choices only.

## Regression checks

| Check | macOS | Linux |
| --- | ---: | ---: |
| Formatting, all-target check, Clippy with warnings denied, release version | Pass | Pass |
| Full Rust suite including ignored tests | 667/667 | 666/667 |
| MCP tests included above | 83/83 | 83/83 |
| P1 Node tests including six paired safety checks | 16/16 | 16/16 |
| Standard Node CI | 265/265 | 262/265, three platform skips |
| Overlap, fresh interval and independent read tests | 3/3 | 3/3 |
| Headed background tests under Xvfb | — | 2/2 |

The [test inventory](checks.json) lists required cases observed in both
runs. The safety pairs cover a blocked origin and hidden input, a failed
text request, three remaining-call budgets and an explicit page check.
Independent code review checked the input and Fetch send paths, route
session matching, cancellation guards, late replies, stalled writes and
the unchanged re-observation and model budgets.

**Linux suite exception.** The existing link test
`navigation_reveal_rechecks_the_link_and_requires_a_new_click_decision`
still offered an offscreen link beside a non-BMP letter. The same failure
[reproduced on A](../2026-12-27-action-readiness-p1/validation.md)
before this repair. It remains visible in the suite totals. This change
does not modify link recognition or relax its assertion. The three Linux
Node skips cover foreign platform payload selection, a corrupted executable
and a symlinked platform directory.

Run the following from the repository root to verify the recorded
comparisons, controlled failures, checksums and timing evidence offline.

```bash
node docs/benchmarks/2026-12-27-g3-reverse/verify.mjs
```

The command checks the archived measurements and test inventory. It does
not rerun the Rust suite. The [original rejection](../2026-12-27-action-readiness-p1/README.md)
has its own verifier and still returns a failure for that earlier build.
