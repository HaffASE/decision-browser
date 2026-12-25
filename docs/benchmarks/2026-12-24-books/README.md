# Books navigation · 24 December 2026

Decision Browser (DB) took **4.2% longer than jev-ultrafast** after
startup, down from **12.4%**. Each tool finished 12/12 attempts with
three model calls per attempt. The largest remaining difference was
the time from the last model response to the terminal result.

A [subsequent 12-pair repeat](../2026-12-24-books-cleanup/README.md)
measures the changes to Chrome shutdown and profile cleanup.

## Live comparison

For each model and round, subtract each tool's own startup, divide DB
time by jev-ultrafast time and take the median ratio minus one. We use
the same 12 pairs in both samples. The previous results remain intact.

| Books only | Previous build | Updated build |
| --- | ---: | ---: |
| DB median after startup | 5,088.5 ms | 4,932 ms |
| jev-ultrafast median after startup | 4,591.5 ms | 4,658 ms |
| Median paired difference | +561 ms | +199 ms |
| Median paired ratio minus one | +12.4% | +4.2% |
| Pairs where DB finished sooner | 2/12 | 3/12 |

The individual phase medians below show DB time minus jev-ultrafast
time in each pair. They need not sum to the median total difference.

| Phase | Previous | Repeat |
| --- | ---: | ---: |
| Before first model request | +68.5 ms | −37.5 ms |
| Model requests | −51.5 ms | −86 ms |
| Between requests | +328.5 ms | +68 ms |
| After final response | +150.5 ms | +254 ms |

Across the two samples, DB's own time between calls fell by a paired
median of 236 ms. Its time after the last reply rose by 89.5 ms.
The observed lead or lag also varied by model. DB took 0.1% less time
with Jev, 3.4% more with Luna and 13.7% more with Gemini. There were
only four pairs per model. We kept every attempt, including an 8.249 s
Gemini run in which DB took 4.807 s to reach the first request.

Site timing, provider latency and machine load varied. The median
one-minute host load sampled before Books attempts rose from 9.83 to
13.34. These data support a smaller observed gap on this task. They
cannot attribute every change in elapsed time to the patch.

## Why the two clicks cost more

The task goes from the home page to Travel and then to *It's Only the
Himalayas*. In the [216-attempt comparison](../2026-12-24-latency/README.md)
both tools finished every Books attempt and made 36 model calls each.
Decision Browser (DB) spent a median **328.5 ms more between calls**
and **150.5 ms more after the last response** on paired attempts.

A diagnostic build with event timestamps and local model replies exposed
a repeated delay on the live site. Each link loaded a new document. Chrome
reported DOMContentLoaded 24 ms after the document transfer finished on
both clicks. The network wait ended another **126 ms** and **128 ms**
later. These are two observations from one trace. The 400 ms rendering
allowance for same-document changes did not apply.

DB checks the final page, closes its own Chrome process and removes its
profile before returning. The comparative wrapper returns the result from
jev-ultrafast with a browser still alive. The last interval includes all
these in-call operations. It cannot isolate the cost of closing Chrome.

## What changed

For a witnessed native link, DB can start the next model request while the
last part of the 150 ms wait runs. It requires an ordinary direct GET,
an HTTP 200 response, the expected main-frame URL and loader, a finished
transfer, DOMContentLoaded and an empty event queue. A write announcement,
redirect, aborted document or history change rules out this shortcut.
There are no host or book names in the runtime logic.

The first prototype let a quick model finish on a temporary “Loading”
message. The revised code waits out the original interval and reads
the full observation again **before using the answer**. If the page has
changed, DB charges the call, discards the decision and uses its one
stale-choice retry. It waits before taking the first snapshot when the
retry is spent or only one call remains. This can cost an extra decision
on changing pages. The [Chrome regressions](../../../tests/t15_mcp/mod.rs)
cover a delayed text change, a two-call limit and a changed link target.

## Protocol

The follow-up used the [same Books task](../2026-12-20-navigation/tasks.json),
three models and four rounds. We filtered the previous order to DB and
jev-ultrafast, retaining the original position labels. The other sites and
jev-ra were outside this follow-up. The original [versions, scoring,
adapters and rates](../2026-12-23-ultrafast/README.md#what-ran) apply.
Each attempt used a fresh signed-out Chrome 159.0.8154.113 on macOS arm64,
a 1280 × 813 viewport and a 45-second deadline with at most six steps and
six model requests. The terminal status, URL and title measure navigation.

The measured DB executable was built in release mode from
[`a0c63d8`](https://github.com/HaffASE/decision-browser/commit/a0c63d8a123135bd66c1d4d2ac6d738f618d4b28).
Its SHA-256 was
`5aaae69282df5404dd834a03005faadbf4ef9ec213b34c7db7610c55bfbc2027`.
The comparison build for the local check was the saved executable from
[`2c42613`](https://github.com/HaffASE/decision-browser/commit/2c426135ee4060b15d465e248d53e86c20b1e219).

## Controlled check

We alternated the two DB builds over [eight pairs](local.csv) on a loopback
three-page fixture. Both clicked links returned a 200 response after a
fixed 210 ms delay. The local decision endpoint waited 250 ms per request,
selected the offered Travel and book links, then chose DONE. The endpoint
checked each URL and the final text. An independent Chrome watcher checked
the title and final URL. All 16 attempts finished with three local decisions.

| Interval | Previous median | Updated median | Paired change |
| --- | ---: | ---: | ---: |
| Between calls, excluding mock response time | 839.5 ms | 516 ms | −285 ms |
| Total after startup | 2,923.5 ms | 2,728.5 ms | −403 ms |

The gaps were shorter in seven of eight pairs. The local fixture exercises
the wait independently of provider and site latency. Chrome launch and
cleanup still varied. The paired change is the median of individual
differences, so it can differ from the difference between the two medians.

## Budget and offline verification

All 72 live requests returned HTTP 200 with usage. The proxy settled every
reservation without retries. At comparison rates the repeat used
**$0.010379931** in API equivalent. Counting Jev at twice its nominal
rate gives **$0.011864547** against a $0.10 follow-up limit. The largest
total including outstanding reservations was $0.045721147. The 216 earlier
attempts plus these 24 used **$0.168921661 of $1** at the conservative
rate. Gemini reported 0.029510400 of separate Go allowance and zero
balance charge. The local decisions made no paid requests.

Run the following from the repository root with Node.js 20 or newer.

```sh
node docs/benchmarks/2026-12-24-books/verify.mjs
```

The [verifier](verify.mjs) checks hashes, the original schedule subset,
[attempts](attempts.csv), [calls](calls.csv), recorded success flags,
time intervals, local results, token prices and both cost limits. The
saved data cannot independently replay live page observations or verify
provider invoices.
