# Post-action find on local pages

This comparison runs the real stdio server and an isolated Chrome. A scripted HTTP provider reads the actual choices and page projection. It has no access to fixture answers. Its token counts are fixed sentinels. This test measures the number and size of requests needed by that policy. **It cannot establish token savings, cost or success rates for a hosted model.**

Build an instrumented binary separately from the release build. Set `DECISION_BROWSER_CHROME` to the installed Chrome executable, and choose a new output directory for every run.

```sh
cargo build --locked --bin decision-browser --features find-benchmark
node scripts/find-benchmark.mjs --mode fixture --out target/find-smoke
node scripts/find-verify.mjs target/find-smoke --self-test
```

The default smoke test uses one shipping task, three arms and one round. Add `--rounds 2` for the other price and a different button order. Run the full local schedule with `--cases all --rounds 3`. This means 36 fixture variants × 3 rounds × 3 arms = 324 attempts with one script. For a smaller set use a comma-separated list such as `--cases delivery-0,table-1,catalog-2,guide-3,screen-4,noise-5`. Use `--seed` to select a schedule before running. To repeat a manifest exactly, use `--manifest target/find-smoke/manifest.json` with a new `--out` directory and the same build. The driver rejects a changed manifest. `--binary` selects an alternative path to the instrumented build.

| Arm | Input after the first action |
|---|---|
| A | Original viewport without `find` |
| B | Search limited to visible text ranges in that viewport |
| C | Search the loaded document, including offscreen text |

The measurement feature enables arm B only in this local build. The driver starts a fresh server and isolated browser for each attempt. It sets an explicit local endpoint without inheriting provider credentials. A single page address is used throughout the schedule. Each triple shares the page, goal, answer rule and budgets. The driver varies the order across the six permutations. A checkbox reveals the contents and opens a fixed panel. The scripted provider can scroll in search of a fact. The page sends native changes to an independent server that validates the selection and updates the completion marker. A pass requires a verified result with one disclosure and one correct choice, a matching transport ledger and no extra action. Static offscreen targets require the fact in the second C request and at least one scroll in A and B. The screen and noise controls check visible facts and missing or misleading terms.

The output includes the schedule and build hashes in `manifest.json`, browser and task results in `attempts.jsonl`, paired transport events and independent HTTP measurements in `calls.jsonl`, and native input events in `oracle.jsonl`. The verifier recomputes `summary.json` and `report.md`, checks checksums, verifies the first request is identical within each triple, and checks the actual fact location against the transport log. `--self-test` rejects corrupted evidence and a wrong initial choice followed by correction. The summary keeps failed and unverified attempts in the denominator, reports calls spent on those attempts, and counts paired gains and losses separately from pairs where both succeeded. Missing or inconsistent transport records invalidate qualification. Interrupted output cannot pass. The journals omit raw payloads. Elapsed task time excludes MCP startup. Provider time and byte counts include each actual scripted call. Keep the benchmark binary separate from normal installations.

The fixture variants share templates. Do not treat them as independent samples of websites. A hosted comparison requires its own authorized budget, pinned providers, additional independent scenarios, complete API usage and paired analysis of successes and failures. The local command cannot invoke that campaign.
