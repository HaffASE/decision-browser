# MDN section links · 24 December 2026

## What happened on the third click

In the [previous Luna round two](../2026-12-24-mdn-network/README.md),
the independent observer saw `map()` at 4.527 s. The third model call
started at 4.717 s. Chrome acknowledged a click and the observer saw
`join()` at 5.542 s. Network settlement timed out at about 8.32 s.
The last settled observation still showed `map()`. The navigation
preceded the timeout. The timeout did not trigger another click.

The benchmark kept neither the selected label nor per-request network
events. We cannot recover the model's intent or identify the exact
request blocking that click. In a separate live Chrome probe, the menu
on `map()` offered both the section links and a sidebar link to `join()`.
The old captions dropped URL fragments, so Syntax, Description and
Examples all displayed the same path as the current page. Selecting
`join()` explicitly in scripted probes reproduced the detour. None of
20 diagnostic sessions reproduced the settlement timeout. These probes
used local responses and do not count toward model results.

## Change

The action menu now labels a link such as **Click "Syntax" on this page
(fragment link)** when only the fragment changes. The neighboring
`join()` link keeps its distinct destination path. The comparison
includes the origin and query. Captions omit query and fragment values.
The full destination remains bound to the original control and approval.
All choices remain available. There are no site or model rules.

Timeout evidence now includes a fixed label for the blocking state, such
as a pending document, body bytes or a guard command. It contains no
request IDs, headers or URLs. Network waits, isolation, success checks
and the requirement for a model decision to stop are unchanged.

## Matched repeat

All four Luna attempts ended on `map()`. None of the four observer
traces showed `join()`. DB recorded zero settlement timeouts. **DB
finished 10/12, down from 11/12**. These four rounds per model cannot
establish that caption changes eliminated the intermittent timeout.

| Tool | Target at end | Finished | Model calls |
| --- | ---: | ---: | ---: |
| DB | 12/12 | 10/12 | 57 |
| jev-ultrafast | 7/12 | 0/12 | 72 |
| jev-ra | 4/12 | 0/12 | 44 |

| DB model | Previous calls by round | Repeat calls by round | Repeat finishes |
| --- | --- | --- | ---: |
| Jev | 5, 6, 5, 6 | 6, 6, 5, 4 | 4/4 |
| Luna | 4, 3, 5, 5 | 4, 3, 4, 4 | 2/4 |
| Gemini | 6, 5, 6, 5 | 5, 5, 5, 6 | 4/4 |

In Luna rounds two and four the third proposed action required a human
grant. The headless client had no supported confirmation channel. Both
runs stopped with `no_supported_human_grant_channel` before dispatching
the click. Neither counts as a normal finish. The stored data does not
identify the control. Completion requires both the target URL and title
and a normal stop. No pairs qualified for a timing comparison.

## Reproduction and budget

The [measured commit](https://github.com/HaffASE/decision-browser/commit/3a34e3d120aada7456f4ec1ee30942581a5df87c)
produced release SHA-256
`8c0404f635b8beeafcbed7905d71507d57be7526637aec747ed3e3dac5c46f83`.
All 36 attempts ran once with the [same schedule](../2026-12-24-mdn-network/README.md#reproduction-and-cost),
goal, versions, adapters, six calls, six steps and 45-second deadline.
Host load caused pauses between attempts.

The 173 requests cost $0.038449441 in API equivalent or $0.043980337
at the conservative Jev rate. Separate Go allowance was 0.097921200.
Through 588 attempts, API equivalent totals $0.423205698. Conservative
spend is **$0.480903366 of $1**.

Check [attempts](attempts.csv), [calls](calls.csv), hashes, order,
results and cost offline with Node.js 20 or newer. This check cannot
replay the Chrome observer or recover model choices.

```sh
node docs/benchmarks/2026-12-24-mdn-luna/verify.mjs
```
