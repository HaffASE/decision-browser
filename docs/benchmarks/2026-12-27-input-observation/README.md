# Input observation costs on Linux

**B6 reduced time to a useful result in 55 of 60 pairs against the
previous P1 build.** G4, G6 and N3 still take 3.0–4.3 ms longer than
the original pre-P1 build in the repeat of the 17-case schedule.
Both complete Linux schedules passed the original paired criteria.
The [first schedule](linux/concurrent/README.md) also had two additional
focused runs that missed the task time limit under concurrent host load.
The repeat kept the same binary hashes, cases, order and limits.

| Linux case | B4 → B6 saving | Paired change | Wins | Task change | HTTP | First useful |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| G4 | 8.95 ms | −2.65% | 17/20 | −1.72% | 40 → 40 | 20 → 20 |
| G6 | 9.19 ms | −2.70% | 19/20 | −1.61% | 40 → 40 | 20 → 20 |
| N3 | 10.24 ms | −3.00% | 19/20 | −0.95% | 40 → 40 | 20 → 20 |

The [direct comparison](linux/direct/summary.json) alternates B4 and B6
within each round. Each value above is a median of paired differences
or paired ratios. For a separate comparison, the table below shows
each build against the same original executable. The first two columns
come from different full runs, each with its own paired A measurements.
The last column is an independent [focused comparison](linux/targets/summary.json).

| Linux case | Previous full A → B4 | Repeat full A → B6 | Focused A → B6 |
| --- | ---: | ---: | ---: |
| G4 | +4.34% | +0.92% | +0.62% |
| G6 | +4.09% | +1.09% | +0.41% |
| N3 | +3.94% | +1.32% | +0.86% |

## What changed

[Phase measurements](phases.md) localized much of the cost to the
second live DOM scan. The isolated world now retains the observation
function on the resolver. Both calls still read the current document.
The last socket poll is bounded by the quiet interval so it can wake
on time. Completion still requires the next guarded read and a drained
queue. The three cases retain both 150 ms intervals and the original
document, visibility, origin, network and cancellation checks.

Independent review checked the two live scans, the isolated resolver,
the fail-closed path for an evaluation error, the network drain and the
absence of new provider calls. Tests cover an identically named page
function, a named form, a missing resolver, a failing observer and races
with document, network and DOM changes.

## Comparisons

- A is `34b1315430dcac6f2e4060bf8ddf06321b2eb8b7`, before P1.
- [B4](../2026-12-27-g3-reverse/README.md) is `e8f4730b5d8fd1973a376066162240c5d2eda292`.
- B6 is `1235dbf79610e39a2bafd5b1d4bf0d972efbd8ad`.
- The historical UI baseline is `76ae8a4d6da8b65c06a300ff598a91a335efe9a8`.

The [measurements](measurements.md) cover all 17 scenarios, paired
task times, tail latencies, controls and separate diagnostics. The
[acceptance procedure](../../verification.md#action-readiness-acceptance)
uses one fresh headless browser per attempt and a local adapter that
receives real MCP observations. No external models were called.
The fixture results apply to these scripted choices only.

The [Linux](linux/frozen.json) and [macOS](macos/frozen.json) manifests
pin 20 rounds, alternating AB and BA, eight allowed calls and six steps.
The two additional focused schedules use smoke mode with 20 pairs of
each of G4, G6 and N3. For comparisons with B4, a copy of the driver
changes only the baseline revision constant from A to B4. The archive
verifier reconstructs the driver digest and also enforces completeness,
first useful outcomes, task time, useful latency and tail limits for
those pairs. It requires an improvement in each Linux case against B4.

The release builds use Rust 1.100.0 and locked dependencies. The
[Linux executables](linux/builds.json) ran on Ubuntu 24.04.4 arm64
under Docker Desktop with Chromium 151.0.7922.34, Node 24.18.1,
a non-root browser user, a sandbox, the Playwright seccomp profile and
no external network. The [Mac executables](macos/builds.json) use
macOS 27.2.1 arm64, Chrome 159.0.8154.113 and Node 26.15.1. The release
build emitted the same LLVM symbol stripping warning as before.

## Results and limits

The repeat on Linux and the Mac run each passed the 17-case comparison,
both focused schedules, the G3-reverse control and both UI comparisons.
The first Linux run also passed the two UI comparisons. The historical
UI target applies only to the historical baseline. The comparison with
A uses the paired 5% browser and task limits.

| 17-case schedule, A → B6 | Linux | macOS |
| --- | ---: | ---: |
| Completed tasks | 340 → 340 | 340 → 340 |
| Useful first results | 240 → 340 | 240 → 340 |
| Local HTTP requests and reported usage | 800 → 700 | 800 → 700 |
| Decisions | 780 → 680 | 780 → 680 |
| Text generation | 20 → 20 | 20 → 20 |
| Pairs with any increase in calls | 0 | 0 |
| G3-reverse paired useful time | −16.77% | −17.37% |

B6 matched the previous B4 call counts for every case and round in
each full schedule. The verifier compares usage, HTTP requests,
decisions and text separately. The B4 comparison uses archived counts
for the full schedule. Its timings come only from the fresh direct
pairs. An independent recount checked the two Linux schedules, the
additional tests under load, the Mac comparisons and the UI controls.

Three focused measurements under load exceeded the task time limit.
[The first diagnostic](linux/loaded/README.md) recorded G4 at +8.60%.
[The next series](linux/concurrent/README.md) recorded G4 at +6.44%
and N3 at +7.40%. Most of each difference was already visible before
the first action. No individual pairs were replaced or merged across
runs. The data does not establish predictable task time under heavy
contention.

## Test results

| Check | Linux | macOS |
| --- | ---: | ---: |
| Formatting, all-target check, Clippy with warnings denied, version | Pass | Pass |
| Rust including ignored tests | 668/669 | 669/669 |
| MCP included above | 83/83 | 83/83 |
| P1 Node including six safety comparisons | 16/16 | 16/16 |
| Standard Node CI | 262 passed, 3 platform skips | 265/265 |
| Separate timing tests, final run | 3/3 | 3/3 |
| Headed background checks under Xvfb | 2/2 | — |

**Known Linux failure.** The link test
`navigation_reveal_rechecks_the_link_and_requires_a_new_click_decision`
still offered `Widget.map()` beside a non-BMP letter. The same test
[failed on the original baseline](../2026-12-27-action-readiness-p1/validation.md).
The link logic and assertion are unchanged.

**Earlier test runs.** Under heavy host load the first Mac suite passed
663/669. All six failures passed on a separate rerun. We stopped one
attempt when a shared Cargo cache selected the diagnostic test library.
The final full suite used a fresh target directory. Its 520 library test
names exactly matched the initial uninstrumented inventory. The
[check list](checks.json) retains the six names and the full suite totals.

On Linux the first extra timing check missed quiet credit for select.
Three complete reruns under load passed 3/3, 2/3 and 3/3. The middle
run reported a JavaScript exception while observing a pending GET.
The [final timing block](linux/timings.txt) and
[nine separate traces](linux/trace.json) passed. The cause of the
intermittent exception remains unconfirmed.

From the repository root, repeat the offline checks with

```bash
node docs/benchmarks/2026-12-27-input-observation/verify.mjs
```

This checks the archived journals, fingerprints and test inventory.
It also confirms the three reported task time misses and checks the
fresh comparisons independently. It does not run browsers or Rust tests.
