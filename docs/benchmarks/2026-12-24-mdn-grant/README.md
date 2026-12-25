# MDN with a client that cannot present confirmations · 24 December 2026

## Why Luna stopped

In [rounds two and four](../2026-12-24-mdn-luna/README.md), the observer
saw the right URL and title. Both attempts stopped with
`no_supported_human_grant_channel` before dispatching click three.
The client advertised no MCP form support. The menu still offered
controls whose effects the browser could not determine from the target.
Such clicks require separate confirmation even after the user has
granted the site scope. The model had no indication that confirmation
was unavailable.

The original records do not identify the buttons or Luna's reasoning.
In an isolated Chrome probe on live MDN, a scripted choice of **Switch
color theme** on the third step reproduced the same refusal before
dispatch. This demonstrates the failure mechanism without attributing
that specific choice to Luna.

## Change and safety checks

For simple isolated tasks with task-scoped admission and no form
channel, the action menu omits clicks and editable fills that have
opaque effects. The rule uses the same test as proposal classification.
The browser still classifies the selected action independently, checks
the origin and applies the existing admission and dispatch checks.
No action receives automatic permission because the client lacks a form.
The menu keeps ordinary links, scrolling, native checkboxes and radio
buttons, and stop choices.

Two scripted Chrome probes on the release build confirmed that the
theme button was absent from the menu without form support and present
with form support. The Syntax link worked in both. These probes used
local responses. The matched series below used real models.

## Matched repeat

**Decision Browser (DB) finished 12/12, up from 10/12.** Luna finished
4/4, up from 2/4. The two previously blocked rounds each used five
model calls. No DB attempt hit a grant block, a network settlement
timeout or the call limit.

| Tool | Target at end | Finished | Model calls |
| --- | ---: | ---: | ---: |
| DB | 12/12 | 12/12 | 62 |
| jev-ultrafast | 8/12 | 0/12 | 72 |
| jev-ra | 4/12 | 0/12 | 36 |

| DB model | Previous calls by round | Repeat calls by round | Repeat finishes |
| --- | --- | --- | ---: |
| Jev | 6, 6, 5, 4 | 6, 5, 6, 6 | 4/4 |
| Luna | 4, 3, 4, 4 | 5, 5, 4, 5 | 4/4 |
| Gemini | 5, 5, 5, 6 | 5, 5, 5, 5 | 4/4 |

The observer saw `map#syntax` in every Luna round. The benchmark
requires a normal stop plus the expected URL (ignoring the fragment)
and title at the end. DB reported `completed_unverified`. The benchmark
does not check comprehension of the return behavior. Four rounds per
model provide limited evidence about repeatability. Neither peer
finished, so no successful pairs qualify for a speed comparison.

## Reproduction and budget

The [measured commit](https://github.com/HaffASE/decision-browser/commit/6c385e28ffd1153c6a3cab90473a93ae4b9fb9d0)
produced release SHA-256
`ab814cbaa5741c6ff885f907d998f9f955c3be3b9669ebe8ce206a8fff38498d`.
All 36 attempts ran once in the [previous order](../2026-12-24-mdn-luna/README.md#reproduction-and-budget)
with the same goal, versions, adapters, six calls, six steps and
45-second deadline. Browser timeouts are unchanged.

The 170 requests cost $0.038684462 in API equivalent or $0.043331279
at the conservative Jev rate. Separate Go allowance was 0.095304600.
Across 624 attempts the API equivalent is $0.461890160. Conservative
spend is **$0.524234645 of $1**, leaving $0.475765355.

Check the [attempts](attempts.csv), [calls](calls.csv), hashes, order,
results and cumulative cost offline with Node.js 20 or newer. The
check uses stored measurements and cannot replay browser observations
or reconstruct model choices.

```sh
node docs/benchmarks/2026-12-24-mdn-grant/verify.mjs
```
