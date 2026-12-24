# Navigation after MCP startup · 24 December 2026

Decision Browser (DB) took **14.0% less time than jev-ultrafast** and
**15.1% less than jev-ra** on shared finishes. DB reached all 72 target
pages and finished 71 attempts. In round one on MDN, Gemini used six
calls and DB returned `limit_exceeded` despite matching the URL and title.

| Tool | Reached | Finished | Calls | Median time after startup, all attempts |
| --- | ---: | ---: | ---: | ---: |
| Decision Browser | 72/72 | 71/72 | 208 | 4,715.5 ms |
| jev-ultrafast | 68/72 | 60/72 | 262 | 5,399 ms |
| jev-ra | 59/72 | 40/72 | 244 | 5,529.5 ms |

## Paired timing

Subtract each attempt's own startup from elapsed time. Match the same
site, model and round, keeping a pair only if both tools finished.
The percentage is the median of DB time divided by peer time, minus one.
Negative numbers mean DB took less time. The millisecond differences
are medians of paired subtractions. The table above includes failures
and describes a different population.

| Peer | Pairs | DB sooner | DB time | Paired difference | Equal call counts only |
| --- | ---: | ---: | ---: | ---: | ---: |
| jev-ultrafast | 60 | 51 | −14.0% | −729 ms | −10.8% (30) |
| jev-ra | 40 | 34 | −15.1% | −752.5 ms | −13.1% (24) |

The [previous full repeat](../2026-12-24-latency/README.md) had the
same shared groups. DB took 9.6% less time than jev-ultrafast and 15.6%
less than jev-ra then. On Books, DB went from 12.4% longer than
jev-ultrafast in that full repeat to 4.8% shorter here. The intervening
[link](../2026-12-24-books/README.md) and [shutdown](../2026-12-24-books-cleanup/README.md)
studies each ran only the two tools on Books. Site and provider timing
and host load varied, so changes across samples cannot isolate code effects.

| Group | DB finished | jev-ultrafast finished | jev-ra finished | DB vs jev-ultrafast (pairs) | DB vs jev-ra (pairs) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Jev | 24/24 | 20/24 | 20/24 | −8.9% (20) | −15.6% (20) |
| Luna | 24/24 | 20/24 | 0/24 | −14.6% (20) | — |
| Gemini | 23/24 | 20/24 | 20/24 | −23.4% (20) | −15.1% (20) |
| Python | 12/12 | 12/12 | 8/12 | −13.2% (12) | −26.4% (8) |
| Rust | 12/12 | 12/12 | 8/12 | −23.1% (12) | −19.6% (8) |
| Books | 12/12 | 12/12 | 8/12 | −4.8% (12) | −8.1% (8) |
| MDN | 11/12 | 0/12 | 0/12 | — | — |
| GitHub | 12/12 | 12/12 | 8/12 | −8.3% (12) | −14.7% (8) |
| W3C | 12/12 | 12/12 | 8/12 | −24.6% (12) | −15.2% (8) |

The three model rows and six site rows group the same attempts in two
ways. A dash means no shared finish. The tools have different cleanup
policies. DB closes its isolated browser and removes its profile before
replying. The jev-ultrafast wrapper returns with Chrome still running.

## Method and cost

The measured release build came from [e30704d](https://github.com/HaffASE/decision-browser/commit/e30704d4df122e3a985840deb35d109d9fbe62bd).
Its SHA-256 was
`a28921d0a78fb88201e5b229396cfb2cc104d3abe1e95d3b4a1ed2364319613e`.
We retained the [original tasks, adapters and scoring](../2026-12-23-ultrafast/README.md#what-ran),
including jev-ra 0.2.8, jev-ultrafast at 86e0096, Chrome 159.0.8154.113,
a 1280 × 813 viewport, four rounds and the original order. Each attempt
had 45 seconds, six steps and six provider calls. Success required both
the observed target URL and title and a normal terminal status. All
attempts count toward cost and completion rates.

The runner paused for host load before the first attempt and after
attempts 119, 125, 147, 203 and 212. Pauses are outside attempt times.
One-minute load sampled before attempts had median 14.37 and peak 31.18.

The proxy settled 714 requests for **$0.141913422** in API equivalent,
or **$0.160850214** with Jev charged at twice its nominal rate.
The [first 264 attempts](../2026-12-24-books-cleanup/README.md#cost-and-verification)
and these 216 total **$0.301116586** in API equivalent and **$0.341636422**
against the shared **$1** conservative limit. This repeat also recorded
0.383375400 of separate Go allowance.

Run the [offline verifier](verify.mjs) with Node.js 20 or newer.

```sh
node docs/benchmarks/2026-12-24-final216/verify.mjs
```

It checks hashes, the order and positions of [all attempts](attempts.csv),
[call records](calls.csv), recorded outcomes, timing, prices and the
shared budget. Saved data cannot independently replay browser observations
or confirm provider invoices.
