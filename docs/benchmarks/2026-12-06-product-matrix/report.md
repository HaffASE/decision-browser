# Full product MCP matrix after the task-scope investigation

**79 of 126 first attempts passed** on `0e657cc08e893eb37cae9e08a88486ba66b7cb00`.
The previous matrix on `9e886ab` passed 54 of 126.
[Previous full matrix](../2026-12-02-full-product-matrix/report.md) · [Per-attempt evidence](results.json)

Four scenarios use explicitly marked fixture variants. Those 24 attempts
contributed 23 confirmations. Among the 102 attempts with the same fixture
design, the count changed from 54 to 56. Chrome on macOS and the public
site's network conditions differed across runs.

| Platform | Jev | Luna | Gemini | Total | Provider calls | Browser steps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 12/21 | 13/21 | 14/21 | 39/63 | 306 | 285 |
| Linux amd64 under Rosetta | 14/21 | 13/21 | 13/21 | 40/63 | 304 | 283 |

## Results by scenario

| Case | Fixture variant | macOS Jev | macOS Luna | macOS Gemini | Linux Jev | Linux Luna | Linux Gemini |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `click` | `native_activation_form` | Pass | Pass | Pass | Pass | Pass | Pass |
| `search` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `select` | `native_sort_form` | Pass | Pass | Pass | Pass | Pass | Pass |
| `navigate` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `counter` | `native_counter_form` | Pass | Pass | Pass | Pass | Pass | Pass |
| `public_google_products` |  | Execution | Execution | Pass | Pass | Pass | Unknown |
| `hotel` |  | Scope | Scope | Scope | Scope | Scope | Scope |
| `profile_form` |  | Cleanup unresolved | Pass | Pass | Pass | Pass | Pass |
| `autocomplete` |  | Scope | Scope | Unable | Scope | Scope | Unable |
| `calendar` |  | Scope | Scope | Scope | Scope | Scope | Scope |
| `styled_filter` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `consent` |  | Scope | Scope | Scope | Scope | Scope | Scope |
| `delayed_menu` |  | Scope | Scope | Scope | Scope | Scope | Scope |
| `loading_overlay` | `auto_loading_service_form` | Pass | Pass | Pass | Pass | Execution | Pass |
| `below_fold` |  | Scope | Scope | Scope | Scope | Scope | Scope |
| `article` |  | Scope | Scope | Scope | Scope | Scope | Scope |
| `rail_itinerary` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `library_research` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `equipment_pickup` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `support_handoff` |  | Pass | Pass | Pass | Pass | Pass | Pass |
| `exhibit_planner` |  | Pass | Pass | Pass | Pass | Pass | Pass |

| Outcome | Attempts |
| --- | ---: |
| Pass | 79 |
| Scope | 40 |
| Execution | 3 |
| Unable | 2 |
| Cleanup unresolved | 1 |
| Unknown | 1 |

## Investigation of the eleven outstanding scenarios

The controls below were observed in the original loopback fixtures. Each
of the five fixtures from `hotel` through `article` also completed through
MCP `standard_form` with a deterministic loopback provider and a test client.
The client accepted the expected proposals in the isolated test. These
are automated protocol checks. The provider and client made no external
calls in these tests.

