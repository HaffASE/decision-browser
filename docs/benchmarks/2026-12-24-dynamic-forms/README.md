# Dynamic forms · B8 implementation handoff

**Decision on 24 December 2026.** Keep B8 as the reference for a guarded port.
The strongest result is recovery on two known pages. Generalization, speed
and safety without the test harness remain open. This directory changes no
runtime behavior. Start with the [implementation and acceptance plan](IMPLEMENTATION.md)
or the [history of the alternatives](HISTORY.md).

[35 assignments and scoring rules](tasks.json) · [840 attempts](attempts.csv) ·
[Offline interactive report in Russian](dashboard.html) · [Offline verifier](verify.mjs)

## Evidence for the decision

Each row is a fresh run of the same 210 site, model and round combinations.
A is the standard policy in the instrumented build at `7c9e4df`. It is a historical
control. No measurement here characterizes the current release.

| Policy | Median elapsed | API-equivalent total | Provider calls | Verified | Cost per success |
|---|---:|---:|---:|---:|---:|
| A · standard | 5.998 s | $0.057319422 | 501 | 139/210 (66.2%) | $0.000412370 |
| V · B6 | 6.425 s | $0.044386982 | 528 | 167/210 (79.5%) | $0.000265790 |
| W · B7 | 6.401 s | $0.043779600 | 506 | 164/210 (78.1%) | $0.000266949 |
| X · B8 | 6.372 s | $0.045782377 | 521 | 174/210 (82.9%) | $0.000263117 |

B8 gained 35 successes over A and used 20.1% less API-equivalent spend.
Compared with B7 it gained 10 successes at 4.6% more spend and 3.0% more
calls. The cost per success fell by 1.4%. Across the 162 joint successes with
B7 the two versions used 426 and 427 calls respectively. The median paired
time ratio B8/B7 was 0.9955. Different failure rates and a change in concurrency
make the small difference in overall medians a poor basis for a speed claim.

| Slice | A | B6 | B7 | B8 |
|---|---:|---:|---:|---:|
| First 30 sites | 127/180 | 148/180 | 145/180 | 154/180 |
| Five new sites | 12/30 | 19/30 | 19/30 | 20/30 |
| All four reached a provider | 136/192 | 161/192 | 161/192 | 170/192 |
| Three original problem sites | 6/18 | 5/18 | 2/18 | 10/18 |

### What changed and where

* **JavaScriptBank** (`chain`) rose from 2/6 in B7 to 6/6. Three model
  refusals after a selection led to a fresh expanded menu and success.
  One additional win occurred without expansion.
* **CalcCanopy** (`canopy`) rose from 0/6 to 4/6. Luna and Gemini chose the
  suggested scroll in both rounds. Jev did not. **CalcBE** (`mechanics`)
  stayed at 0/6 for every policy. B8 offered scrolling six times there,
  nobody took it, and the dispatcher reported `target_unavailable`.
* W3Schools (`w3more`) and 8gwifi (`g3`) retained all 12 B7 successes.
  In total B8 alone succeeded in 12 pairs, B7 alone in two. Two sites account
  for eight of the ten net wins. A single version bundles both interventions.
  These counts cannot isolate their causal effects.

| New task and independently checked output | A | B6 | B7 | B8 |
|---|---:|---:|---:|---:|
| RoseIndia · five inputs to an exact cron expression | 4 | 6 | 6 | 6 |
| Bharat Settu · two dates, age and month count | 4 | 4 | 4 | 4 |
| ToolMellow · five grid settings, generated CSS | 4 | 3 | 3 | 4 |
| XunL · four bands, resistance and tolerance range | 0 | 6 | 6 | 6 |
| Docelora · five Flexbox settings, generated CSS | 0 | 0 | 0 | 0 |

Each cell above is out of six. Neither B8 intervention fired on these five
sites. The one net gain was a ToolMellow run with Gemini. Docelora produced
`target_semantics_changed` before input on all 24 attempts. Its scripted
qualification succeeded with a scroll and a wait. This warrants a fixture
that separates layout movement from a real change of target. The age calculator
alone consumed $0.011820070 of the B8 total, making long menus a cost target.

## Measurement contract

* macOS arm64, Chrome 159.0.8154.113, isolated Chrome profile and MCP process
  per attempt, task-scoped admission. Three models in schedule order were
  Jev 1.16.0, GPT-6 Luna and Gemini Decision 2. For zero-based site and model
  indices, rotate AVWX left by their sum modulo four, then reverse the order
  for round two. Use [site order](names.json). Each quartet shares a task,
  model and round. No started attempt was replayed.
