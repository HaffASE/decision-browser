# MDN network settlement · 24 December 2026

## Why the browser kept waiting

In the [previous Gemini round two](../2026-12-24-mdn/README.md), Chrome
acknowledged the click and an independent observer saw the expected URL
and title. DB still had to settle pending requests before presenting the
next observation. It stopped with `network_settlement_timeout`. The
original run did not log individual Chrome network events.

A separate diagnostic run on live MDN with scripted decisions reproduced
the same timeout after the second action. Only one request remained
pending. Times below are relative to interception of that request.

| Offset | Chrome event |
| ---: | --- |
| 0 ms | Fetch paused a POST Ping in the main frame |
| 0.53 ms | The target document committed |
| 0.88 ms | Network supplied extra request headers for the Ping |
| 39 ms | The new document fired DOMContentLoaded |
| 576 ms | Extra response headers reported HTTP 201 for the Ping |
| 2,817 ms | The existing settlement deadline expired |

Chrome never supplied the ordinary request event with the loader ID
or a terminal loading event for that Ping. Without the loader ID, DB
could not associate the 201 with the departing page. Additional traces
showed the source page in both sets of request headers. This explains
the reproduction and is a likely cause of the original failure.

The fallback requires a permitted main-frame POST Ping intercepted
before a native link navigation commits. The paused request and the
subsequent network headers must identify the same source page by
`Referer` in the same session and request. The destination loader must
match the navigation. Only a 2xx receipt can then stop blocking the
next observation after the usual quiet window. Other writes and guard
commands still have to settle. No timeout, retry or call limit changed.
The model still has to choose DONE.

## Results

Gemini finished **4/4** on DB, up from 3/4. Round two finished in five
calls. DB finished **11/12** overall in both series. This sample cannot
establish how often the missing Chrome events recur. The benchmark
does not record whether any particular attempt used the fallback.

| Tool | Target at end | Finished | Model calls |
| --- | ---: | ---: | ---: |
| DB | 11/12 | 11/12 | 61 |
| jev-ultrafast | 8/12 | 0/12 | 72 |
| jev-ra | 3/12 | 0/12 | 49 |

| DB model | Previous calls by round | Repeat calls by round | Repeat finishes |
| --- | --- | --- | ---: |
| Jev | 5, 6, 5, 6 | 5, 6, 5, 6 | 4/4 |
| Luna | 5, 5, 5, 5 | 4, 3, 5, 5 | 3/4 |
| Gemini | 6, 2, 5, 6 | 6, 5, 6, 5 | 4/4 |

In Luna round two the observer saw `map()` at 4.527 s and `join()` at
5.542 s. Settlement timed out after the third acknowledged click. The
last page failed the URL and title checks. The trace does not identify
the outstanding request. This remains an unresolved timeout.

Completion requires the target URL and title at the end and a normal
stop. Neither peer finished, so there are no matched speed comparisons.
In Luna round two jev-ra reported `provider_error` after six HTTP 200
responses. The proxy blocked two further attempts locally. The CSV
records `escalate` with reason `call_limit` and two rejections.

## Reproduction and cost

The [measured commit](https://github.com/HaffASE/decision-browser/commit/9791c7a72644c545c2c64c6e4b68aa81ace06ffc)
produced release SHA-256
`adf2878981183c1be8a6a1598208de4e2acbb196f631e4935533289fb3b9973e`.
All 36 attempts ran once in the [previous order](../2026-12-24-mdn/README.md#reproduction-and-budget)
with identical adapters, versions, goal, six calls, six steps and a
45-second deadline. Host load caused pauses between attempts.

The 182 requests cost $0.042395596 in API equivalent or $0.048685327
at the conservative Jev rate. Separate Go allowance was 0.103114800.
Across 552 attempts, API equivalent totals $0.384756257. Conservative
spend is **$0.436923029 of $1**.

Check [attempts](attempts.csv), [calls](calls.csv), hashes, schedule,
completion and cumulative cost offline with Node.js 20 or newer.
The check uses saved data and cannot replay Chrome or model decisions.

```sh
node docs/benchmarks/2026-12-24-mdn-network/verify.mjs
```
