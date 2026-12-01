# Full product MCP matrix after the Jev rail and handoff fixes

The six routes confirmed **50 of 126 first attempts (39.7%)** at
`56419ac057810041936c7e17afd61974cbdf3633`. The preceding full matrix confirmed
49 of 126 at `1bb58a3`. Of those original successes, 47 passed again.
3 previously unconfirmed combinations passed in this run.
[Previous matrix](../2026-12-01-full-product-matrix/report.md) · [Per-attempt results](results.json)

| Platform | Jev | Luna | Gemini | Total | Provider calls | Browser steps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 8/21 | 8/21 | 9/21 | 25/63 | 339 | 309 |
| Linux amd64 under Rosetta | 8/21 | 8/21 | 9/21 | 25/63 | 335 | 303 |

## Outcomes by scenario

7 scenarios passed on all six routes. 12 had zero confirmations.
2 had a mix of confirmed and unconfirmed outcomes.

| Scenario | macOS Jev | macOS Luna | macOS Gemini | Linux Jev | Linux Luna | Linux Gemini |
| --- | --- | --- | --- | --- | --- | --- |
| `click` | Scope | Scope | Scope | Scope | Scope | Scope |
| `search` | Limit | Limit | Pass | Limit | Pass | Pass |
| `select` | Scope | Scope | Scope | Scope | Scope | Scope |
| `navigate` | Pass | Pass | Pass | Pass | Pass | Pass |
| `counter` | Scope | Scope | Scope | Scope | Scope | Scope |
| `public_google_products` | Unknown | Unknown | Unknown | Unknown | Unknown | Unknown |
| `hotel` | Scope | Scope | Scope | Scope | Scope | Scope |
| `profile_form` | Pass | Pass | Pass | Pass | Pass | Pass |
| `autocomplete` | Scope | Scope | Unable | Scope | Scope | Unable |
| `calendar` | Scope | Scope | Scope | Scope | Scope | Scope |
| `styled_filter` | Pass | Pass | Pass | Pass | Pass | Pass |
| `consent` | Scope | Scope | Scope | Scope | Scope | Scope |
| `delayed_menu` | Scope | Scope | Limit | Scope | Scope | Limit |
| `loading_overlay` | Limit | Scope | Limit | Limit | Scope | Limit |
| `below_fold` | Scope | Scope | Scope | Scope | Scope | Scope |
| `article` | Scope | Scope | Scope | Scope | Scope | Scope |
| `rail_itinerary` | Pass | Pass | Pass | Pass | Pass | Pass |
| `library_research` | Pass | Pass | Pass | Pass | Pass | Pass |
| `equipment_pickup` | Pass | Pass | Pass | Pass | Pass | Pass |
| `support_handoff` | Pass | Pass | Pass | Pass | Pass | Pass |
| `exhibit_planner` | Pass | Pass | Pass | Pass | Verification | Pass |

| Outcome | Attempts | Meaning |
| --- | ---: | --- |
| Scope | 58 | Task-scope admission stopped a click whose effect the product could not establish. |
| Pass | 50 | Product checks, artifact readback, server exit and the applicable scenario oracle all passed. |
| Limit | 9 | The case exhausted a provider-call or browser-step limit. |
| Unknown | 6 | The product returned `action_outcome_unknown` after browser input. The requested outcome could not be confirmed. |
| Unable | 2 | The model returned `UNABLE`. The product reported `verification_failed`. |
| Verification | 1 | The product reported `verification_failed` without a model `UNABLE` marker. |

## Changes since the previous matrix

| Platform | Provider | Scenario | Previous | Current |
| --- | --- | --- | --- | --- |
| macOS | Jev | `rail_itinerary` | Unable | Pass |
| Linux | Jev | `rail_itinerary` | Unable | Pass |
| Linux | Jev | `support_handoff` | Unknown | Pass |
| macOS | Luna | `search` | Pass | Limit |
| Linux | Luna | `exhibit_planner` | Pass | Verification |

A change in one first-attempt result does not establish that a source change
caused it. The live runs also revealed changes within scenarios that still
failed. Linux Jev reached the denied click in `click` and macOS Jev reached
the first browser action in `public_google_products`. Both had previously
reported `execution_failed` before the first provider call. In
`delayed_menu`, Gemini's former scope stop became a provider-call limit on
both platforms.

## Previously repaired workflows

Jev completed all five `rail_itinerary` events on both platforms, including
Express 09:20, a window seat in the quiet coach and Save itinerary. Jev also
completed all eight `support_handoff` events on both platforms, including
exactly one Apply routing, one Add note with `Compare edge counters`
tagged Diagnosis, and Save handoff draft. Gemini selected Network in
`support_handoff` on both platforms.
[Rail preferences](../2026-12-01-jev-rail-preferences/report.md) · [Handoff timing](../2026-12-01-jev-support-note/report.md)

Luna on Linux reached the exhibit summary after sending all nine events.
On the sixth event, Set visit options, it submitted **11:45** for Entry slot.
The expected time was **12:30** and all other observed events and fields
matched. The product reported `verification_failed` after 22 calls and 20
browser steps, with the markers `model:done_reconsidered` and `model:done`.
Luna on macOS submitted 12:30 and passed. The earlier isolated exhibit
failure had submitted 13:00. [Exhibit qualification](../2026-12-01-luna-exhibit/report.md)

## Where the unsuccessful attempts stopped

- In `search`, Jev submitted an empty query once and waited seven times on
  each platform. Luna on macOS submitted an empty query eight times. Luna
  on Linux and Gemini on both platforms submitted `orbital mechanics` and
  completed the scenario in two steps.
- All six `public_google_products` runs returned `action_outcome_unknown`
  after one provider call and one browser step. The last observed URL was
  `https://about.google/`. Each macOS result carried the
  `browser:input_may_have_been_dispatched` marker. Linux returned no
  inner diagnostic in those rows.
- In `autocomplete`, Gemini returned `UNABLE` before its first browser
  action on both platforms. Jev and Luna stopped at a click with an
  unresolved effect. The fixture received no airport selection.
- In `delayed_menu`, Gemini waited 12 times on both platforms. In
  `loading_overlay`, both Jev and Gemini did the same. Each exhausted the
  provider-call limit without sending browser input. The other providers
  in those cells reached a denied click.
- Each scope stop recorded `task_scope_denied operation=click cause=unresolved_effect`.
  For example, in `hotel` individual filter changes reached the fixture,
  but none of the six runs completed the required search and property selection.

## Verification

Both platforms built the same source archive. Each route used the checked-in
corpus order and limits, a fresh stdio MCP server and an isolated browser in
`task_scope` for each scenario. Each cell represents one first attempt.
The macOS machine ran native arm64 Chrome. Linux ran amd64 Debian Chromium
under Rosetta on that machine. The browser versions and executable hashes
are recorded in the results. The remote model revisions are unavailable.
[Product harness](../../../examples/product_matrix.rs) · [Corpus](../../../fixtures/cases.json)

For the 20 controlled scenarios the fixture server independently checked the
observed state or submitted events. The public Google case required the exact
Products URL. Each success also required the product's completion checks,
a nonempty artifact verified by digest, provider use within the case limit
and a clean server exit. The JSON preserves row hashes and scoped diagnostic
markers. Independent stdio servers can emit the same local run ID. The
platform, provider and scenario together identify each attempt.
