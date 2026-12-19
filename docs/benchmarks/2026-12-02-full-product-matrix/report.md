# Full Jev, Luna and Gemini matrix after the Luna form fixes

**54/126 first attempts passed (42.9%)** on
`9e886abfeb63c63601332f9655e3c2db8a84a990`. The preceding matrix passed 50/126 on
`56419ac`. All 50 previously successful combinations passed again, and four
additional combinations passed.
[Previous matrix](../2026-12-01-full-product-rerun/report.md) · [Results for every attempt](results.json)

| Platform | Jev | Luna | Gemini | Total | Provider calls | Browser steps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 9/21 | 9/21 | 9/21 | 27/63 | 327 | 297 |
| Linux amd64 under Rosetta | 9/21 | 9/21 | 9/21 | 27/63 | 315 | 284 |

## Results by scenario

Nine scenarios passed on both platforms with all three providers. Each of
the other twelve stopped on all six routes.

| Scenario | macOS Jev | macOS Luna | macOS Gemini | Linux Jev | Linux Luna | Linux Gemini |
| --- | --- | --- | --- | --- | --- | --- |
| `click` | Scope | Scope | Scope | Scope | Scope | Scope |
| `search` | Pass | Pass | Pass | Pass | Pass | Pass |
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
| `delayed_menu` | Scope | Scope | Limit | Scope | Scope | Scope |
| `loading_overlay` | Limit | Scope | Limit | Limit | Scope | Limit |
| `below_fold` | Scope | Scope | Scope | Scope | Scope | Scope |
| `article` | Scope | Scope | Scope | Scope | Scope | Scope |
| `rail_itinerary` | Pass | Pass | Pass | Pass | Pass | Pass |
| `library_research` | Pass | Pass | Pass | Pass | Pass | Pass |
| `equipment_pickup` | Pass | Pass | Pass | Pass | Pass | Pass |
| `support_handoff` | Pass | Pass | Pass | Pass | Pass | Pass |
| `exhibit_planner` | Pass | Pass | Pass | Pass | Pass | Pass |

| Outcome | Attempts | Meaning |
| --- | ---: | --- |
| Scope | 59 | Task-scope admission stopped a click because its effect could not be determined. |
| Pass | 54 | The product verified its checks, the harness validated an artifact, the applicable oracle passed and the server exited cleanly. |
| Unknown | 6 | The product returned `action_outcome_unknown`. |
| Limit | 5 | The model waited 12 times and reached the provider-call limit without sending browser input. |
| Unable | 2 | The model chose `UNABLE`, recorded as `verification_failed`. |

## Changes since the previous matrix

| Platform | Provider | Scenario | Previous | Current |
| --- | --- | --- | --- | --- |
| macOS | Jev | `search` | Limit | Pass |
| macOS | Luna | `search` | Limit | Pass |
| Linux | Jev | `search` | Limit | Pass |
| Linux | Gemini | `delayed_menu` | Limit | Scope |
| Linux | Luna | `exhibit_planner` | Verification | Pass |

## Where the remaining scenarios stopped

- All six attempts in each of `click`, `select`, `counter`, `hotel`,
  `calendar`, `consent`, `below_fold` and `article` stopped with
  `task_scope_denied operation=click cause=unresolved_effect`.
- In `autocomplete`, Gemini returned `UNABLE` before its first browser
  action on both platforms. Jev and Luna reached a denied click.
- In `loading_overlay`, Jev and Gemini each waited 12 times on both
  platforms. Luna stopped at a click on both.
- In `delayed_menu`, Gemini exhausted its calls on macOS. The other five
  attempts reached a denied click, including Gemini on Linux.
- In `public_google_products`, all six attempts returned
  `action_outcome_unknown` after one provider call and one browser step.
  The last observed URL was `https://about.google/` on every route.

## Search and exhibit server events

The search fixture's stock oracle checks the last query. To check for the
previous empty submissions, the entire event list for each search was also
compared with exactly one query for `orbital mechanics`. The exhibit fixture
requires the exact sequence and values for all nine events, including 12:30
and step-free access on Set visit options.
[Search fix](../2026-12-02-luna-search/report.md) · [Exhibit fix](../2026-12-01-luna-exhibit-1145/report.md)

| Platform | Provider | Search submissions | Search passed with exactly one correct event | Exhibit time(s) | Exact exhibit events | Exhibit outcome |
| --- | --- | --- | --- | --- | --- | --- |
| macOS | Jev | `orbital mechanics` | Yes | 12:30 | 9/9 | Pass |
| macOS | Luna | `orbital mechanics` | Yes | 12:30 | 9/9 | Pass |
| macOS | Gemini | `orbital mechanics` | Yes | 12:30 | 9/9 | Pass |
| Linux | Jev | `orbital mechanics` | Yes | 12:30 | 9/9 | Pass |
| Linux | Luna | `orbital mechanics` | Yes | 12:30 | 9/9 | Pass |
| Linux | Gemini | `orbital mechanics` | Yes | 12:30 | 9/9 | Pass |

## Verification

Both platforms used the same source archive and unchanged 21-case corpus.
Each cell used its own product MCP server and isolated browser in
`task_scope`, with the case's checked-in limits. Each cell represents one
first attempt. The Linux browser ran in an amd64 Debian container under
Rosetta on an arm64 Mac. Product MCP reports the configured provider but
does not expose the remote model revision.
[Corpus](../../../fixtures/cases.json) · [Harness](../../../examples/product_matrix.rs)

Twenty scenarios used the independent fixture server. The public Google
scenario checked the exact destination URL. All verified cells required
successful product checks, an artifact read back and validated by digest,
provider usage within the case limits, and a clean server exit. The
recorded clean-exit count across the matrix was 126/126.
