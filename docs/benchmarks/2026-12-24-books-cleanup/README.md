# Books · Chrome shutdown · 24 December 2026

Decision Browser took **2.2% less time than jev-ultrafast** after startup
in this repeat, winning 8 of 12 matched pairs. Both tools reached the book
on all 12 attempts with three model calls each. DB's median time from
the final response to the MCP result fell from **259 to 172.5 ms**.
The corresponding jev-ultrafast median stayed at **5 ms**.

## Live comparison

| Books | [Previous repeat](../2026-12-24-books/README.md) | This repeat |
| --- | ---: | ---: |
| DB median excluding startup | 4,932 ms | 5,012 ms |
| jev-ultrafast median excluding startup | 4,658 ms | 5,128 ms |
| Median paired time difference | +199 ms | −116 ms |
| Median paired ratio minus one | +4.2% | −2.2% |
| DB finished sooner | 3/12 | 8/12 |

The change in relative position came partly from a larger lead before
the first request. Comparing the same model and round across repeats,
DB's elapsed time **increased** by a paired median of 210.5 ms, while
jev-ultrafast's increased by 485.5 ms. DB's interval after the final
model response decreased by a paired median of 88 ms. The live runs
cannot attribute that entire difference to a change in polling frequency.

| Median paired difference, DB minus jev-ultrafast | Previous | This repeat |
| --- | ---: | ---: |
| Before first model request | −37.5 ms | −208.5 ms |
| Model requests | −86 ms | −0.5 ms |
| Between requests | +68 ms | +21.5 ms |
| After final response | +254 ms | +162.5 ms |

Each phase has its own median, so the rows need not add up to the
overall median. By model DB took 1.7% less time with Jev, 2.9% less
with Luna and 9.7% more with Gemini. Each has only four pairs.
The sample retains a 13.222 s jev-ultrafast run with Jev in round two.
Omitting any one pair leaves a median DB lead of 1.9% to 2.5%.

Median host load before attempts was 18.25, up from 13.34 in the
previous sample. During the three preliminary loopback checks under
heavy contention, the browser wait reached its two-second grace
period each time. The live runner waited for lower load before the
first attempt and paused 70 seconds after attempt ten. Pauses between
attempts are outside the measured times.

## Where time went

After the last model response, Decision Browser (DB) checks the decision,
closes Chrome, waits for its child process and process group, and removes
the temporary profile. The timer stops when MCP returns the result.
The jev-ultrafast wrapper returns while Chrome is still alive and performs
teardown outside that interval. A shorter interval for the wrapper is
expected even when both tools reach the same page.

Six [instrumented runs](diagnostic.csv) of the previous code on loopback
took a median 173 ms from the final mock response to the MCP result.
These are per-stage medians. They exclude some transport and response
handling and need not add up to the median total.

| Stage | Median |
| --- | ---: |
| Last decision received through final checks | 2.76 ms |
| CDP request to close Chrome | 0.22 ms |
| Waiting for the owned child to exit and reaping it | 113.67 ms |
| Checking the remaining process group | 0.09 ms |
| Removing the profile | 37.65 ms |
| Dropping the owner and page | 0.11 ms |

The process wait includes Chrome's own shutdown work. The parent could
sleep up to 25 ms between observations of the child. For the first 250 ms
it now requests 4 ms sleeps, then returns to 25 ms to bound wakeups on a
slow exit. This trades more short wakeups for earlier detection.

The [owner](../../../src/browser.rs) also records successful cleanup.
Previously its destructor attempted to remove the same directory again.
A regression test reproduced deletion of an unrelated file created at
the old profile path after successful cleanup. The destructor now retries
only when cleanup has yet to succeed.

## Isolation at the reply

Each task still uses its own process group, private profile and fresh
browser context. The existing two-second grace, group identity check before
forced termination, second two-second wait and four-second Unix group
check are unchanged. The group must be gone or have only confirmed
zombies before profile removal. A cleanup error still reaches the caller.
The existing-browser path never uses this shutdown sequence.

