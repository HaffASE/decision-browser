# Action readiness after fill and select

**Decision · blocked on macOS.** [Candidate B](validation.md#builds-and-scope)
passed the Linux comparison. On Mac, one task in 340 stopped after the
input, before either requested result arrived. A previous complete Mac
run under load also missed two p95 limits. Both runs are retained. Ordinary
builds use the original wait strategy as of `8787e8a`. The four changes
remain available together in Rust unit and diagnostic test builds.

| Main comparison | macOS | Linux |
| --- | ---: | ---: |
| Successful A → B attempts | 340 → 339 | 340 → 340 |
| Useful first observations A → B | 240 → 339 | 240 → 340 |
| Paired successes / scheduled | 339 / 340 | 340 / 340 |
| HTTP requests = recorded calls, all attempts A → B | 800 → 699 | 800 → 700 |
| Decision requests A → B | 780 → 679 | 780 → 680 |
| Text requests A → B | 20 → 20 | 20 → 20 |
| Pairs with any call increase | 0 | 0 |
| HTTP, paired successes only A → B | 797 → 698 | 800 → 700 |
| Fewer calls / equal calls, paired successes | 99 / 240 | 100 / 240 |

The [missing result](validation.md#incomplete-observation-in-the-repeat)
was a G3-reverse case with two overlapping GETs scheduled to complete in
reverse order. Both were cancelled. There was one fill and no replay.
The failed attempt and its A counterpart
are included in total requests and excluded from paired latency. Comparing
successful pairs alone cannot qualify a candidate with a lost success.
The application used real HTTP to a local deterministic adapter. External
model calls were zero. The result does not establish how a live model will
choose actions on other sites.

## What changed in the measured candidate

- **P1.1** reuses one completed 150 ms network interval once, only with a
  stable visible result linked to the field that changed.
- **P1.2** accounts for main-frame Fetch and XHR reads during the action.
  Ambiguous or pending GETs keep both ordinary windows. An advisory wait
  may continue up to 1,000 ms from dispatch for a linked result.
- **P1.3** starts counting network quiet time when input completes, including
  UI polling. Required traffic can invalidate this credit.
- **P1.4** checks the document, network revision and public state locally.
  A race can use one shared reread. No new decision, input or extra budget
  is granted by this check.

The [mechanism measurements](validation.md#mechanism) isolate the two
timing changes. [Safety controls and full-suite results](validation.md#safety-and-regressions)
include the original platform failures. See the
[fixtures](../../browser-scenarios.md#action-readiness-ab) and
[acceptance procedure](../../verification.md#action-readiness-acceptance).

## How to read the tables

For each of the 17 variants, the sides alternate AB and BA over 20 rounds.
L runs from the local response choosing the action to the first subsequent
decision request containing the expected public result. For generated
input the clock starts at the response from the text endpoint. A positive
saving means faster. Changes are medians of per-pair B/A − 1. A negative
change means faster. Median, p95 (nearest rank) and maximum values are
shown separately for A → B in ms. Wins count strict improvements in L.
Task time covers the MCP task through its result. Startup, shutdown,
time to the first decision, full task statistics and every recorded pair
are linked below.

F cases require a paired median saving of at least 100 ms and at least
15% improvement. Their p95 allowance is 50 ms. The other cases allow at
most 5% median regression and 100 ms p95 growth. N2 also has to stay
within 100 ms of B's F1 p95 and N3 within 650 ms. The task limit is +5%
for every case. Every F and G result is required on the first decision.
One lost result or an increase in any call count in any pair blocks release.

## macOS · 20 scheduled pairs per row

G3-reverse has 19 timed pairs. Both first-useful counts use all 20 attempts per side.

| Case | First useful A → B | L median, ms | Paired saving, ms | L change | L p95, ms | L max, ms | B wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| F1 | 20 → 20 | 316.6 → 177.8 | 140.3 | −44.29% | 328.4 → 195.0 | 336.5 → 199.4 | 20 | −12.83% |
| F2-0 | 20 → 20 | 318.5 → 170.7 | 147.9 | −46.40% | 329.0 → 186.5 | 329.9 → 266.3 | 20 | −13.41% |
| F2-120 | 20 → 20 | 445.4 → 175.0 | 270.1 | −60.81% | 452.2 → 186.4 | 452.4 → 197.5 | 20 | −19.99% |
| F3 | 20 → 20 | 342.1 → 166.5 | 175.5 | −51.59% | 406.0 → 176.9 | 412.0 → 177.8 | 20 | −17.00% |
| G1 | 0 → 20 | 976.9 → 763.0 | 213.3 | −21.89% | 989.6 → 780.5 | 990.9 → 780.8 | 20 | −10.93% |
| G2 | 0 → 20 | 974.9 → 764.6 | 214.6 | −21.92% | 986.2 → 773.6 | 996.3 → 778.5 | 20 | −11.15% |
| G3 | 0 → 20 | 976.3 → 820.4 | 155.1 | −15.87% | 986.5 → 833.7 | 993.5 → 836.6 | 20 | −9.49% |
| G3-reverse | 0 → 19 | 975.4 → 812.5 | 160.9 | −16.42% | 1162.7 → 834.5 | 1162.7 → 834.5 | 19 | −9.32% |
| G4 | 20 → 20 | 317.5 → 327.6 | -9.5 | +2.99% | 324.7 → 338.0 | 327.3 → 359.1 | 3 | +3.47% |
| G5 | 0 → 20 | 781.1 → 460.2 | 322.3 | −41.06% | 809.1 → 477.2 | 840.6 → 477.7 | 20 | −20.72% |
| G6 | 20 → 20 | 317.7 → 326.5 | -6.6 | +2.09% | 325.5 → 334.8 | 327.6 → 340.1 | 4 | +1.23% |
| N1 | 20 → 20 | 366.1 → 364.9 | -1.3 | +0.35% | 375.6 → 373.7 | 376.4 → 379.7 | 9 | +1.64% |
| N2 | 20 → 20 | 317.4 → 172.3 | 145.9 | −45.69% | 325.0 → 184.6 | 326.5 → 185.4 | 20 | −11.66% |
| N3 | 20 → 20 | 319.3 → 323.7 | -6.0 | +1.92% | 330.0 → 330.6 | 535.2 → 331.6 | 5 | −1.55% |
| C1 | 20 → 20 | 332.2 → 187.0 | 144.6 | −43.58% | 342.3 → 201.8 | 344.6 → 398.5 | 19 | −10.48% |
| C2 | 20 → 20 | 339.8 → 337.3 | 2.0 | −0.65% | 359.4 → 351.8 | 379.2 → 354.7 | 11 | −1.67% |
| C2-spa | 20 → 20 | 748.7 → 751.3 | 1.4 | −0.18% | 768.3 → 766.1 | 793.1 → 781.9 | 12 | +1.43% |

## Linux · 20 scheduled pairs per row

| Case | First useful A → B | L median, ms | Paired saving, ms | L change | L p95, ms | L max, ms | B wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| F1 | 20 → 20 | 327.0 → 186.5 | 140.0 | −42.81% | 329.6 → 189.8 | 331.6 → 190.7 | 20 | −19.11% |
| F2-0 | 20 → 20 | 327.1 → 185.8 | 141.4 | −43.20% | 330.7 → 189.0 | 333.3 → 189.4 | 20 | −17.78% |
| F2-120 | 20 → 20 | 452.2 → 184.4 | 268.1 | −59.24% | 457.6 → 187.5 | 457.6 → 188.7 | 20 | −29.99% |
| F3 | 20 → 20 | 350.9 → 180.6 | 172.7 | −48.80% | 356.8 → 183.3 | 359.8 → 185.1 | 20 | −20.63% |
| G1 | 0 → 20 | 987.3 → 779.6 | 205.6 | −20.86% | 996.1 → 794.8 | 999.9 → 795.0 | 20 | −15.15% |
| G2 | 0 → 20 | 985.3 → 781.8 | 202.5 | −20.54% | 990.7 → 793.3 | 992.3 → 793.6 | 20 | −14.22% |
| G3 | 0 → 20 | 986.3 → 835.5 | 152.9 | −15.48% | 994.2 → 847.7 | 1001.1 → 849.6 | 20 | −10.34% |
| G3-reverse | 0 → 20 | 989.7 → 831.1 | 159.7 | −16.11% | 994.0 → 841.9 | 995.2 → 847.0 | 20 | −11.40% |
| G4 | 20 → 20 | 326.1 → 339.3 | -13.0 | +4.01% | 329.7 → 343.3 | 330.8 → 350.6 | 1 | +0.66% |
| G5 | 0 → 20 | 793.3 → 481.0 | 313.2 | −39.59% | 798.3 → 488.5 | 812.8 → 489.2 | 20 | −25.99% |
| G6 | 20 → 20 | 326.8 → 338.6 | -12.6 | +3.87% | 329.6 → 341.8 | 331.8 → 344.3 | 0 | +0.88% |
| N1 | 20 → 20 | 373.7 → 376.2 | -1.7 | +0.46% | 377.1 → 380.1 | 378.5 → 381.1 | 6 | +0.22% |
| N2 | 20 → 20 | 326.4 → 187.0 | 139.3 | −42.69% | 329.4 → 189.1 | 333.8 → 189.8 | 20 | −18.24% |
| N3 | 20 → 20 | 327.6 → 341.3 | -13.3 | +4.06% | 336.0 → 343.4 | 340.2 → 343.5 | 0 | +0.47% |
| C1 | 20 → 20 | 337.3 → 194.6 | 143.7 | −42.53% | 339.6 → 197.3 | 341.9 → 197.7 | 20 | −18.04% |
| C2 | 20 → 20 | 339.0 → 336.5 | -0.1 | +0.03% | 342.6 → 342.5 | 344.2 → 342.8 | 10 | −2.22% |
| C2-spa | 20 → 20 | 750.3 → 752.4 | -2.3 | +0.31% | 759.1 → 754.7 | 760.2 → 755.8 | 9 | +0.89% |

## UI controls · 10 pairs per row per reference

The historical reference uses the original ratios of separate medians. Autocomplete and delayed menu must reduce browser time by at least 10%. Each end-to-end median may increase by at most 5%. The current A comparison uses median paired changes, with a 5% ceiling on both times in every case. The Rust example always applies the historical rule to its own summary. Only the historical comparison uses that summary for acceptance.

| OS | Case | Historical browser | Historical end-to-end | Current browser | Current end-to-end |
| --- | --- | ---: | ---: | ---: | ---: |
| macOS | counter | −49.13% | −38.35% | +0.10% | +1.16% |
| macOS | autocomplete | −43.89% | −31.91% | +0.31% | −1.36% |
| macOS | delayed_menu | −49.51% | −36.01% | +0.69% | +0.21% |
| macOS | loading_overlay | −48.34% | −35.58% | +0.03% | +1.58% |
| macOS | background_stream | −29.86% | −21.42% | +0.04% | −0.19% |
| Linux | counter | −48.38% | −42.93% | +0.15% | −1.09% |
| Linux | autocomplete | −43.17% | −36.69% | +0.24% | +1.37% |
| Linux | delayed_menu | −49.22% | −42.33% | +0.18% | +0.70% |
| Linux | loading_overlay | −47.59% | −40.86% | −0.11% | −0.17% |
| Linux | background_stream | −27.71% | −23.71% | +0.44% | +0.57% |

All four UI comparisons passed their respective thresholds with 100
verified samples each and no model requests. The original Rust summary
for current A is false on both systems because it also requests a further
10% speedup on paths where the candidate does not opt in.

## Evidence and release decision

| Evidence | macOS | Linux |
| --- | --- | --- |
| Frozen manifest and binary digests | [Manifest](macos/frozen.json) · [Builds](macos/builds.json) | [Manifest](linux/frozen.json) · [Builds](linux/builds.json) |
| Main comparison | [Summary](macos/ab/summary.json) · [Attempts](macos/ab/attempts.jsonl) · [Calls](macos/ab/calls.jsonl) · [Events](macos/ab/events.jsonl) | [Summary](linux/ab/summary.json) · [Attempts](linux/ab/attempts.jsonl) · [Calls](linux/ab/calls.jsonl) · [Events](linux/ab/events.jsonl) |
| Original UI samples | [Historical](macos/historical.json) · [Current](macos/current.json) | [Historical](linux/historical.json) · [Current](linux/current.json) |
| Controls after restoring prior behavior | [A/A](macos/rollback-aa/summary.json) · [A vs rollback](macos/rollback-smoke/summary.json) | [A/A](linux/rollback-aa/summary.json) · [A vs rollback](linux/rollback-smoke/summary.json) |

Independent review approved the scope of the fallback. In the
[post-switch checks](validation.md#verification-after-restoring-the-original-path),
both ordinary builds matched A on calls and first-result usefulness in
each of the 17 cases on both systems. The
[qualification record](validation.md) separates earlier failed campaigns,
the two full test suite failures, diagnostic traces and the individual
acceptance checks. A future change must explain the cancelled requests
and repeat qualification on both platforms before enabling the path.

From the project root, run the archive check with Node.js.

```sh
node docs/benchmarks/2026-12-27-action-readiness-p1/verify.mjs
```

A complete check prints `Archive checks complete`, then reports
`BLOCKED macos/ab` and exits 1. This is intentional. The original loss
of a result still prevents release. An assertion, digest error or missing
file before that message means archive verification did not complete.
