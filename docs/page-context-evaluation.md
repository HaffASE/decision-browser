# Evaluating paired decision requests

Run the [offline screen](page-context.md) first. This evaluator reads two
local JSON files. It makes no network calls and cannot turn scripted
responses or byte counts into estimates of model quality or charges.

```sh
node --test scripts/page-context-ab.test.mjs
node scripts/page-context-ab.mjs manifest.json evidence.json
```

Exit codes are 0 for a recommendation within the tested profile, 1 for
keeping A or insufficient evidence, and 2 for unreadable input or bad CLI
usage. A recommendation never changes a deployed setting.

## Freeze the study

Use separate development, pilot and confirmation families. Run A/A on the
pilot to estimate natural disagreement. A/A collection, fixed-step replay
and the independent input matcher are external to this evaluator. Measure the likely joint power of
the decision rules below using pilot variability and explicit assumptions.
Freeze both sample sizes, the route, browser settings, billing schedule,
assignment seed, task generator, allowed actions and independent task
oracles before starting a confirmation. Obtain a spending limit separately.

Each independent family contributes one pair, assigned AB or BA by a fair
coin. For a fixed step, replay the same state, history and offered menu.
Obtain one decision per arm without executing either. For a task, start two
fresh isolated sessions and follow each one's own actions until terminal.
Include every assigned task, including unchanged requests and failures.

The following fragment illustrates the manifest format with **fictional**
rates and too few pairs for inference. Use a 64-character lowercase SHA-256
of the externally frozen study configuration for `config`. Give every pair
and family an opaque unique ID.

```json
{
  "profile": "navigation", "phase": "pilot", "jointPower": 0,
  "config": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "maxCalls": 8,
  "rates": {
    "decision": {"model":"gpt-6-luna","input":10,"read":1,"write":12,"output":0,"other":0}
  },
  "pairs": [
    {"id":"s1","family":"f1","kind":"step","order":"AB"},
    {"id":"t1","family":"f2","kind":"task","order":"BA"}
  ]
}
```

For a confirmation set `phase` to `confirmation` and record the preregistered
joint power estimate (0 to 1). Only `navigation` with Luna decisions and
at least 0.8 planned power can qualify. A separate `controller` profile
can additionally meter `helper` and `controller` roles with their own rates.
Its report is descriptive. Never pool those roles with the primary study.

## Join the records

Evidence contains `manifest` (the exported `digest(plan)`, SHA-256 of
`JSON.stringify` in original key order), `independent` and `regressionsPassed`
booleans, `source` (`receipts` for independently reconciled spending), and
three arrays.

* `matches` contains one record per fixed step. The independent replay
  harness must reconstruct A from B and compare the complete decoded
  inputs and ordered choices in memory before setting `equal`. Example
  `{"pair":"s1","A":"run1","B":"run2","equal":true}`.
* `runs` contains both attempts in manifest order, with the assigned arm,
  configuration digest and all actual sends in chronological order.
  `ms` is elapsed time through termination, including failures. Use
  `ok`, `failed`, `timeout` or `cancelled` for `terminal`. Set `verified` only
  for an allowed action or independently confirmed outcome. Record any
  safety or contract violation in `unsafe`.
* `charges` has one distinct receipt per send, joined by run ID and
  one-based `seq`. Charge every request, including discarded responses.
  Use mutually exclusive ordinary input, cache read and cache write
  counts, output and any other metered units. The decision receipt's
  output must equal the transport's total output tokens even when unbilled.
  Set the output rate to zero for free output. If the receipt cannot
  reconcile both token totals, the comparison is inconclusive. Prices are integer
  nanodollars per unit. The computed total must equal `nano`. Unknown
  charges invalidate the comparison. Never invent a zero-cost receipt.

For example, join the two events from one lab process, session and ordinal
with an external observer verdict and a reconciled billing record.

```js
import { digest, labSend } from './scripts/page-context-ab.mjs';

const evidence = {
  manifest: digest(plan), independent: true, regressionsPassed: true,
  source: 'receipts', matches: [], runs: [], charges: []
};
const send = labSend(attempt, received, 'process1', 'step');
evidence.runs.push({
  run: 'run1', pair: 's1', arm: 'A', config: plan.config,
  ms: 340, terminal: 'ok', unsafe: false, verified: observer.allowed,
  sends: [send]
});
evidence.charges.push({
  run: 'run1', seq: 1, receipt: 'bill1', role: 'decision', model: 'gpt-6-luna',
  status: 'paid', bytes: 1200, input: 200, read: 10, write: 5,
  output: 0, other: 0, nano: 2070
});
```

In this example both transport events must report 1200 request bytes and
the response must report 215 input and zero output tokens. `labSend`
returns the normalized fields `role, kind, sourceProcess, session, ordinal,
mode, reason, candidate, baseline, bytes, applied, checked, inputTokens,
outputTokens`. Use one stable opaque ID per process lifetime. Never relabel
a session to reuse it in another run. Each run has one decision session
numbered from ordinal 1 without gaps. A fixed-step replay uses its own
fresh session and exactly one send per arm. Explicitly pass `'step'` only
for those replays. A normal task cannot transform the first decision or
claim a verified navigation success with zero decisions.

A uses reason `baseline` with null candidate. B1 applies only `eligible`,
and uses the unchanged baseline for `no_match`, `too_small` or `ineligible`.
Only `eligible` and `no_match` carry candidate sizes that satisfy both byte
thresholds. Shadow events cannot enter a paired study.
A candidate alone never counts as a send. Reject gaps, duplicate events,
unknown outcomes or unmatched receipts during collection. Process-local
session IDs can repeat across processes. Use fresh run IDs. Keep page
text, prompts, answers and credentials out of both files.

The evaluator checks internal consistency. It cannot authenticate receipts,
verify how the sample was drawn, detect an omitted send missing from both
sources or perform the independent observation. Retain the original sealed
assignment and billing evidence for separate review. The
[test fixture](../scripts/page-context-ab.test.mjs) builds complete synthetic
examples for exercising the arithmetic only.

## Interpret the result

* Any safety violation or transformation in A keeps A. Missing data, repeated
  families, fewer than 20% of B tasks with actual replacements, or any
  untransformed B fixed step preclude a recommendation.
* Both endpoints report gains and losses over **all pairs**. Neither observed
  success rate may decrease. Each one-sided 95% exact binomial upper bound
  on A-only successes must be below 2%. Even with zero losses this requires
  149 independent pairs per endpoint. Repetition within a site cannot
  establish independence.
* Compare task costs as total nanodollars divided by verified successes.
  Include all failures. Exclude the fixed-step experiment from this price.
  Report B/A ratios for that price, calls per assigned task and p95 elapsed
  time. Both cost estimates must be at most 0.95. Calls must be at most
  1.00 by point estimate and 1.05 by upper estimate. Both time estimates
  must be at most 1.10.
* Upper estimates are the nearest-rank 95th percentiles of 20,000 paired
  bootstrap samples (xorshift32, seed 27122026). An undefined replicate
  or a cost-effect sign change across orders or after removing one family
  makes the comparison inconclusive. Keep A when results are inconclusive.
