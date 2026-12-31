# Post-action find on local pages

This comparison runs the real stdio server and an isolated Chrome. A scripted HTTP provider reads the actual choices and page projection. It has no access to fixture answers. Its token counts are fixed sentinels. This test measures the number and size of requests needed by that policy. **It cannot establish token savings, cost or success rates for a hosted model.**

Run from a clean checkout. The driver builds the instrumented binary with Cargo using the lockfile and the `find-benchmark` feature. Set `DECISION_BROWSER_CHROME` to the installed Chrome executable, and choose a new output directory for every run.

```sh
node scripts/find-benchmark.mjs --mode fixture --out target/find-smoke
node scripts/find-verify.mjs target/find-smoke --self-test
```

The default smoke test uses one shipping task, three arms and one round. Add `--rounds 2` for the other price and a different button order. Run the full local schedule with `--cases all --rounds 3`. This means 36 fixture variants × 3 rounds × 3 arms = 324 attempts with one script. For a smaller set use a comma-separated list such as `--cases delivery-0,table-1,catalog-2,guide-3,screen-4,noise-5`. Use `--seed` to select a schedule before running. To repeat a manifest exactly, use `--manifest target/find-smoke/manifest.json` with a new `--out` directory and the same build. The driver rejects a changed manifest. The manifest records the Git revision, working tree status, source digest, executable hash and hashes of the measurement scripts. The verifier compares these with the checkout containing the scripts and `target/debug/decision-browser`. Keep results in an ignored directory or outside the checkout.

For offline verification with the original scripts, pass independently recorded `--revision COMMIT --sha256 BINARY_SHA256` or `--revision COMMIT --binary PATH` to the verifier. Pins copied from the report itself provide no independent check. A dirty run or an externally supplied driver `--binary PATH` requires the verifier's `--diagnostic` flag and cannot qualify a build.

| Arm | Input after the first action |
|---|---|
| A | Original viewport without `find` |
| B | Search limited to visible text ranges in that viewport |
| C | Search the loaded document, including offscreen text |

The measurement feature enables arm B only in this local build. The driver starts a fresh server and isolated browser for each attempt. It sets an explicit local endpoint without inheriting provider credentials. A single page address is used throughout the schedule. Each triple shares the page, goal, answer rule and budgets. The driver varies the order across the six permutations. A checkbox reveals the contents and opens a fixed panel. The scripted provider can scroll in search of a fact. The page sends native changes to an independent server that validates the selection and updates the completion marker. Task success requires a verified result with one disclosure and one correct first choice. Protocol qualification also checks the ledger and expected sequence. A correct choice after unexpected scrolling still counts toward success and fails qualification. Scroll and wait counts reflect proposals. Terminal diagnostics use bounded stage and error labels. Static offscreen targets require the fact in the second C request and at least one scroll in A and B. The screen and noise controls check visible facts and missing or misleading terms.

The output includes the schedule and build hashes in `manifest.json`, browser and task results in `attempts.jsonl`, paired transport events and independent HTTP measurements in `calls.jsonl`, and native input events in `oracle.jsonl`. The verifier recomputes `summary.json` and `report.md`, checks checksums, verifies the first request is identical within each triple, and checks the actual fact location against the transport log. `--self-test` rejects corrupted evidence and a wrong initial choice followed by correction. The summary keeps failed and unverified attempts in the denominator, reports calls spent on those attempts, and counts paired gains and losses separately from pairs where both succeeded. Missing or inconsistent transport records invalidate qualification. Interrupted output cannot pass. The journals omit raw payloads. Elapsed task time excludes MCP startup. Provider time and byte counts include each actual scripted call. Keep the benchmark binary separate from normal installations.

Report **Successes with fact** alongside overall success, calls and tokens.
Both success rates use all attempts as the denominator. A fact counts when
the viewport or search results contain the expected text by the first
proposed answer, including the request that produced it. Later discoveries
cannot explain that choice. With no answer, check every observation for
**Fact shown** and exclude that attempt from **Choices without fact**.
The JSON summary also reports success among attempts that showed the fact,
or null if none did. Availability alone cannot prove use of evidence.

WWS counts attempts containing two consecutive wait proposals followed by
a scroll. **Next WAIT** and **Next Scroll** count the immediate response
after the first such sequence. Other responses and attempts ending at WWS
contribute to neither column. WWSWWS counts two contiguous blocks, and an
extended cycle allows two or more waits before each scroll. These columns
include unsuccessful attempts and count each attempt once.

The fixture variants share templates. Do not treat them as independent samples of websites. A hosted comparison requires its own authorized budget, pinned providers, additional independent scenarios, complete API usage and paired analysis of successes and failures. The local command cannot invoke that campaign.