An independent loopback check ran two consecutive tasks through one
MCP server for each release binary. The harness recorded the actual
Chrome PID, process group and profile and placed a marker inside it.
During the last local decision it checked the title and URL through CDP.
At each response, before closing MCP stdin or running harness cleanup,
the PID, group, profile and marker were absent. The server was still
running, an unrelated marker survived, profiles differed and the next
task received no cookie from the first.

## Measurement protocol

The [previous Books protocol](../2026-12-24-books/README.md#protocol)
applies, including Chrome 159.0.8154.113 on macOS arm64, a fresh signed-out
session per attempt, 1280 × 813 viewport, 45-second deadline and six-call
limit. The 24 attempts preserve the exact order, models, goals, positions
and four rounds from the previous Books comparison. Success requires a
normal terminal result and independently observed target URL and title.
For each pair we divide DB time by jev-ultrafast time after subtracting
each tool's own startup. We report the median ratio minus one.

The measured code was [42915b0](https://github.com/HaffASE/decision-browser/commit/42915b02bcf6db60c3e874449bb6c0d84a0dc47d).
The release binary's SHA-256 was
`a28921d0a78fb88201e5b229396cfb2cc104d3abe1e95d3b4a1ed2364319613e`.
Local comparisons used the saved release binary from
[a0c63d8](https://github.com/HaffASE/decision-browser/commit/a0c63d8a123135bd66c1d4d2ac6d738f618d4b28).

## Local comparisons

In [40 alternating pairs](wait.csv) a helper compiled with the two
revisions of `wait_for_owned_child` launched a child that slept for
`60 + (53 × pair number) mod 120` ms, then wrote a timestamp immediately
before returning. We measured from that marker until the parent observed
exit. This includes the child's final work and scheduling. It isolates
the process wait from Chrome, network and profile removal.

| Marker to return | Previous | This build |
| --- | ---: | ---: |
| Median | 15.28 ms | 3.08 ms |

The paired median fell by **11.30 ms** and 39 of 40 pairs were faster.
This is the clearest estimate of the polling change on short exits.

We also alternated the two release binaries on the [same local
three-page fixture](../2026-12-24-books/README.md#controlled-check).
Both GETs waited 210 ms. Each of the three local decisions waited
250 ms. The harness checked each URL, the last page's text and the
independent browser observation.

All [20 browser runs](local.csv) succeeded. One-minute host load sampled
at the end of each run ranged from 14.56 to 103.16. Four runs per build
spent over two seconds after the final response. That interval was shorter
in six of ten pairs, by a paired median of 28 ms. Its separate medians
were 827.5 ms for the previous binary and 1,003.5 ms for this one.
Total elapsed time increased by a paired median of 521.5 ms. The wide
variation in browser launch and shutdown makes this control inconclusive
for end-to-end speed. All observations are retained.

## Cost and verification

The proxy settled all 72 requests with HTTP 200, usage data and no retries.
Using the [same rates](../2026-12-23-ultrafast/README.md#cost-and-budget),
this repeat cost **$0.010379931** in API equivalent. At twice the nominal
Jev rate the total was **$0.011864547**. Including pending reservations,
the peak was $0.045721147 against a $0.10 cap for this repeat. Gemini
reported 0.029510400 of separate Go allowance and zero balance charge.
All local checks used mock decisions or subprocesses without model calls.

| Campaign | API equivalent | Conservative |
| --- | ---: | ---: |
| [216 attempts](../2026-12-24-latency/README.md) | $0.138443302 | $0.157057114 |
| [First Books repeat](../2026-12-24-books/README.md) | $0.010379931 | $0.011864547 |
| These 24 attempts | $0.010379931 | $0.011864547 |
| **264 attempts** | **$0.159203164** | **$0.180786208 of $1** |

Run the following from the repository root with Node.js 20 or later.

```sh
node docs/benchmarks/2026-12-24-books-cleanup/verify.mjs
```

The [verifier](verify.mjs) checks hashes, [attempts](attempts.csv),
[model requests](calls.csv), the original order and positions, reported
success, phases, local measurements, rates and the combined limit.
The saved tables cannot replay live browser isolation, confirm page
contents or independently verify provider invoices.