| Scenario | What the original run established | Disposition |
| --- | --- | --- |
| `select` | Selecting an option is ordinary. The scripted Apply order click has an unresolved effect and the server receives no sort. | The product test uses a native POST form and the original goal. Its oracle requires exactly one sort to `newest`. |
| `counter` | The scripted Increase button is denied before any increment. | The product test uses the existing native counter implementation and requires exactly three increments. |
| `hotel` | The Find stays button is the first opaque action on the required path. Category and cancellation can be changed through their native controls. | The original test verified the search, category, cancellation, and Casa Flora events after individual approval of Find stays. |
| `calendar` | The read-only Departure opener, day grid and Done are page-script actions. | The original test verified September 20, 2026 after separate test approval for all three clicks. |
| `consent` | The modal presents scripted Accept all and Reject all choices. Find routes is also scripted. | The original test verified Reject all followed by a London search. |
| `below_fold` | The browser can reach Evidence by scrolling. Mark evidence as read is a scripted click. | The original test verified both viewport visibility and scrolling in the event payload. |
| `article` | Search articles is scripted. The results are links after a successful search. | The original test recorded the query and opened the exact incompleteness article. |
| `autocomplete` | The native Fill Origin operation is offered before the three delayed results. Clicking ZRH has an unresolved effect. Gemini chose `UNABLE` before filling in the preceding matrix. | The original browser test verified the correct option and exact event after test approval. The external model's reason for `UNABLE` is unavailable. |
| `delayed_menu` | The Sections click starts the timer. Waiting on the initial page cannot reveal Society. | The original browser test verified Sections, Wait, Society and the exact destination after test approval of Sections. |
| `loading_overlay` | The original page requires Load services to start the timer. Its goal instructs the model to wait, and Search services is another opaque click. | The product variant starts the 500 ms overlay on load, displays readiness and submits a native form. It still checks the exact query event and URL. The original verified `climate` under test approval for the two scripted clicks. |
| `public_google_products` | The old guard stops on a stale interception ID after denying a third-party resource. An independent failure occurs when the browser reaches Products, but the page exceeds the observation limit before the URL check. | Handle the exact stale response only for an already-denied read-only subresource. Evaluate a route-only check after the browser observes a change to the exact approved destination, even when the new page exceeds the observation limit. |