## Browser read overhead

Run the following on an idle machine with Chrome. Each size gets 30 paired
readings in alternating order after warm-up. The test reports median and p95
microseconds for a baseline read, a read with search, all subsequent search
checks through a real checkbox click and their sum. It counts the rechecks
and exercises the cancellation guard. Investigate
timeouts or a p95 increase over 50 ms before drawing a performance conclusion.
Keep the load and Chrome version with the results.

```sh
cargo test --locked --features find-benchmark --lib find_performance_paired_chrome_reads \
  -- --ignored --nocapture --test-threads=1
```

## Proposed hosted study

Obtain a separate budget and preregister independent tasks, model routes, versions, limits, seeds and thresholds. Run a disjoint pilot of 6 tasks × 3 models × 3 arms = 54 attempts to check billing data and feasibility. Exclude the pilot from the main 36 tasks (24 targets and 12 controls) × 3 rounds × 3 models × 3 arms = 972 attempts. Balance all six arm orders within each family. Reset browser and server state between attempts and hold the page, goal, checks and budgets fixed within each triple.

Report A, B and C separately for each model and task set. Use every scheduled attempt, including failures and timeouts. Measure mean provider input plus output tokens (T), mean actual requests including helpers and errors (K), and independently verified first-choice success rate (S). Report input, output and cache fields separately, avoid double counting cache and never replace missing usage with zero. Show paired wins, losses, joint successes and failures, joint-success token changes and total calls per success. Incomplete runs or usage cannot support a savings claim.

For the primary C versus A comparison, equally weight the three models' relative T and K changes and S changes in percentage points. Compute 95% intervals from 10,000 seeded bootstrap samples of whole scenarios within each family, keeping all arms, models and rounds together. On targets require T down at least 10% with its upper change bound below zero, K and calls per success no higher, S no lower with its lower change bound at least −3 points, and no T increase on jointly successful pairs. Require nonempty pairs. For each model require no K increase or S decrease on either set, and at most 5% T growth on controls. To attribute gains to coverage, compare C with B across 12 prespecified distant targets. Require better K or S without worsening the other and a correct C choice with a fact present only in C at the first shared post-action observation.

## Isolate a change

The measurement binary accepts an independent variant in addition to the
A/B/C search arm. Use the same scenarios, seeds, models, arm and budgets,
and a separate output directory per variant. Compare each change against
`baseline`. The default `wait` matches ordinary builds. Table compaction
and conditional-only reminders are experimental. Select `all` explicitly
to measure their combined behavior with wait recovery.

| Driver option | Change relative to b49704d |
|---|---|
| `--variant baseline` | Previous scroll hints, table headers and radio reminders |
| `--variant wait` | Omit a repeated idle wait during scroll recovery |
| `--variant tables` | Suppress redundant table headers in complete results |
| `--variant conditions` | Limit radio reminders to explicit conditional goals |
| `--variant all` | Enable all three changes |

The driver records the variant in the manifest, report and summary. A
separate measurement harness must pass the value to the MCP child as
`DECISION_BROWSER_FIND_VARIANT` and record it in its own manifest. Ordinary
builds ignore this variable. The variants describe behavior across providers.
For example, run Jev on both baseline and tables to measure the table change
without also changing wait handling. Run Luna on baseline and conditions
with both conditional and ordinary goals.

The scripted fixture chooses scrolling before waiting. It may never enter
the recovery sequence. Use the Chrome tests in [verification](verification.md)
to exercise wait suppression and pending responses. For model comparisons,
count whether the second idle wait was offered, actual next actions, later
wait pairs, limits, calls, tokens and verified choices with evidence.

### Why wait is the default

In the 36-scenario comparison at `7a91742`, each of the three models ran
three rounds in each search arm. Across 972 paired attempts, `wait`
increased verified choices with the target text shown from 600 to 635.
Immediate back-to-back waits after two recovery scrolls fell from 228 to
6. All six were viewport searches on `table-rain`. The next viewport
introduced a match without the target value. A changed result resets
recovery so the model can assess new evidence.

Keep the other two changes isolated for follow-up measurements.

- Jev returned UNABLE on all three `table-capacity` trials with and without
  table compaction in arm C. Test an explicit minimum capacity in a separate
  fixture while keeping the original wording as a control.
- On Luna in arm C, `conditions` achieved 81/108 verified choices versus
  78/108 for baseline. With all changes it scored 75/108. The six losses
  relative to `conditions` were on `table-stock` and `table-rain`.
  Test `tables` alone on Luna and vary row order independently of button
  order before attributing the losses to header removal.

These hosted results were collected separately from the scripted fixture.
The pages revealed static content. Use the pending-response Chrome tests
to check that actual loading still permits waiting.
