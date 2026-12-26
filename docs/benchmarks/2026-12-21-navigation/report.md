# Decision Browser, jev-ra and standalone Terra on 21 December 2026

[Latest comparison](../../../README.md#benchmarks) · [All 366 attempts](attempts.csv) ·
[Six navigation goals](../2026-12-20-navigation/tasks.json) ·
[21 scenario definitions](../../../fixtures/cases.json)

The measured Decision Browser build was [`a40bb25` from PR #41](https://github.com/HaffASE/decision-browser/pull/41/commits/a40bb250ff9959f57d3639b4da51b7dd1acd22e5).
Its macOS arm64 executable had SHA-256
`6b7e6b8d0b36e962f294c0b94ffb660449796deadc96f5b559829edbebcb1341`.
These measurements predate the review fixes to scroll handling, scripted
navigation and model hints. The other tools were jev-ra 0.2.8 with browser-harness 0.1.16 and a standalone
Playwright 1.64.1 agent with GPT-6.1 Terra, medium reasoning and the Standard
Responses API tier. All three used Chrome 159.0.8154.110 on the same machine.

## Public navigation

Filter [the CSV](attempts.csv) to `suite=navigation` and protocols `matched`
and `corrected`. Each tool and model combination ran four repetitions per
goal in fresh profiles at 1280 × 813, with limits of 45 seconds, six steps
and six model calls. Decision Browser and jev-ra alternated which ran first
in each pair. They shared a provider and model within each pair. Terra ran
later with its own Playwright tools and accessibility snapshots. Differences
in live sites, network conditions, caching and tools can all affect timing.

The page check matched the URL without its fragment and a phrase in the
title. A finish also required `completed_unverified` or `verified` for Decision
Browser and `done` for jev-ra or Terra. The test measures navigation. It does
not grade how well the agent understood the page.

Each cell gives **pages reached / normal finishes**. Decision Browser and
jev-ra each had 12 attempts per site across three models. Terra had four.

| Goal | Decision Browser | jev-ra | Terra |
| --- | ---: | ---: | ---: |
| Python Tutorial | 12 / 12 | 12 / 8 | 4 / 4 |
| Rust ownership | 12 / 12 | 12 / 8 | 4 / 4 |
| Books to Scrape | 12 / 12 | 12 / 12 | 4 / 4 |
| MDN Array.map | 12 / 12 | 4 / 0 | 4 / 4 |
| GitHub Hello World | 12 / 12 | 12 / 8 | 4 / 1 |
| W3C accessibility | 11 / 11 | 12 / 12 | 4 / 4 |
| **Total** | **71 / 71** | **64 / 48** | **24 / 21** |

On W3C, Decision Browser reported `action_outcome_unknown` with
`target_semantics_changed` on the fourth Gemini attempt. With Luna, jev-ra
reached all 24 pages but returned 12 invalid decisions and hit four step
limits. On GitHub, Terra timed out in all three attempts that selected
`click → click`. The one that selected `click → wait → done` finished.
The final URL and title matched in all four attempts.

## Timing

The README uses the median of `seconds` over all 24 attempts per row.
For Decision Browser this includes MCP startup and `browser_run`. For
jev-ra it includes MCP startup, `browser_open` and `browser_run`. Decision
Browser closes Chrome inside the call. jev-ra leaves its session open.
Terra's clock starts before Playwright and stops at the agent's terminal
decision or error. External checks and subsequent cleanup are excluded.

To compare the two MCP tools, pair `matched` rows by model, task and round.
Keep the 47 pairs with `success=1` on both sides. Divide Decision Browser
time by jev-ra time in each pair and take the median. This gives **0.9423**.
Subtract each tool's own `startup_s` before dividing to get **1.0035**.

Terra and Decision Browser with Jev 1.16 both finished 21 matching task
and round combinations. The median Terra / Decision Browser time ratio
was **1.394**. Across those attempts, Terra made fewer requests but spent
more time waiting for responses. API time includes network traffic.

| Tool | Calls | API time | Time between calls | Total time |
| --- | ---: | ---: | ---: | ---: |
| Decision Browser with Jev 1.16 | 65 | 28.162 s | 28.895 s | 146.550 s |
| Playwright with Terra Medium | 55 | 114.709 s | 25.840 s | 204.070 s |

Total time also includes startup, initial page loading and work after the
last model response. The gap column sums elapsed time between consecutive
requests, including browser actions, page loads and observation.

## Scenario checks

Filter to `suite=scenarios`. For each Decision Browser model, `plain` records
one `start_task` attempt per case under `task_scope`. Fourteen passed. Seven
stopped with `no_supported_human_grant_channel`. The `scripted` rows are
separate attempts on those seven cases using a test confirmation client.
All seven passed on each model. The README uses the 14 successful plain
rows plus the seven scripted rows per model for verification, time and cost.
The blocked attempts remain in the CSV. No human approvals were measured.

Terra's `corrected` series performed all 21 cases directly at 1280 × 720
without MCP confirmation. The local cases checked the page and server
events. Google Products used the destination URL. The MCP harness also
checked artifacts and server shutdown. Terra's scenario times include
page checks and browser cleanup, with server events checked separately.
These protocols have different overhead. There was one run per case in
each protocol, so individual case times are illustrative.

For `below_fold`, Gemini Decision 2 scrolled twice, found the button and
requested confirmation. With the test client it verified the result in
3.840 s. Terra chose `scroll → click → done` and passed in 6.434 s.

## Standalone Terra runs

The [archived runner](https://github.com/HaffASE/decision-browser/blob/d367eb2c46da3c808d8629ef3ccb16cb52d135cc/docs/benchmarks/2026-11-03-terra-medium/agent.py)
accepted element IDs such as `e2`. After navigation, Playwright also emitted
`f1e2` and `f2e2`. Each resolved to one element in a local check. The
corrected filter accepts an optional frame prefix and still requires the
exact ID in the current snapshot. Both series ran in full.

| Protocol | Navigation finished | Scenarios verified | Calls | Total USD |
| --- | ---: | ---: | ---: | ---: |
| `original` | 12/24 | 15/21 | 127 | 0.252497 |
| `corrected` | 21/24 | 21/21 | 193 | 0.302409 |

All 14 attempts that previously stopped with `unoffered_ref` passed in
the second series. The two runs had different cache usage. The earlier
[Chrome 158 Standard and Fast comparison](https://github.com/HaffASE/decision-browser/blob/4298aed976a34547ba93a67b17b848fa494b18fc/README.md#standalone-gpt-61-terra)
used a different prepared runner and three repetitions per scenario.

## Costs and coverage

Sum `usd` for each selected group before rounding. These API equivalents
use the observed token counts and rates recorded for this benchmark.
They exclude subscription fees and are independent of invoice totals.

| Model | Input USD per million | Cache read | Cache write | Output |
| --- | ---: | ---: | ---: | ---: |
| Jev 1.16, promotional rate | 0.021 | — | — | — |
| GPT-6 Luna | 0.10 | 0.01 | 0.125 | — |
| Gemini Decision 2, OpenCode list cost | 0.10 | — | — | — |
| GPT-6.1 Terra | 1.00 | 0.05 | 1.25 | 5.00 |

For a separate cache rate, subtract `cache_read` and `cache_write` from
`input_tokens` before pricing ordinary input. Only Terra has a separate
output charge. The corrected Terra navigation run read 334,075 of 392,870
input tokens from cache. Its estimated cost was $0.095276, compared with
$0.399870 if all input had been priced at the ordinary rate.

The 276 MCP attempts comprise 144 matched and 48 older-window (`legacy`)
navigation attempts, 63 plain cases and 21 scripted cases. The README
excludes the older-window comparison. The two Terra runs add 90 attempts.
The full CSV includes all 1,244 model calls as per-attempt counts and
$0.655761 in estimated cost, including the excluded attempts.
