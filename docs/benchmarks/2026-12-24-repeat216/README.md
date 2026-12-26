# Navigation after MCP startup · 24 December 2026

Decision Browser (DB) finished **72/72** attempts on the
[measured commit](https://github.com/HaffASE/decision-browser/commit/1c9d06474c6def205349e5e4fd2995cec9604f73).
On shared finishes it took **10.2% less time than jev-ultrafast** and
**12.7% less than jev-ra** after removing each attempt's MCP startup.

| Tool | Reached | Finished | Calls | Median after startup, all attempts | API equivalent |
| --- | ---: | ---: | ---: | ---: | ---: |
| DB | 72/72 | 72/72 | 208 | 4,807.5 ms | $0.027174128 |
| jev-ultrafast | 68/72 | 59/72 | 267 | 5,131.5 ms | $0.058862568 |
| jev-ra | 60/72 | 44/72 | 236 | 5,362.5 ms | $0.049722689 |

Reaching the target requires a matching final URL and page title.
Finishing also requires a normal stop. DB returned
`completed_unverified` in all 72 attempts. The observer checks navigation,
not whether a model understood a page. All attempts count toward cost
and completion. The medians above include early exits and failures.

## Reading the README charts

The [overview](../../../README.md#benchmarks) uses all 72 attempts per tool
for finishes, calls and estimated cost. The time chart uses a common subset
so a fast failure cannot lower a tool's median. Group [attempts.csv](attempts.csv)
by `task`, `model` and `round`. Keep a group only when all three tools have
`success=1`. That leaves 43 groups, with 11 for Rust and eight each for
Python, GitHub, Books and W3C. No MDN run qualifies. The median of
`seconds - startup_s` in this subset is **4.681 s** for DB, **5.079 s** for
jev-ultrafast and **5.158 s** for jev-ra. The pairwise comparisons below
use more runs and a different statistic.

The [task chart](../../../README.md#which-tasks-were-harder) shows the
[six goals](../2026-12-20-navigation/tasks.json) in groups of 12 attempts
per tool. Rows are Jev 1.16, GPT-6 Luna and Gemini Decision 2, in that order.
Columns are rounds 1–4. Across all tools, 175 attempts finished, 25 reached
the target without finishing and 16 missed it. Call counts describe the work
observed in this run. The tasks have no predefined difficulty ratings.

## Paired timing

For each attempt, subtract `startup_s` from `seconds`. Pair DB with each
peer by site, model and round only when both finished. The percentage
is 100 times the median of the paired DB-to-peer time ratios minus 100.
The millisecond column shows the median of paired differences.
Negative values mean DB took less time.

| Peer | Pairs | DB sooner | DB time | Difference | Equal call counts only |
| --- | ---: | ---: | ---: | ---: | ---: |
| jev-ultrafast | 59 | 46 | −10.2% | −527 ms | −4.6% (24) |
| jev-ra | 44 | 37 | −12.7% | −599 ms | −9.7% (30) |

| Group | DB finished | jev-ultrafast finished | jev-ra finished | DB vs jev-ultrafast (pairs) | DB vs jev-ra (pairs) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Jev | 24/24 | 20/24 | 20/24 | −13.2% (20) | −10.9% (20) |
| Luna | 24/24 | 19/24 | 4/24 | −9.8% (19) | −11.6% (4) |
| Gemini | 24/24 | 20/24 | 20/24 | −8.5% (20) | −13.6% (20) |
| Python | 12/12 | 12/12 | 8/12 | −13.6% (12) | −21.0% (8) |
| Rust | 12/12 | 11/12 | 12/12 | −13.2% (11) | −6.9% (12) |
| Books | 12/12 | 12/12 | 8/12 | −1.0% (12) | −12.4% (8) |
| MDN | 12/12 | 0/12 | 0/12 | — | — |
| GitHub | 12/12 | 12/12 | 8/12 | −7.5% (12) | −9.5% (8) |
| W3C | 12/12 | 12/12 | 8/12 | −28.3% (12) | −27.9% (8) |

The model and site rows group the same attempts in two ways. On Books,
DB and jev-ultrafast each won six pairs. The median difference was
46.5 ms in DB's favor. On MDN, jev-ultrafast hit the call limit 12
times. Its other failure was a Rust `StalePage` after reaching the target.
Across all sites jev-ra recorded 16 invalid decisions, eight missing
values and four step limits. Neither peer finished MDN, so no MDN
speed comparison is possible.

## Comparison with the previous full run

DB went from [71 to 72 finishes](../2026-12-24-final216/README.md),
including 12/12 on MDN after the [confirmation menu change](../2026-12-24-mdn-grant/README.md).
On groups that both tools finished in both series, DB's time advantage
fell from 13.9% to 10.2% against jev-ultrafast (59 groups) and from
15.1% to 12.7% against jev-ra (40 groups). These observations cannot
isolate code effects from host load, site timing or provider latency.
DB closes its isolated browser and removes its profile before replying.
The jev-ultrafast wrapper replies while Chrome is still running.

## Method and cost

The release SHA-256 was
`ab814cbaa5741c6ff885f907d998f9f955c3be3b9669ebe8ce206a8fff38498d`.
We used the [original tasks, adapters and scoring](../2026-12-23-ultrafast/README.md#what-ran)
with Chrome 159.0.8154.113, a 1280 × 813 viewport, jev-ultrafast at
86e0096 and jev-ra 0.2.8. Each of the 216 scheduled attempts ran once
in the same order with 45 seconds, six steps and six model calls.
The runner paused between attempts for host load after attempts 121,
125, 137, 148 and 199. These pauses are outside the timings. One-minute
load at attempt start had a median of 11.75 and peaked at 31.91.

All 711 requests settled. This series cost **$0.135759385** in API
equivalent or **$0.155322250** at twice the nominal Jev rate. Separate
Go allowance usage was 0.372047400. Including the [prior 624 attempts](../2026-12-24-mdn-grant/README.md#reproduction-and-budget),
the 840 attempts total **$0.597649545** in API equivalent and
**$0.679556895 of $1** under conservative accounting, leaving $0.320443105.

Run the [offline verifier](verify.mjs) with Node.js 20 or newer.

```sh
node docs/benchmarks/2026-12-24-repeat216/verify.mjs
```

It checks hashes, the order of [attempts](attempts.csv), [calls](calls.csv),
outcomes, prices and cumulative budget, then prints the three-way medians
and the paired results.
It cannot replay browser observations or verify provider invoices.
