# Why the experiment converged on B8

[Back to the matched B8 results](README.md) · [Port and test plan](IMPLEMENTATION.md)

The [WebMCP article](https://blog.master.dev/webmcp-make-agents-cheaper-faster-and-more-accurate/)
motivated a question. How much of the gain comes from selecting a meaningful
operation once, and how much depends on a participating site providing a tool?
The first comparison separated those factors. Later ones focused on a DOM
implementation for ordinary sites.

These are separate experiments on 24 December 2026. Each comparison below
lists arms in the same order in every column. Read each row horizontally.
Sites, load, control runs and sample size changed between rows. Earlier
aggregates were transcribed after checking the source reports and their
offline verifiers. Only the final series has attempt-level data in this PR.

| Trial and arms | Median seconds | API equivalent in USD | Calls | Verified per arm |
|---|---|---|---|---|
| Five local scenarios · A / B / C | 13.690 / 12.079 / 8.219 | .030726116 / .015934167 / .015934167 | 600 / 324 / 324 | 45 / 45 / 45 of 45 |
| Five public forms with keyed values · A / B | 10.495 / 9.597 | .018234002 / .004675598 | 113 / 30 | 21 / 28 of 30 |
| Five public forms with text goals · A / B | 5.999 / 6.189 | .012877992 / .012877992 | 66 / 66 | 21 / 21 of 30 |
| Five sites · A / B / B2 | 8.320 / 8.064 / 8.025 | .012877992 / .012877992 / .008435746 | 66 / 66 / 54 | 21 / 21 / 24 of 30 |
| Ten sites · A / B2 / B3 | 7.517 / 7.573 / 7.276 | .018340376 / .012612938 / .010923272* | 144 / 116 / 98 | 45 / 50 / 55 of 60 |
| Fifteen sites · A / B3 / B4 | 7.522 / 7.529 / 7.963 | .024053786 / .017289590 / .021754275 | 199 / 168 / 178 | 58 / 68 / 57 of 90 |
| Twenty sites · A / B3 / B5 | 6.738 / 6.388 / 6.436 | .026777490 / .019886208 / .012810882 | 236 / 209 / 200 | 89 / 98 / 111 of 120 |
| Twenty-five sites · A / B3 / B5 / B6 | 5.770 / 5.560 / 5.777 / 5.874 | .032665608 / .025191515 / .019957409 / .020165131 | 358 / 311 / 325 / 328 | 110 / 118 / 137 / 141 of 150 |
| Thirty sites · A / B5 / B6 / B7 | 6.530 / 6.403 / 6.665 / 6.769 | .037853106 / .024205568 / .024439688 / .024784733 | 399 / 385 / 397 / 392 | 124 / 144 / 146 / 149 of 180 |
| Thirty-five sites · A / B6 / B7 / B8 | 5.998 / 6.425 / 6.401 / 6.372 | .057319422 / .044386982 / .043779600 / .045782377 | 501 / 528 / 506 / 521 | 139 / 167 / 164 / 174 of 210 |

\* B3's ten-site cost omits one unpriced Jev HTTP 529. The failed attempt
remains in the accuracy denominator. The local ABC run used `9503f65`,
three models and three repeats. The public comparisons used `7c9e4df`,
three models and two mirrored rounds.

## What to retain

1. **A, B and C.** Standard DOM operations were the control. B let the
   model select multiple related changes in one decision while dispatching
   each edit separately. C used tools supplied by the local test sites.
   B and C made equally many model calls. Site cooperation affected elapsed
   time. The five public keyed forms confirmed that grouping can help.
2. **Natural goals.** With no keyed values B offered no group. An exploratory
   caption-based variant offered 12 groups, selected four and reset all four
   when the form changed. It scored 22/30 in 66 calls. Binding to fresh
   state after an edit became the central problem.
3. **B2 and B3.** Queue intents, re-resolve the next option from live
   controls and allow a validated remaining sequence. B2 regressed on
   BikeCalc. Much of B3's improvement came from FreeToolPoint and Kinsu.
   Preserve negative tests for changing peers and duplicate options.
4. **B4 was rejected.** Broad context rejection discarded valid groups.
   Across 18 affected attempts B3 achieved 18 successes in 22 calls,
   B4 eight in 48. No public attempt took the proposed scroll. Keep this
   as a regression case when tightening checks.
5. **B5 branched from B3.** Focus the menu and use narrower conflict
   checks and scroll hints. On the five added sites it scored 28/30
   against 30/30 for A and B3. Track cohort losses separately from gains.
6. **B6 and B7.** Suggest the next unambiguous choice. B6 improved
   accuracy but missed its call target by three. B7 limited repeated
   passive actions after an unchanged observation. Its call savings
   concentrated in two Jev runs on W3Schools.
7. **B8.** Offer an earlier viewport inspection and one bounded return
   to the full select menu. Preserve both as independently switchable
   hypotheses for the next study. The new sites supplied no exposure to
   either mechanism.
