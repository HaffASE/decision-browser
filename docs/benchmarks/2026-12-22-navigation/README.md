# Navigation and scenario benchmark · 22 December 2026

[Results](#navigation-results) · [Method](#method) · [Scenarios](#scenarios) ·
[Earlier build](#comparison-with-the-earlier-build) · [Recalculate](#recalculate)

This snapshot measures [`c96c563` in PR #42](https://github.com/HaffASE/decision-browser/commit/c96c563064b037b96a897b266f9db1ba104b6a4c),
an optimized macOS arm64 build reporting version **0.4.0**. Its executable
SHA-256 is `a839b0361f5b63d6a34790b4d2dab24005b6758eca6d84720979fcdd01a558c8`.
The results predate later documentation, review fixes and release packaging.
They describe this measured build and should be cited with its commit.

## Navigation results

Each row includes 24 attempts on six public sites. Cost and the unpaired
median duration include failures. A finish requires the target URL and title
plus a normal terminal status.

| Tool and model | Pages reached | Normal finishes | Median time, s | Calls | API-equivalent cost |
| --- | ---: | ---: | ---: | ---: | ---: |
| Decision Browser · Jev 1.16 | 23 | 23/24 | 7.382 | 61 | $0.003024903 |
| jev-ra · Jev 1.16 | 21 | 20/24 | 9.566 | 67 | $0.006005832 |
| Decision Browser · GPT-6 Luna | 23 | 23/24 | 6.261 | 63 | $0.010511000 |
| jev-ra · GPT-6 Luna | 24 | 7/24 | 8.389 | 106 | $0.025788820 |
| Decision Browser · Gemini Decision 2 | 24 | 24/24 | 5.632 | 71 | $0.014240900 |
| jev-ra · Gemini Decision 2 | 20 | 20/24 | 6.197 | 66 | $0.019899300 |
| Standalone GPT-6.1 Terra Medium · Playwright | 24 | 21/24 | 8.356 | 61 | $0.077820800 |

Decision Browser completed **70/72**, jev-ra **47/72**. The two DB failures
were initial network settlement on MDN with Jev and changed target semantics
on W3C with Luna, reported as `action_outcome_unknown`. Terra reached GitHub
in all four rounds but timed out in three before returning a normal finish.

For timing comparisons, pair the same model, task and round, retain only
attempts where both tools finished, then take the median of the individual
DB / jev-ra duration ratios. A negative delta below means less time for DB.
It is distinct from dividing the two row medians above. Cost compares the
sums of all 24 attempts per tool, including failures.

| Model | Shared finishes | Time delta | Delta excluding MCP startup | Cost delta |
| --- | ---: | ---: | ---: | ---: |
| Jev 1.16 | 20 | −22.0% | −7.2% | −49.6% |
| GPT-6 Luna | 6 | −12.4% | −0.2% | −59.2% |
| Gemini Decision 2 | 20 | −15.0% | −7.4% | −28.4% |
| All three | 46 | −15.8% | −6.5% | −46.3% |

Luna's six common finishes cover only Books and W3C. Treat its timing as a
tie with narrow coverage. At equal model-call counts, DB was **1.4% slower**
excluding MCP startup on 27 pairs, and **3.2% slower** on 14 Jev pairs.
Across all 46 shared finishes DB made 112 model calls, jev-ra 132. The
aggregate advantage thus includes differences in the number of decisions.
DB remained slower on Books without MCP startup on all three models.

Against standalone Terra, DB with Jev was 0.8% slower on 20 common finishes,
DB with Luna 20.0% faster on 20, and DB with Gemini 27.1% faster on 21.
These comparisons include tool startup and use the same 24 Terra attempts
once for each model comparison. Terra's protocol and later start differ
from the paired MCP runs.

## Method

The navigation goals were Python Tutorial, Rust ownership, Books to Scrape,
MDN Array.map, GitHub Hello World and W3C accessibility. The
[goal definitions](../2026-12-20-navigation/tasks.json) give the start URL,
target URL and required title phrase. Each goal ran four times with fresh
browser profiles and a 1280 × 813 viewport. Each attempt allowed 45 seconds,
six steps and six model calls. DB and jev-ra alternated which ran first.
A pair used the same provider and model — TypeSafe for Jev 1.16, OpenAI for
GPT-6 Luna and OpenCode Go for Gemini Decision 2.

The comparator was jev-ra 0.2.8 with browser-harness 0.1.16. Standalone Terra
used GPT-6.1 Terra, medium reasoning, the default Responses API tier and
Playwright 1.64.1. Chrome was 159.0.8154.113 on macOS arm64.
The page oracle checked the URL without the fragment and a title phrase.
Normal status was `completed_unverified` or `verified` for DB and `done`
for jev-ra and Terra. This checks navigation, without grading page comprehension.

DB time includes MCP startup and `browser_run`. jev-ra time includes MCP
startup, `browser_open` and `browser_run`. DB closes Chrome inside its call,
while jev-ra returns with its browser session open. The startup-excluded
column subtracts each attempt's own `startup_s`. It still includes a new
browser, page loading, decisions and finalization. Terra time starts before
Playwright launches and stops at the terminal decision or error. External
page checks and subsequent browser cleanup are outside navigation timing.

`gaps_s` sums time from the end of one model response to the next request.
It includes browser actions, network settlement and observation. jev-ra can
start speculative requests while a page settles. API wall time uses the
union of call intervals so overlap is counted once. Detailed call intervals
are in [calls.csv](calls.csv).

System load varied during the run and other Chrome processes were active.
The [15-second load samples](host-load.csv) recorded median one-minute load
of 25.72 during the observed part of Jev, 16.42 during Luna and 12.23 during
Gemini on an eight-logical-CPU machine. Jev sampling starts after its 13th
matched attempt. A pause separated the legacy control from matched testing.
Alternating nearby attempts helps, but four repeats cannot isolate code
changes from machine load, network, live sites or model variation.

## Scenarios

[The 21 scenario definitions](../../../fixtures/cases.json) include forms,
delayed controls and multi-step tasks. Each DB model ran all 21 with no
test confirmation client, then seven again with scripted confirmation.
The seven are hotel, autocomplete, calendar, consent, delayed_menu,
below_fold and article. The predetermined comparison takes those seven
from the confirmation run and the other 14 from the plain run.

DB passed **63/63** in this combined selection, with all three models
passing `below_fold`. All 21 plain stops for missing confirmation remain
in the full inventory. Corrected Terra passed **21/21** scenarios. DB used
`start_task`, task-scoped admission, artifact checks and server completion.
Terra controlled Playwright directly. Scenario timing includes validation
and cleanup and uses 1280 × 720 for Terra. With one attempt per case and
different procedures, these scenario times are descriptive.

The complete [366-attempt CSV](attempts.csv) contains 144 matched navigation
attempts, 48 legacy-window controls, 63 plain scenarios, 21 scripted-confirmation
scenarios and two 45-attempt Terra runs. The original Terra reference filter
accepted `e2`-style IDs. The corrected version also accepted frame prefixes
such as `f1e2`, checked against the snapshot. The main tables use `corrected`.
The `original` control finished 12/24 navigation and 15/21 scenario attempts.
Both controls remain in the budget and are excluded from primary comparisons.

## Comparison with the earlier build

[previous-navigation.csv](previous-navigation.csv) preserves the 144 matched
navigation rows from the **local, unpublished 1.0.0** build `abc2732` after
PR #41. It used the same Chrome patch, models, goals, rounds and comparator.
That build finished 72/72 DB navigation attempts and 48/72 jev-ra attempts.

On the 70 tasks DB finished in both builds, total inter-request gaps fell
from **93.378 to 74.271 seconds**, a 20.5% reduction. Median individual gaps
fell from **713.5 to 575.5 ms**, or 714 to 576 ms rounded to whole milliseconds.
These are 126 earlier intervals and 124 current intervals on the same 70
successful tasks. The number of intervals differs because the builds made
different numbers of calls. [previous-calls.csv](previous-calls.csv) preserves
the earlier DB call numbers and timings for exactly these tasks. Together
with [calls.csv](calls.csv), it lets [verify.mjs](verify.mjs) check the task
coverage, call order, individual gaps, per-task totals and both medians.
Books accounted for 8.660 seconds of the reduction,
GitHub 4.383 seconds and MDN 3.921 seconds. Nevertheless, DB's full elapsed
time rose 10.6% on those tasks and jev-ra's rose 31.7% on its 47 common
finishes. Host load and time before the first request increased.

Holding successes fixed across both tools and both builds, DB's time delta
excluding MCP startup changed from +5.1% to −7.2% on Jev's 20 pairs, from
+4.4% to −0.2% on Luna's six, and from −3.5% to −7.4% on Gemini's 20.
The earlier Luna estimate of +7.1% used eight pairs. These are observations
from live runs, insufficient to attribute every difference to a code change.

## Cost and budget

The whole campaign made **1,235 model calls** for **$0.624888428** using the
same rates as previous runs. Doubling the Jev rate gives **$0.644856236**
against the $1 cap. The earlier full campaign cost $0.626950227.

Rates in dollars per million tokens were Jev input 0.021, Luna input 0.10,
cache read 0.01 and cache write 0.125, Gemini input 0.10, and Terra input
1.00, cache read 0.05, cache write 1.25 and output 5.00. Separately priced
cache tokens are excluded from ordinary input. Jev used 0.042 for the
conservative cap. Gemini uses the returned Go `list_cost`, with zero balance
`cost`. These are usage-based API equivalents, without a second charge for
the subscription or reconciliation against a bank statement. No paid
attempt was retried.

## Recalculate

Run from the repository root with Node.js 20 or newer. The script needs
no dependencies and makes no browser, provider or network calls.

```sh
node docs/benchmarks/2026-12-22-navigation/verify.mjs
```

The verifier checks
file hashes, inventory, call attribution, token sums, prices, timing unions,
paired ratios and the historical gap totals. It recalculates the values
from saved CSV. The files omit page content, raw model output and credentials.
They support arithmetic checks, without independently repeating the live
page oracle or proving provider charges.
