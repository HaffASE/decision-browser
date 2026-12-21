# Public navigation and MCP checks, 20 December 2026

[Attempt data](attempts.csv) · [Final page observations](observations.csv) · [Public goals and checks](tasks.json) · [MCP cases](../../../fixtures/cases.json)

The measured source is [`25c270b`](https://github.com/HaffASE/decision-browser/commit/25c270bb0c6d3850c97251cbdc2a814138cb8f13).
The optimized macOS arm64 executable had SHA-256
`a23bef36561c5f11104f12d422fe79f1cb5f4736497bb93b2c2d5ac4a7dd4463`.
Results cover 276 attempts on this build. The comparison used jev-ra 0.2.8
with browser-harness 0.1.16, Chrome 159.0.8154.110 and separate temporary
profiles. Results from exploratory builds are excluded.

## Offline reproduction

Run the following command from the repository root with Node.js 18 or later.
It needs no packages, browser, credentials or network access.

```sh
node docs/benchmarks/2026-12-20-navigation/check.mjs
```

The checker joins 192 navigation attempts to the last sampled public URLs,
titles and execution-error flags by series, model, task, repetition and tool.
It recomputes page reach, normal finishes, paired timings, request totals
and token costs. The output reports `nano` in billionths of a US dollar.

The browser runs, binary identity, provider responses, token counts and
timing intervals are historical measurements. The checker uses the exported
observations. For the 84 MCP attempts it checks counts and status consistency.
The raw traces, metering proxy, provider receipts and fixture artifacts are
outside this export, so the offline check cannot repeat those audits.

## Six public goals

Each of three models ran six goals four times with each tool, for 144
`matched` attempts. Each pair shared its model, provider and a measured
1280 × 813 viewport. The tools ran sequentially. Decision Browser went
first when the sum of the zero-based task and repetition indices was even.
Each attempt allowed 45 seconds, six steps and six model requests, including
prefetches. Every request with a response reported the expected model.

The checker saw the last sampled page URL and title before the tool
returned. It ignored the fragment, required an exact URL and looked for the
expected phrase in the HTML-decoded title without regard to case. The goal
and start URL were given to the tools. The expected URL and title fragment
were reserved for the checker. A normal finish additionally requires
`completed_unverified` or `verified` for Decision Browser and `done` for
jev-ra. Reading comprehension and external side effects were outside
the check.

Each count shows Decision Browser / jev-ra out of 12 per tool.

| Goal | Page reached | Normal finish |
| --- | ---: | ---: |
| Python Tutorial | 12 / 12 | 12 / 8 |
| Rust ownership | 12 / 12 | 12 / 8 |
| Books to Scrape | 12 / 12 | 12 / 12 |
| MDN Array.map | 11 / 4 | 10 / 0 |
| GitHub Hello World | 12 / 12 | 12 / 8 |
| W3C accessibility | 12 / 12 | 12 / 12 |

On MDN, Jev 1.16 stopped before input on its fourth attempt with Decision
Browser. Gemini Decision 2 reached the syntax section on its fourth attempt
and used all six steps without a finish decision. On Luna, jev-ra reached
all 24 pages, but 12 attempts returned `invalid_decision` and four hit the
step limit. These failures explain why the timing sample changes when a
normal finish is required.

## Timing and cost

Group the `matched` rows by model, task and repetition. Keep pairs where
both `page_reached` fields are 1, divide `db` seconds by `ra` seconds in
each pair, then take the median. Repeat using `normal_finish` to assess
sensitivity to the success criterion. The ratio of separate medians can
give a different result.

| Model | Both reached | Median ratio | Both finished | Median ratio |
| --- | ---: | ---: | ---: | ---: |
| Jev 1.16 | 20 | 1.094 | 20 | 1.094 |
| Luna | 24 | 0.959 | 8 | 1.093 |
| Gemini Decision 2 | 20 | 0.922 | 20 | 0.922 |
| All | 64 | 0.985 | 48 | 1.051 |

Time starts before `browser_run` for Decision Browser or `browser_open`
followed by `browser_run` for jev-ra. It ends at the tool response.
Decision Browser closes Chrome within the call. jev-ra keeps its session
open. External cleanup is excluded. Adding `startup_seconds` includes MCP
initialization and gives a 0.900 median ratio over the 64 successful page
pairs. The `before`, `api`, `gaps` and `after` columns split time into
the period before the first model request, the union of model request
intervals, time between requests and time after the final reply.

On Jev 1.16, Decision Browser spent 23.375 s more between requests across
20 successful pairs, including 12.046 s on Books. Its model calls took
0.290 s less in total. These intervals include page loads, observation
and client work. The sample is small and network conditions vary.

Each tool used a metering proxy. For Luna it translated the state, options
and predicates to the OpenAI Decisions format. For Luna and Gemini the
adapter assigned probability 1 to the sole conditional target when there
was just one. The model still selected the action. Refusals were preserved.

The matched attempts used 200 model requests for Decision Browser and
243 for jev-ra. Their respective API equivalents were $0.028164572 and
$0.054495612. Rates per million input tokens were $0.021 during the
[Jev 1.16 promotion](https://help.typesafe.ai/articles/5187202169-how-much-does-jev-cost),
$0.10 for [Luna](https://developers.openai.com/api/docs/guides/decisions)
with $0.01 for cache reads and $0.125 for writes, and $0.10 for
[Gemini Decision 2](https://blog.google/innovation-and-ai/models-and-research/gemini-models/gemini-decision-2/)
using [OpenCode Go](https://opencode.ai/docs/console/go/) list cost. The
estimates use reported tokens and include failed attempts. Subscription
usage and invoices are separate.

The 48 `legacy` attempts kept the earlier jev-ra viewport of 900 × 700
and the default Decision Browser window. With Jev 1.16, Decision Browser
reached and finished 24/24, jev-ra 16/24. The median ratio was 1.020 on 16
pairs. The main comparison excludes this series.

## MCP verification

The `matrix` rows cover one first attempt at each of 21 cases per model
through `start_task` with `task_scope`. The local harness set the choice
limit to 255 for the metering proxy. Verification required the expected
terminal state and independent fixture evidence or the public URL check.
The audit checked artifacts and clean server exits. Of 63 attempts, 42
verified and 20 required a confirmation channel the client did not offer.

The 21 `assisted` attempts separately provided scripted responses to
action forms on seven scenarios per model. Twenty verified. In both
series Gemini Decision 2 returned `unable` on `below_fold` before a step
form appeared. No human took part in this check.

The total API equivalent across this build's 276 attempts was $0.104954929.
