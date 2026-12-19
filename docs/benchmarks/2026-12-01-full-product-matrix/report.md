# Full product MCP matrix after the rail, exhibit and support fixes

The tested development source is `1bb58a328f994da4fa814a5d58572e0688ded816`.
Each platform scheduled one attempt for every combination of 21 scenarios
and the shipped Jev, Luna and Gemini presets. Each scenario started a fresh
stdio product server and isolated browser in `task_scope`. All six routes
used the checked-in case limits. [Corpus](../../../fixtures/cases.json) ·
[Product harness](../../../examples/product_matrix.rs)

## Results

**49 of 126 first attempts passed (38.9%).** Each cell below represents one
product MCP run. In the preceding full development matrix, the same corpus
and six provider/platform combinations confirmed 30 of 126. All 30 of those
combinations passed again, with 19 additional confirmations in this run.
[Earlier full product matrix](../2026-12-01-development-mcp/report.md)

| Platform | Jev | Luna | Gemini | Confirmed | Provider calls | Browser steps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 7/21 | 9/21 | 9/21 | 25/63 | 316 | 284 |
| Linux amd64 under Rosetta | 6/21 | 9/21 | 9/21 | 24/63 | 316 | 284 |

The 77 unconfirmed attempts include 59 **Scope** stops. Each recorded
`task_scope_denied operation=click cause=unresolved_effect`. The remaining
results are six **Limit** stops (`budget_limit`), six **Unknown** outcomes
(`action_outcome_unknown`), four **Unable** decisions (model returned
`UNABLE` and the product reported `verification_failed`), and two **Error**
outcomes (`execution_failed` before a provider call).

| Scenario | macOS Jev | macOS Luna | macOS Gemini | Linux Jev | Linux Luna | Linux Gemini |
| --- | --- | --- | --- | --- | --- | --- |
| `click` | Scope | Scope | Scope | Error | Scope | Scope |
| `search` | Limit | Pass | Pass | Limit | Pass | Pass |
| `select` | Scope | Scope | Scope | Scope | Scope | Scope |
| `navigate` | Pass | Pass | Pass | Pass | Pass | Pass |
| `counter` | Scope | Scope | Scope | Scope | Scope | Scope |
| `public_google_products` | Error | Unknown | Unknown | Unknown | Unknown | Unknown |
| `hotel` | Scope | Scope | Scope | Scope | Scope | Scope |
| `profile_form` | Pass | Pass | Pass | Pass | Pass | Pass |
| `autocomplete` | Scope | Scope | Unable | Scope | Scope | Unable |
| `calendar` | Scope | Scope | Scope | Scope | Scope | Scope |
| `styled_filter` | Pass | Pass | Pass | Pass | Pass | Pass |
| `consent` | Scope | Scope | Scope | Scope | Scope | Scope |
| `delayed_menu` | Scope | Scope | Scope | Scope | Scope | Scope |
| `loading_overlay` | Limit | Scope | Limit | Limit | Scope | Limit |
| `below_fold` | Scope | Scope | Scope | Scope | Scope | Scope |
| `article` | Scope | Scope | Scope | Scope | Scope | Scope |
| `rail_itinerary` | Unable | Pass | Pass | Unable | Pass | Pass |
| `library_research` | Pass | Pass | Pass | Pass | Pass | Pass |
| `equipment_pickup` | Pass | Pass | Pass | Pass | Pass | Pass |
| `support_handoff` | Pass | Pass | Pass | Unknown | Pass | Pass |
| `exhibit_planner` | Pass | Pass | Pass | Pass | Pass | Pass |

Twelve scenarios had zero confirmations. Six passed in all six combinations.
Three had mixed results. All 126 servers exited cleanly, and all six route
commands returned exit code 1 after writing complete results. Full rows,
usage, evidence, fixture observations and raw row hashes are available in
[results.json](results.json).

## Previously repaired workflows

- **Jev rail itinerary.** On both platforms Jev submitted York to Durham and
  chose Express 09:20. Both runs then returned `UNABLE` after six browser
  steps and seven provider calls. The server received the first two of five
  expected events. Apply preferences, Add platform and Save itinerary were
  absent. This locates the current stop on the preferences form, after the
  starting form that prompted the earlier fix. [Earlier rail qualification](../2026-12-01-jev-rail/report.md)
- **Luna exhibit planner.** Both runs submitted 12:30 in Set visit options
  and completed all nine events. All three providers passed this scenario
  on both platforms. [Earlier exhibit qualification](../2026-12-01-luna-exhibit/report.md)
- **Gemini support handoff.** Both runs submitted Queue = Network for R-214
  and completed all eight events. This scenario passed five of six attempts.
  Linux Jev also submitted Network and completed the first five events,
  including classification and routing to Network Operations. It returned
  `action_outcome_unknown` on step 11 with the marker
  `browser:input_may_have_been_dispatched`. Add note, Review handoff and Save
  handoff draft were absent. [Earlier Gemini qualification](../2026-12-01-gemini-support/report.md)

## Failures in the shorter scenarios

- In `hotel`, all six attempts stopped at admission. On each platform the
  server received six filter events from Gemini, including repeated changes
  to category and cancellation. The required search and property events
  were absent. The Jev and Luna attempts produced no hotel events.
- In `search`, Jev submitted an empty query and waited seven times on macOS
  and Linux. The eight-step budget expired. Luna and Gemini submitted the
  requested query and passed on both platforms.
- In `loading_overlay`, Jev and Gemini waited 12 times on each platform.
  The provider-call budget expired with no search event recorded. Luna
  reached a click that task-scope admission stopped on both platforms.
- In `autocomplete`, Gemini returned `UNABLE` before its first browser
  action on both platforms. Jev and Luna reached an unresolved click and
  stopped at admission. The fixture received no airport selection in any
  of the six attempts.
- In `public_google_products`, five attempts returned
  `action_outcome_unknown` after one browser step. Their last recorded URL
  was the About Google homepage. Jev on macOS returned `execution_failed`
  before its first provider call. None confirmed navigation to the Products URL.
- In `click`, Linux Jev returned `execution_failed` before its first provider
  call. The other five official attempts recorded a task-scope denial.
  A separate diagnostic on Linux reached the same denied click after one
  Jev call and zero browser steps. The original startup failure remains
  unexplained. The diagnostic is outside the 126 first attempts.

## Verification method

The harness counts an attempt as confirmed when the product verifies its
completion checks, the harness reads and validates a nonempty artifact list,
the provider call count is within the case limit, and the product server
exits cleanly. The 20 controlled cases also require the independent fixture
oracle. The five basic fixtures check server state, and the other 15 check
events and their fields. The hotel fixture checks the final event and permits
the preceding expected events in any order. The public Google case checks
the exact destination URL `https://about.google/products/` on the live site.

macOS used native arm64 Google Chrome 158.0.8127.89. Linux used Debian
Chromium 156.0.8078.114 in an amd64 container under Rosetta on an arm64 Mac.
Each cell represents one run on the indicated environment. The product
reports the configured provider and usage. Its MCP response does not identify
the remote model revision.
