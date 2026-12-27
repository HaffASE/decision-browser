# Evaluating paired decision requests

The [offline screen](page-context.md) stopped B1 before a paid pilot.
The [evaluator](../scripts/page-context-ab.mjs) is available for synthetic
tests and independently supplied evidence from future studies. It reads
local JSON files and makes no network calls. The browser does not collect
live experiment records. Scripted decisions and byte counts cannot
establish model quality or charges.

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
and the independent input matcher are external to this evaluator. Estimate
the joint power of the decision rules below using pilot variability and
explicit assumptions.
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
It covers a single `browser_run` per task arm and still requires a bank of
paired fixed steps. This diagnostic profile does not support multi-session
controllers or a full WebVoyager evaluation. Keep it separate from the
primary navigation study.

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

The pure importer `labSend(attempt, received, sourceProcess, kind)` joins
two synthetic or independently supplied `page_context` records. Both
must agree on session, ordinal, mode, baseline and candidate sizes,
request bytes, transformation and reason. The response supplies input
and output token counts. See the [test fixture](../scripts/page-context-ab.test.mjs)
for complete examples of the event fields and evidence format.

Use one stable opaque ID per process lifetime. Never relabel
a session to reuse it in another run. Each run has one decision session
numbered from ordinal 1 without gaps. A fixed-step replay uses its own
fresh session and exactly one send per arm. Explicitly pass `'step'` only
for those replays. A normal task cannot transform the first decision or
claim a verified navigation success with zero decisions.

A uses reason `baseline` with null candidate. B1 applies only `eligible`,
and uses the unchanged baseline for `no_match`, `too_small` or `ineligible`.
Only `eligible` and `no_match` carry candidate sizes that satisfy both byte
thresholds. Shadow events cannot enter a paired study.

The importer checks a conservative 719-byte minimum for Luna decisions.
The current [codec](../src/provider.rs) uses 523 bytes with a one-byte goal,
empty URL, text, history and choices. The three standard menu entries add
231 bytes, with a 35-byte allowance for the shortened DONE description.
For a candidate, at least one prefix of 5–32 labels totaling 250–4096 bytes
must explain the savings after the marker and nested JSON escaping.
The candidate must still fit those labels in the click descriptions, the
ordinary menu, URL, marker and a nonempty suffix. This applies even to
unsent `no_match` candidates. These size checks cannot establish the actual
contents of a request.

A candidate alone never counts as a send. Reject gaps, duplicate events,
unknown outcomes or unmatched receipts during collection. Process-local
session IDs can repeat across processes. Use fresh run IDs. Keep page
text, prompts, answers and credentials out of both files.

The evaluator checks internal consistency. It cannot authenticate receipts,
verify how the sample was drawn, detect an omitted send missing from both
sources or perform the independent observation. Retain the original sealed
assignment and billing evidence for separate review.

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