The browser tests for `autocomplete`, `delayed_menu`, and the original
`loading_overlay` used an isolated macOS Chrome and accepted precisely the
expected proposals through the task-runner test seam. Their page checks,
exact events, and artifacts all passed. The native loading fixture held the
form out of the observed controls for 512.4 ms in a read-only browser
witness. A paired provider check changed only the visible page status.
Gemini chose Wait in 4/4 decisions with the old status and Fill in 4/4
with the explicit ready status. Seven original scripted cases
continue to exercise the scope boundary in the live product matrix.
[Scope contract](../../task-scoped-admission.md#task-scope) ·
[Fixture variants](../../verification.md#published-executable-through-mcp)

The direct macOS Chrome diagnosis for Products reproduced
`Invalid InterceptionId.` for a denial after the destination document had
returned HTTP 200. With the new handler, two direct trials verified the exact
Products URL. A third stopped at the homepage before input with
`net::ERR_SOCKET_NOT_CONNECTED`. That initial network error also occurred
in baseline diagnostics and remains visible. The direct trials chose the
observed Products link without involving a model.
[Network handler](../../../src/browser.rs)

In a secondary check on `ee112ef`, three serial direct
browser trials all reached Products. One of three concurrent trials
reached Products. On the other two, Chrome NetLog recorded a connection
followed by `ENOTCONN` on the first TLS write, before HTTP response headers or
model input. The product matrix records coarse execution results, so the
direct reproductions establish a possible cause for that signature.

The instrumented live Jev product run on `ee112ef` followed the main-nav
link to `https://about.google/products/`, received HTTP 200 and took a
snapshot on that exact URL. The snapshot marked itself oversized.
Verification stopped before the route check. The new path uses the
existing browser route check and keeps its document validation. Its
scope is a completed action, an actual move to the exact approved
same-origin URL, nonvisual checks of the route only, and no blocked
literals. A local Chrome regression uses a destination with more than
10,000 elements. The exact route verifies. Mismatched and mixed checks,
blocked-literal settings and a same-origin redirect away from the
approved URL still stop.
[Route validation](../../../src/task_runner.rs)

## Remaining first-attempt failures

Seven original scripted scenarios had no confirmations under
`task_scope`. Of their 42 attempts, 40 stopped at an unresolved click.
Gemini returned `UNABLE` before input in the two `autocomplete` attempts.

- `public_google_products` passed with Gemini on macOS and with Jev and Luna
  on Linux. Jev and Luna on macOS stopped before the first provider call.
  Gemini on Linux reported `action_outcome_unknown` with
  `browser:input_may_have_been_dispatched`. The separate stock Linux Gemini
  recheck stopped before input. The first-attempt trace does not contain
  the inner error after dispatch.
- In `loading_overlay`, Linux Luna stopped before the first provider call.
  The separate recheck on its official binary returned a verified artifact
  and recorded exactly one `services` event for `climate`.
- In `profile_form`, macOS Jev matched the fixture event and passed the page
  checks, then reported `cleanup_unknown`. A separate recheck on its
  official binary verified the event, page checks, cleanup and artifact.

The rechecks are separate from the 126 first attempts.

## Verification

The harness ran 21 cases once with each shipped provider on each platform.
Each case used a fresh stdio product server, an isolated browser,
`task_scope` and checked-in limits. A passing row required product checks,
a digest-verified artifact, and a clean server exit. Local fixtures also
required their independent state or event oracle. The public case verified
the exact destination through browser observation.
The recorded clean exit count was 126/126.
[Corpus](../../../fixtures/cases.json) · [Harness](../../../examples/product_matrix.rs)

Both platforms built the same archived source. The complete Rust suite
passed all 300 tests, including the browser tests. All 14 Node tests,
Rust formatting, Clippy and the Python-free package check passed.

The final raw rows and test logs are under `.review/goal-2026-12-06-final/`.
Intermediate runs and diagnosis are under `.review/goal-2026-12-05/`.
Source and row digests and browser versions are recorded in
[results.json](results.json).

| Local investigation evidence | SHA-256 |
| --- | --- |
| Five original scripted workflows | `aba93f3015fc549c8d0c121e06450c3728bb9ecc6aa9cbaeb68d523ca0138e13` |
| Three original dynamic workflows | `79a70801587c57e0c3eddf9d3164fdab340da40b3b54e6aafbfc3df3e3c5e28e` |
| Loading companion state and events | `627fc816b0a79c0f824f25a194619d86187fda376503c41efae0441720912d81` |
| Loading companion timer witness | `22097a00613068b8dd85f6323d787ae616c25592b2143ed3fa30c995df87e4ec` |
| Gemini paired loading decisions | `ee397385a9424b568e950c212a8d767e5c76003f76d59b37c904941ac2043603` |
| Public navigation transport investigation | `27b5749c850dd73cb4f7f22adb52319c7efdf024dd6a83cac538179e06300bba` |
| Public startup transport diagnosis | `af7ef55319f7a0f968066523ae0ee89b9e81ecbf914187c27ca923902ef09727` |
| Instrumented public product replay | `3e32f0f38c1f99f46c9195a9c37423bb819fb1f88c29380f7968f606084888b8` |
| Oversized route regression before the fix | `47fd6615c1f88aa31179053ad1471b2a7ad6749adc553f8a31cc0aefc982375f` |
| Oversized route regression with the fix | `3b8a16805794f91bc4f12563fa87d89d5b00b66791b8809a868df983fd5230c2` |
| Exact Products stock smoke with the fix | `c0bc838d85bc3aea2e5894336e22e62c21b707bfb517171825da977ec8b84fca` |
| Intermediate full matrix ee112ef | `2835c868089d07c8787649638b28d5e9471fe64f54671e6894c88ac9c1e20d02` |
| Supplemental macOS Jev profile verification | `876c006f2210504f4d21f88a644ad6360f79302bf10939855c8ca6c5afeecc83` |
| First pilot on the native fixture variants | `fba2ed19d23fc1ef42091b8c9d91b090405af9b93333f8993c5b0b68f4008317` |
| Supplemental Linux Gemini Products | `ccdfabb5d784b06d2d5e20e7629d0c0589e8061f505d0ea1b63105543411368a` |
| Supplemental Linux Luna loading | `32f8cc7e429ee402d3876450e0b2b9be7dafae65bae3bcc6f5f9f87e3d25f306` |
| Full Rust checks on the final source | `0f296a2da6f42b01278bf0ad6be22aa7fa679d558df47a5de3ab7773061df97a` |
| Node checks on the final source | `fbabca38566a8975f5060119949e1d7cef4acea0ab604df6bf85bbc1d37d2e72` |
