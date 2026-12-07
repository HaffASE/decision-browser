# Luna submits an empty search eight times

The [full product matrix](../2026-12-01-full-product-rerun/report.md)
recorded eight empty search requests on macOS at loopback port 56337.
Luna exhausted the eight browser steps. The Linux attempt at port 45547
sent one search for `orbital mechanics` and passed in two steps.
Both attempts used revision `56419ac` and the same [search fixture](../../../fixtures/cases.json).

## Reproduction

At port 56337 the original build reproduced the failure on both macOS and
Linux. The first decision offered `Fill "Search query" with its provided value`
and `Click "Search"`. The page state named the field but omitted its current
value. Luna chose the button. The field was optional in HTML, so native
validation accepted the empty submission and the server recorded it.
The next page read `Results for`. The same two actions remained available
and Luna chose Search seven more times.

The runner's existing preparation and repeated-submit rules act on fields
that fail native validation. They did not apply to this valid empty field.
At the successful Linux origin, the diagnostic trace showed Luna choosing
Fill, then Enter. Both the goal and the supplied value were present in the
failing and successful runs. The traces locate the difference in action
selection. They do not establish why the model preferred different actions
at the two URLs.

## Fixed-state comparison

The replays held the goal, visible page, recent actions, action positions
and operations constant. On each of the two origins, Luna saw the initial
empty form and the state after one empty submission. The latter state at
45547 used the captured failing state with the origin replaced.

| Caption variant | Fill choices across twelve decisions |
| --- | ---: |
| Original `Click "Search"` | 3/12 |
| Only the button changed to `Submit "Search" with "Search query" still empty` | 12/12 |
| Button change plus an explicit fill-before-submit caption | 12/12 |

Six further decisions used the captured successful Linux state after filling,
three at each origin. Luna selected Enter in all six with the original
post-fill labels. These replays exercised the live provider without
dispatching browser input.

Revision `69f270f8d70ea06902a537b37b54381aac732b5f` implements the button-only
variant. A native submit or Enter choice now names visible empty fields on
its own form when the caller supplied a nonempty value. It uses the same
label and alias matching as the fill action. The model still chooses
whether to fill or to submit, and each choice dispatches one action.
The caption omits the supplied value and uses the existing privacy and
byte-budget fallback. [Implementation](../../../src/task_runner.rs) ·
[Form captions](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds)

## Whole-workflow verification

Each platform scheduled one attempt at the historical macOS port, one at the
historical Linux port, and one at a new port assigned by the stock fixture.
Both platforms built the same product revision. The fixed-origin harnesses
only changed the fixture bind port. Each task used an isolated browser, the
shipped Luna preset, product MCP, `task_scope` and the original case limits.

| Platform | Fixture ports | Verified | Calls / steps per attempt | Server searches per attempt |
| --- | --- | ---: | --- | --- |
| macOS arm64, Chrome 158.0.8127.89 | 56337, 45547, 52014 | 3/3 | 2 / 2 | One for `orbital mechanics` |
| Linux amd64 under Rosetta, Debian Chromium 156.0.8078.114 | 56337, 45547, 32885 | 3/3 | 2 / 2 | One for `orbital mechanics` |

The stock search oracle checks the last query. For this regression each raw
event list was also checked for exactly one event and its exact query. Each
attempt verified the expected result text and URL, returned a readable
19-byte artifact and exited cleanly. Zero empty searches reached the server.

All 295 Rust tests passed with the ignored browser tests enabled. The
three new regressions cover optional supplied values, same-form scoping,
alias lookup and Enter alongside existing form settings. All 14 Node tests
passed, as did Rust formatting, all-target Clippy and the Python-free
packaging check.

The retained local records are under `.review/luna-search-empty/`.

| Artifact | SHA-256 |
| --- | --- |
| Original macOS failure trace | `4167cced8aabdd7d9d902cb04bd8802c9003287e72ca7e643ef8a4635c3fb094` |
| Linux reproduction at the failing origin | `f9e989f453ee9e4491590bed7d1400bbe31c3cdd9499fcfa6ada600d1c7887c5` |
| Linux control at the successful origin | `456c277715af00215eec6a097889f4b9a64e6d1aea1e42bbe2d2457ac53d5d13` |
| Fixed-state comparison | `e0d3cc8dac60798f3fe269dcd4819bdc1aeaa8596a4f6488ad6a5aff2487cf93` |
| Final macOS summary | `a131d8263489c3d6401e8109cf601fb039800fc337cd88c521592b2ca7ac30e1` |
| Final Linux results | `5d838b2d945c407f9b5a84e802620cebfd72985bf87f75abbf4f65a2726166ca` |
