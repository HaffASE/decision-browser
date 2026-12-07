# Browser reliability across macOS and Linux

**81 of 126 first attempts passed** on `635c7e4f1ba3fe1412066690bf7414b9ed4ff027`.
The two platforms built the same archived source and ran all 21 cases once
per provider with a fresh MCP server and isolated browser under `task_scope`.
The `0e657cc` baseline and intermediate `c9c2855` each passed 79 of 126.
The next intermediate, `369698a`, passed 76. All runs used the same fixture
variants. Compared with `0e657cc`, four combinations gained a confirmation
and two lost one. The final matrix includes 40 scope denials and five other
failures. All 126 MCP servers exited cleanly. The additional tests below
use separate attempts.
[Per-attempt evidence](results.json) · [Baseline matrix](../2026-12-06-product-matrix/report.md) · [Method](../../verification.md#published-executable-through-mcp)

| Platform | Jev | Luna | Gemini | Total | Provider calls | Browser steps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | 14/21 | 13/21 | 13/21 | 40/63 | 314 | 294 |
| Linux amd64 under Rosetta | 14/21 | 13/21 | 14/21 | 41/63 | 315 | 295 |

## Results by scenario

| Case | macOS Jev | macOS Luna | macOS Gemini | Linux Jev | Linux Luna | Linux Gemini |
| --- | --- | --- | --- | --- | --- | --- |
| `click` | Pass | Pass | Pass | Pass | Pass | Pass |
| `search` | Pass | Pass | Pass | Pass | Pass | Pass |
| `select` | Pass | Pass | Pass | Pass | Pass | Pass |
| `navigate` | Pass | Pass | Pass | Pass | Pass | Pass |
| `counter` | Pass | Pass | Pass | Pass | Pass | Pass |
| `public_google_products` | Pass | Execution | Execution | Pass | Execution | Pass |
| `hotel` | Scope | Scope | Scope | Scope | Scope | Scope |
| `profile_form` | Pass | Pass | Pass | Pass | Pass | Pass |
| `autocomplete` | Scope | Scope | Scope | Scope | Scope | Scope |
| `calendar` | Scope | Scope | Scope | Scope | Scope | Scope |
| `styled_filter` | Pass | Pass | Pass | Pass | Pass | Pass |
| `consent` | Scope | Scope | Scope | Scope | Scope | Scope |
| `delayed_menu` | Scope | Scope | Budget | Scope | Scope | Budget |
| `loading_overlay` | Pass | Pass | Pass | Pass | Pass | Pass |
| `below_fold` | Scope | Scope | Scope | Scope | Scope | Scope |
| `article` | Scope | Scope | Scope | Scope | Scope | Scope |
| `rail_itinerary` | Pass | Pass | Pass | Pass | Pass | Pass |
| `library_research` | Pass | Pass | Pass | Pass | Pass | Pass |
| `equipment_pickup` | Pass | Pass | Pass | Pass | Pass | Pass |
| `support_handoff` | Pass | Pass | Pass | Pass | Pass | Pass |
| `exhibit_planner` | Pass | Pass | Pass | Pass | Pass | Pass |

Scope indicates an unresolved effect stopped at admission. The `click`,
`select`, `counter` and `loading_overlay` rows use the same named native
variants as the baseline. All six final `select` rows recorded exactly one
`newest` sort. In the intermediate `369698a` matrix, both Gemini attempts
recorded `oldest`, `oldest`, then `newest`. The independent fixture check
rejected each attempt despite the product's verified result.

## Remaining first-attempt failures

- macOS Luna and Gemini `public_google_products` reported `execution_failed`
  with `initial_navigation/socket_not_connected`. Each stopped before the
  first provider call and before browser input.
- Linux Luna `public_google_products` reported `execution_failed` with
  `initial_navigation/network_guard_failed` before the first provider call
  and before browser input. The specific network command error remains
  unidentified.
- Gemini `delayed_menu` on both platforms used all 12 calls on Wait. The
  observed state stayed unchanged and Chrome dispatched no input.

## Browser startup and input

A terminal MCP result can include fixed browser stage and code entries in
`evidence`. The entries identify launch, CDP readiness, initial navigation,
observation, input dispatch, settlement and cleanup. The established terminal
reason describes the outcome and the new entries contain fixed stage and code
values.

An isolated Chrome control held the initial loopback HTTP response open and
cancelled after the request arrived. The old command path waited until the
CDP timeout. The candidate returned `cancelled` and never entered observation
or the model. The isolated path retains the origin guard through browser
cleanup and caps the navigation command at five seconds within the task
deadline.

On an instrumented macOS baseline, Chrome launched and CDP became ready in
all six public homepage trials. Three reached the first model decision and
three returned `net::ERR_SOCKET_NOT_CONNECTED` from `Page.navigate` before
any provider call. The trials used a loopback decision provider and measured
only startup. Earlier trials produced the opposite ordering for serial and
parallel probes. These measurements do not identify concurrency as the
cause. A separate Linux Products trace confirmed one observed link, one
mouse press and release, and verification of the exact destination. It did
not reproduce the old Linux Gemini failure.

A separate 3.5-second loopback response reproduced the intermediate
`action_settlement/network_settlement_timeout`. There was one acknowledged
click, one GET and exactly one pending document, with an empty filter command
queue. On the final source the same control verified the live destination and
returned an artifact. Settlement extends once, within the original task
deadline, only for the sole pending direct read-only document request matching
an approved same-origin link and exact route-only checks. Mixed checks keep the
original wait. Pending guard acknowledgements, unexpected addresses and uncertain
input still stop confirmation. Two additional instrumented public Linux trials
on `c9c2855` completed without a timeout. The loopback reproduction establishes a recovery
path for the demonstrated condition. The trigger in the timed-out public rows
remains unconfirmed.

The local lost-release test verifies that Chrome registers exactly one input
event when the CDP acknowledgement is lost. The task reports an unknown
outcome and the original external browser and tabs remain present. The
oversized route control verifies the exact approved destination with one
request. A redirect to a different address remains unconfirmed.

The intermediate Linux matrix recorded five pre-navigation CDP timeouts.
The deterministic `click` control reproduced a timeout with one of three
concurrent launches and passed all three serial launches. A traced parallel
wave identified `Page.enable` at 5.15 seconds after the context and attachment
commands were acknowledged. There were zero model calls and fixture events.
The final Linux matrix confirmed all three concurrent opening `click` runs
and all five combinations that had timed out during setup on `369698a`.
Six separate Linux `click` controls on the final binary passed, three serial
and three parallel, each with one activation event and one browser step.

The final source gives this one command up to ten seconds on an owned
interactive tab, bounded by the task deadline and cancellation. A loopback
CDP peer reproduced the old timeout and returned a synthetic acknowledgement
at 5.5 seconds. The candidate consumed it with one command. Separate controls
proved cancellation and an earlier absolute deadline. Nine extended real
Chromium controls all verified the fixture, but their `Page.enable` replies
arrived within 2.4 seconds. The delayed acknowledgement proof comes from the
controlled peer.

## Owned Chrome cleanup

The regular run gives a still-live process group up to four seconds to stop
after the leader exits. Cleanup checks whether a group still contains an
executable process. A zombie-only inventory must positively match the owned
UID. A terminating signal requires the original unreaped Chrome process and
its process group. A lost Browser.close response alone does not determine
the outcome.

Six ordinary instrumented macOS `profile_form` controls recorded the exact
profile event and returned a verified artifact. They did not reproduce the
original isolated failure. A separate launch wrapper reproduced the confirmed
timing defect by keeping an owned group member live three seconds after Chrome
exited. The baseline recorded the profile but returned `cleanup_unknown`.
The candidate recorded the same single event and returned a verified artifact.
With a 5.5 second delay the candidate returned `cleanup_unknown` with
`cleanup_group/still_present`, an exact single profile event and no artifact.
The final exact Linux binary produced those same outcomes with delays of
three and 5.5 seconds. The three-second control shows that the old group
wait could expire before a normal exit. The historical attempt lacked a
cleanup stage in its evidence.

## Autocomplete

The decision menu describes the observed empty, closed input with combobox
semantics and a nonempty supplied value as a way to request suggestions.
The fill and option selection remain separate actions. The added description
uses the existing budget and privacy fallback. Each selection is checked against
the latest observation and goes through the normal admission path.

In paired real Gemini decisions on each platform's reconstructed failing
observation, the original caption returned four `UNABLE` decisions and the
new caption returned four Fill Origin decisions. After the list appeared,
Gemini chose Zurich Airport (ZRH) in all three decisions on each platform.
Both captions also succeeded on other observed addresses. A separate browser
control with the original macOS loopback address reproduced the initial
`UNABLE` on the stock executable with one model call and no browser input.

On `369698a` the real Gemini route also completed one macOS attempt on the
historical loopback address and three fresh Linux attempts. Each attempt used
two browser steps and recorded exactly one ZRH selection. The test MCP client
accepted the specific proposals and read the digest-verified artifact. The
city and hotel controls recorded their own distinct events and failed the
ZRH verification.

## Original scripted workflows

On the exact `369698a` binaries the test MCP client completed seven original
scenarios on each platform through `standard_form`, checked their exact events
and read every returned artifact. Seven corresponding `task_scope` controls
per platform stopped at the expected unresolved action. Ten individual form
refusals per platform left the event ledger at the approved prefix and returned
no artifact. The test matched each proposal to its specific displayed form
and verified the browser step count for each refusal. The fixtures and
admission checks carry forward to the final startup revision.

The hotel refusal after setting filters preserved the two completed filter
events. The consent refusal after Reject all preserved only that completed
choice. The remaining refusals recorded zero events. The test client supplied
synthetic form replies on owned loopback fixtures.

## Additional Products and profile checks

On `369698a` three of nine serial Products attempts verified the exact URL.
All six remaining attempts stopped in initial navigation with
`socket_not_connected`, before any provider call or input. Each attempt that
reached the provider took one step and checked the exact destination. In
three additional `profile_form` attempts, Jev wrote the exact single event
and returned a checked artifact after cleanup.

On the final Linux binary, Luna and Gemini each verified Products in all
three additional attempts. Every attempt reached the exact URL with one
decision, one click and a checked artifact. The matrix retains Luna's first
attempt with `initial_navigation/network_guard_failed`.
All three additional Linux Luna `loading_overlay` attempts recorded exactly
one `services` event for `climate` and produced a checked artifact.

## Verification

The final source passed 310 Rust tests on macOS, including the Chrome tests.
Rust formatting, Clippy, 14 Node tests, the native package version check
and the Python-free source and packaging check also passed.

The Linux all-target Rust run passed 305 tests. All browser, MCP and lost
acknowledgement tests passed, including the headed checks for preserving
existing tabs. Five installer tests failed in `setup_wizard`. Three hit
the ten-second test harness limit when launching the debug binary. The
same compiled test harness passed those three tests with the exact
optimized product binary. The two remaining assertions expected an empty
temporary home. Both the standalone amd64 `/usr/bin/true` control and the
rejected-scope product command created only `.cache/rosetta` in fresh
temporary homes under this emulator. The optimized `369698a` binary gave
the same result in the installer controls.

The source archive and executable hashes, matrix evidence and test log
hashes are in [results.json](results.json).
