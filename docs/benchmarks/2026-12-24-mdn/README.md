# MDN decision budget · 24 December 2026

The first Gemini round completed in six calls after the change. Decision
Browser (DB) had **zero call-limit failures** on MDN in the repeat.
Overall completion stayed at **11/12**. A different Gemini attempt
timed out while waiting for network activity to settle after a click.

| Tool | Reached | Finished | Calls |
| --- | ---: | ---: | ---: |
| DB | 12/12 | 11/12 | 61 |
| jev-ultrafast | 8/12 | 0/12 | 72 |
| jev-ra | 5/12 | 0/12 | 41 |

No pairs qualified for a speed comparison. Completion requires a normal
stop and an independently observed target URL and title. The benchmark
does not test whether the model understood the documentation.

| DB model | Previous calls by round | Repeat calls by round | Repeat finishes |
| --- | --- | --- | ---: |
| Jev | 6, 6, 6, 6 | 5, 6, 5, 6 | 4/4 |
| Luna | 5, 3, 5, 5 | 5, 5, 5, 5 | 4/4 |
| Gemini | 6, 6, 5, 5 | 6, 2, 5, 6 | 3/4 |

In round one Gemini took five steps again and completed on its sixth
call. The previous recovery marker was absent. In round two the browser
acknowledged the second click and the observer saw the target. Network
settlement timed out after two calls. DB reported `action_outcome_unknown`
and stopped. This early exit affects the total call count. The sample
cannot establish an overall reduction in the calls needed for success.

## Why reaching the page used up six calls

The [full comparison](../2026-12-24-final216/README.md) scored the final
URL without the fragment and checked the title. The goal also asked the
model to read the syntax and return behavior. Landing on the right URL
alone could not end the task.

In the first Gemini round the independent browser observer saw these
changes. Times are seconds since MCP initialization completed.

| Observation | Time | Provider activity |
| --- | ---: | --- |
| Array reference | 1.612 | Calls 1–3 began at 2.263, 3.485 and 4.072 |
| Array.prototype.map() | 4.961 | Calls 4 and 5 began at 4.962 and 6.036 |
| Syntax | 6.593 | Call 6 ran from 7.427 to 7.808 |
| Return value | 7.864 | No calls remained to inspect this view and choose DONE |

The run recorded five steps and one `recovery:observe_and_repropose`.
The proxy retained timing and usage, without the model's individual choices.
The evidence is consistent with a discarded early decision on the new
document. It cannot identify exactly which decision was retried.

## Change and regression

The [runner](../../../src/task_runner.rs) can overlap a model request with
the end of a direct navigation wait. If the page changes, the reply must
be discarded and its call still counts. Previously only the final request
was protected from this extra cost. With three or fewer calls left, the
runner now waits out the pending document interval before taking the
snapshot. This can add up to the remaining portion of the 150 ms window.
It leaves room for two actions and a completion decision when three calls
remain. Longer paths can still exhaust the budget.

A [local Chrome regression](../../../tests/t15_mcp/mod.rs) changes the
guide text 80 ms after loading. The old runner spent six calls on five
actions and a discarded decision, then stopped on the final page with
`limit_exceeded`. The updated runner saw the settled guide on call four
and the final content on call six. The model still had to choose DONE.
No URL, site or provider triggers automatic success.

## Reproduction and budget

The [measured commit](https://github.com/HaffASE/decision-browser/commit/dc3b67c44877dc523c892e96f5594b76339fda88)
produced a release binary with SHA-256
`0ddbb3b5dbc7934125e1aa9e9f7f84fe9267a42a717d2ffafcf3c8de34e074c8`.
The runner selected all 36 MDN entries from the [previous schedule](../2026-12-24-final216/README.md#method-and-cost)
in the same order and positions with the same goal, adapters, versions,
45-second deadline, six steps and six calls. Host load caused pauses
between attempts. All attempts counted once.

The proxy settled 174 requests. At the comparison rates this repeat cost
$0.041244075 in API equivalent or $0.046601280 at the conservative Jev
rate. The separate Go allowance was 0.097731600. Across 516 attempts
the API equivalent totals $0.342360661. The conservative total against
the shared $1 cap is **$0.388237702**.

Check the [attempts](attempts.csv), [calls](calls.csv), hashes, schedule,
success counts and cumulative cost with Node.js 20 or newer.

```sh
node docs/benchmarks/2026-12-24-mdn/verify.mjs
```

The offline checks use saved measurements. They cannot replay the browser
observer or reconstruct the original model choices.