* English goals used visible captions, no HTML identifiers, empty `values`,
  a route check and a visible body check. Each new task required five distinct
  edits or four with two dependent results. Limits were 12 steps, 12 model
  calls and 60 seconds. Elapsed time covers MCP startup through clean exit.
  Accuracy counts every scheduled attempt. Cost per success includes failures.
* The private scorer used the separate `rule` in each task. It restricted
  dispatch to allowed edits, blocked page network access before edits,
  checked document and node identity, required a changed dependent result,
  checked final selections and preserved controls, and required a verified
  terminal result and artifact. No submissions or post-lock leaks were recorded.
  The pilot covers native selects with local dependencies. The scorer can
  reject wrong actions that an unguarded implementation might send.
* FreeToolPoint and Aeroplanimetry timed out in all 48 starts. WS Form and
  Pizza Universe lost five other starts before a provider call. Thus 33 of 35
  sites reached a model. One additional start failed locally at the proxy.
  The matched sensitivity slice removes the entire quartet if any arm sent
  zero calls. The primary result retains all 54 zero-call attempts.
* **Reservation incident.** The 745th completed attempt, Jev on FillTools in
  round two with B8, hit the $0.25 conservative cap while two other calls had
  outstanding reservations. One request reached the proxy, zero reached the
  provider. After reconciling 747 starts, 747 results and 1,818 receipts, the
  last 93 ran serially in descending per-call reserve order. Within-quartet
  order was preserved. On the 186 complete quartets before the switch, B7/B8
  medians were 6.411/6.435 s. On 21 complete quartets afterwards they were
  5.218/5.235 s. Three quartets straddled the switch.
* The original audit matched all 2,056 transmitted calls to receipts.
  Total API equivalent was $0.191268381. The conservative ledger doubled
  Jev's rate and reserved full request bounds, peaking at $0.245820460.
  The historical input rates per million tokens were $0.021 for Jev,
  $0.100 for Gemini, and $0.100 for Luna with $0.010 for cache reads and
  $0.125 for writes. These figures do not measure subscription charges.

The predeclared continuation checks passed. Both interventions ran, the three
target sites improved in aggregate, neither cohort nor either protected site
lost accuracy, all calls were accounted for and the audit found no false
successes. Median time, total calls and cost per success were each at most
105% of B7. These checks authorize further evaluation only.

## Recheck offline

From this directory, with Node 20+ and shasum, run

```sh
shasum -a 256 -c SHA256SUMS
node verify.mjs
```

Open the local HTML file in a browser for site, model, cohort and metric filters.
The CSV preserves completion order. Durations are microseconds and amounts are
billionths of a US dollar. `calls` counts transmissions and `reported_calls`
includes the one local refusal. The last five columns count B8 events.
The outcome column summarizes a failure and is not a full action history.

The verifier checks unique assignments, mirrored order, event constraints,
token arithmetic, dashboard agreement and matched outcomes. The public
projection excludes credentials, traces, per-call identifiers, raw requests,
host timings and private ledger entries. It supports recalculation of the
reported measures. It cannot independently repeat the original browser audit,
certify provider billing or reconstruct a historical website.

### Restore the research source

The benchmark base was `7c9e4dfa6c6ad06e075388c73cf72a19ece823d2`.
The PR base was `264ddf25f2147e276356045b6020443bfe58de18`. In a checkout
with that PR base available, run

```sh
sh reference/restore.sh
```

The script prints a new temporary directory. It reconstructs only the build
inputs, applies the three-file [baseline delta](reference/baseline.patch),
checks those hashes, applies the [research patch](reference/experiment.patch)
and checks all 14 measured source files. Empty context lines in the stored
patches were normalized. The restored file contents match the original hashes.
Both patches are archival. Applying them to a working product branch would
also introduce experimental navigation changes and the benchmark scorer.

From the printed directory, with Rust 1.100.1 and a populated Cargo cache, run

```sh
cargo fmt --all -- --check
cargo test --release --offline --locked --lib -- task_runner:: form_network_
```

The restored snapshot passed 141 targeted tests, with 12 ignored and 325
filtered out. These commands require local loopback access and make no paid
calls. The live harness, provider credentials and binary are excluded. A new
live evaluation requires its own fixed manifest, budget and preflight.
The original B8 manifest SHA-256 was
`6e53d3de085f63cb7029360f32e9d39208da8a83485f080523f3203dbd83e50a`.
