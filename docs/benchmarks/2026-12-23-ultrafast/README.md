# Three browser agents on six websites · 23 December 2026

[Results](#results) · [Sites](#where-runs-stopped) · [Speed](#paired-times) ·
[Host load](#host-load) · [Costs](#cost-and-budget) · [Method](#what-ran) ·
[Recalculate](#recalculate)

Decision Browser (DB) finished **70/72** attempts. The original jev-ultrafast
agent finished **58/72**, and jev-ra finished **48/72**. MDN accounts for
11 of the 12 extra finishes DB recorded over jev-ultrafast. On the other
five sites DB finished 59/60 and jev-ultrafast 58/60.

DB's estimated model costs were about half those of either alternative. Its speed relative
to jev-ultrafast depended on whether we counted tool startup and which rounds
we included.

## Results

Each model ran four rounds of six tasks per library. **Reached** requires
the expected URL and title. **Finished** also requires the agent to stop
normally. Time and cost include failures. Both timing columns show medians,
and total time already includes startup.

| Tool and model | Reached | Finished | Median (s) | Startup (s) | Calls | API equivalent |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Decision Browser · Jev 1.16 | 23 | 23/24 | 6.184 | 0.021 | 63 | $0.003191223 |
| jev-ra · Jev 1.16 | 21 | 20/24 | 6.746 | 0.648 | 68 | $0.006095565 |
| jev-ultrafast · Jev 1.16 | 23 | 20/24 | 6.171 | 0.402 | 76 | $0.008400777 |
| Decision Browser · GPT-6 Luna | 23 | 23/24 | 6.788 | 0.020 | 61 | $0.010242100 |
| jev-ra · GPT-6 Luna | 24 | 8/24 | 8.252 | 0.706 | 106 | $0.026789000 |
| jev-ultrafast · GPT-6 Luna | 19 | 19/24 | 6.844 | 0.418 | 77 | $0.017023325 |
| Decision Browser · Gemini Decision 2 | 24 | 24/24 | 6.895 | 0.020 | 74 | $0.015011300 |
| jev-ra · Gemini Decision 2 | 20 | 20/24 | 7.325 | 0.676 | 68 | $0.020303300 |
| jev-ultrafast · Gemini Decision 2 | 23 | 19/24 | 7.587 | 0.388 | 88 | $0.028431200 |
| Decision Browser · all models | 70 | 70/72 | 6.753 | 0.020 | 198 | $0.028444623 |
| jev-ra · all models | 65 | 48/72 | 7.520 | 0.681 | 242 | $0.053187865 |
| jev-ultrafast · all models | 65 | 58/72 | 6.890 | 0.397 | 241 | $0.053855302 |

## Where runs stopped

Each cell gives **normal finishes out of 12 attempts**. The number in
parentheses counts all visits to the target, including runs that failed
after reaching it.

| Site | Decision Browser | jev-ra | jev-ultrafast |
| --- | ---: | ---: | ---: |
| Python | 12 (12) | 8 (12) | 11 (12) |
| Rust | 12 (12) | 8 (12) | 12 (12) |
| Books | 11 (11) | 12 (12) | 11 (11) |
| MDN | 11 (11) | 0 (5) | 0 (6) |
| GitHub | 12 (12) | 8 (12) | 12 (12) |
| W3C | 12 (12) | 12 (12) | 12 (12) |

- **MDN.** DB finished 11 times. Its other attempt timed out during initial
  navigation. For jev-ultrafast, the proxy blocked a seventh model call
  ten times. Six of those runs had reached the target. Two more runs hit
  an IPC timeout. For jev-ra, six runs requested a value, five reached
  the target but ran out of steps, and one timed out before its first call.
- **Python, Rust and GitHub.** On Luna, jev-ra reached the target in all
  12 attempts on these sites, then escalated with `invalid_decision`.
  On one Gemini run, jev-ultrafast reached the Python tutorial but returned
  `StalePage`. Its other 11 Python attempts finished normally.
- **Books and W3C.** On Books with Luna, DB and jev-ultrafast each timed
  out once before a model request. All three tools finished every W3C run.

## Paired times

For each pair, match the model, site and round. Keep only runs where both
tools finished. Divide the first tool's duration by the second's for each
pair, take the median of those ratios and subtract one. A negative value
means the first tool took less time. Repeat after subtracting each run's
own startup time. The cost column compares **all** attempts with the same
model, including failures.

| Comparison | Model | Pairs | Time | Without startup | Cost |
| --- | --- | ---: | ---: | ---: | ---: |
| DB / jev-ultrafast | Jev 1.16 | 20 | −0.5% | +4.3% | −62.0% |
| DB / jev-ultrafast | GPT-6 Luna | 19 | +1.6% | +7.3% | −39.8% |
| DB / jev-ultrafast | Gemini Decision 2 | 19 | −6.6% | 0.0% | −47.2% |
| DB / jev-ultrafast | All models | 58 | −2.1% | +3.8% | −47.2% |
| DB / jev-ra | Jev 1.16 | 20 | −9.5% | +2.0% | −47.6% |
| DB / jev-ra | GPT-6 Luna | 7 | −8.6% | +3.8% | −61.8% |
| DB / jev-ra | Gemini Decision 2 | 20 | −8.2% | +1.1% | −26.1% |
| DB / jev-ra | All models | 47 | −8.7% | +1.2% | −46.5% |
| jev-ultrafast / jev-ra | Jev 1.16 | 20 | −9.8% | −7.7% | +37.8% |
| jev-ultrafast / jev-ra | GPT-6 Luna | 7 | −13.8% | −13.1% | −36.5% |
| jev-ultrafast / jev-ra | Gemini Decision 2 | 19 | −2.4% | +1.1% | +40.0% |
| jev-ultrafast / jev-ra | All models | 46 | −9.6% | −4.5% | +1.3% |

No MDN attempt qualified for paired timing. The seven Luna pairs with
jev-ra cover only Books and W3C. The rows use different subsets, so a
three-way comparison is also useful. **All three finished the same 46
tasks**. On those tasks, DB took a median 6.354 s and made 113 calls,
jev-ultrafast took 6.527 s and made 145 calls, and jev-ra took 7.073 s
and made 140 calls.

## Host load

During round two, the one-minute system load peaked at 186.26 in the
samples taken before each attempt. We paused for 3 min 50 s after attempt
80, between jev-ra and jev-ultrafast on MDN with Gemini. The pause is
outside the measured durations. The `start_offset_s` and `load_1m` columns
in [attempts.csv](attempts.csv) show the timing and load.

Five attempts stopped before their first model request or viewport reading.
Both DB errors were Chrome DevTools timeouts during initial navigation.
The corresponding jev-ultrafast errors were IPC timeouts. The fifth was
a jev-ra timeout. We kept these in the main results and did two checks.

1. Excluding both affected groups (Books with Luna and MDN with Jev in
   round two) also removes one successful jev-ra attempt. That leaves
   **70/70** finishes for DB, **58/70** for jev-ultrafast and **47/70** for jev-ra.
2. Excluding the entire second round, DB's paired time relative to jev-ultrafast
   changes from **−2.1%** on 58 pairs to **+0.9%** on 44. Without startup
   it changes from +3.8% to +7.4%. Against jev-ra the total time difference
   changes from −8.7% on 47 pairs to −8.6% on 36.

These checks show why we treat the end-to-end times for DB and jev-ultrafast
as close. The timing data alone cannot establish what caused a timeout.

## Cost and budget

All **681** provider requests returned HTTP 200 with usage data. We counted
**$0.135487790** against a $1 budget at the comparison rates, or
**$0.153175355** with the conservative Jev rate of $0.042 per million input
tokens. No attempt was rerun. The proxy declined ten extra requests locally
at the six-call limit. They appear as `call_limit` in the attempts table.

DB made 198 requests with 404,497 input tokens. The totals were 241 requests
with 905,139 tokens for jev-ultrafast and 242 with 783,212 for jev-ra.
On the 46 tasks all three finished, the estimated costs were $0.013298515
for DB, $0.029500565 for jev-ultrafast and $0.027220635 for jev-ra.

Gemini accounted for $0.063745800 at list price. Its OpenCode Go receipts
reported 0.382474800 in allowance use and zero balance charge. Adding the
allowance to the list price would count the same requests twice.

## What ran

- **Decision Browser** used the local, unpublished 1.0.0 build `5ab1703` after
  [PR #43](https://github.com/HaffASE/decision-browser/pull/43). The macOS
  arm64 executable had SHA-256
  `91bc937f245fa16f5068c9040851d2d6c4e36c66674a15a65be30857e4490114`.
  We started the MCP server with `--admission task_scope` and called
  `browser_run` once with the goal and starting URL.
- **jev-ra 0.2.8** ran through its MCP server with browser-harness 0.1.16.
  We called `browser_open` followed by `browser_run`.
- **[jev-ultrafast 0.1.0](https://github.com/browser-use/jev-ultrafast/tree/86e0096bf086cc327dccfc365e6cf06af38ac7e6)**
  is the original Browser Use × TypeSafe experiment. We ran its
  `Agent.run()` loop with browser-harness 0.1.13.1 from the upstream lockfile.
  A small standard I/O wrapper launched Chrome and set the viewport, action
  budget and model transport. It left element selection and actions to the
  library. The results apply to this checkout and wrapper. Browser Use Cloud
  and the current Browser Use package were outside this test.

### Tasks and scoring

Each library attempted the [same six goals](../2026-12-20-navigation/tasks.json)
four times per model. Each group of three ran back to back, with the same
goal, model and round. We used all six orders 12 times each. On each model,
each library went first, second and third eight times apiece.

Every attempt started a new process and a fresh, signed-out profile in
headless Chrome 159.0.8154.113 on macOS arm64. The viewport was 1280 × 813.
The task budget was 45 seconds after initialization, up to six steps and
six provider requests. The local proxy blocked additional requests.
No task supplied field values. We kept the optional text generation
helper off to avoid introducing a fourth model.

- **Reached** means the last observed URL matched the target after dropping
  its fragment and the title contained the expected phrase, ignoring case
  and decoding HTML entities. An independent Chrome observer sampled the
  page about every 90 ms and checked again after the tool returned when
  possible. A page can close before that last check.
- **Finished** also requires `completed_unverified` or `verified` from
  Decision Browser, or `done` from the other two. An escalation, timeout
  or error still counts against completion even if the page matched.
  The checks measure navigation. They do not grade reading comprehension,
  intermediate clicks or the correctness of a written answer.

### Timing and providers

The clock starts before tool startup and stops at the terminal response,
error or deadline. Startup includes MCP initialization for Decision Browser
and jev-ra, and interpreter startup, imports and a handshake for jev-ultrafast.
Subtracting `startup_s` still leaves a fresh browser launch, navigation,
model requests and any cleanup inside the tool call. Decision Browser
closes its browser inside the call. The other two return with a live session.
The final external check and subsequent cleanup are outside the timer.

The [request log](calls.csv) reports request start times relative to the end
of startup. In [attempts.csv](attempts.csv), `api_s` counts overlapping
request intervals once, clipped to the task window. `gaps_s` sums the time
between those intervals. It includes browser actions and waiting for the page.
With live sites, variable provider latency and four rounds, small differences
cannot establish a speed advantage on other workloads.

A local proxy sent each tool's own state and questions to the same provider
within each group. Jev used TypeSafe `jev-1.16.0`, Luna used OpenAI
`gpt-6-luna` and Gemini used OpenCode Go `gemini-decision-2`. The proxy
translated Luna's Decisions format. For Luna and Gemini it filled in a
conditional target with a single possible value, leaving the choice of
operation to the model. It forwarded refusals unchanged. A refusal on an
unused target need not stop a run. These are adapted integrations.

The estimates use the [22 December rates](../2026-12-22-navigation/README.md#cost-and-budget)
in dollars per million input tokens. Jev costs $0.021, Luna $0.10 for
uncached input, $0.01 for cache reads and $0.125 for writes. Gemini's
returned list cost corresponds to $0.10. We count cache tokens once and
record output tokens without an additional output charge under these rates.
OpenCode Go allowance use is shown separately. Actual billing depends on the
account and subscription.

## Recalculate

From the repository root, use Node.js 20 or later.

```sh
node docs/benchmarks/2026-12-23-ultrafast/verify.mjs
```

The verifier checks [file hashes](SHA256SUMS), coverage, order, page-match
flags, statuses, call times, token totals and prices. It recomputes the
medians and comparisons offline. The CSV files omit credentials, page content
and raw model responses. They let you check the arithmetic without contacting
providers. They cannot independently reconstruct the observed pages or
verify account charges.

[22 December results with standalone Terra](../2026-12-22-navigation/README.md) ·
[November comparison on different tasks](../2026-11-03-browser-providers/report.md) ·
[Project README](../../../README.md#benchmarks)
