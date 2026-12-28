# First complete Linux schedule

The preflight began after the host load fell. During the focused comparisons
the one-minute load rose above 230 on the eight-core host. Two task times
missed the 5% limit. All journals are retained, including the earlier
[diagnostics under load](../loaded/README.md). A separate complete
[repeat](../../README.md) used the same frozen inputs.

The [pilot](pilot/summary.json), [observer check](overhead/summary.json),
[A/A](aa/summary.json) and [smoke test](smoke/summary.json) passed. A/A
changes in useful time were +0.49% for F1, −0.54% for F2-120 and −3.00%
for N1. [G3-reverse](g3/summary.json) produced 20/20 first useful results
on B6 and reduced local requests from 60 to 40.

## Focused comparisons

The [B4](direct/summary.json) and [A](targets/summary.json) comparisons
each used 20 complete pairs per case. Each side in each row had 20 first
useful results, 40 decisions and no generation. The base smoke verifier
checks outcomes and requests. The [archive verifier](../../verify.mjs)
additionally checks latency and records both task time misses.

| Baseline and case | Useful change | p95, ms | Task change |
| --- | ---: | ---: | ---: |
| B4 G4 | −0.002% | 470.6 → 512.7 | **+6.44%** |
| B4 G6 | −2.15% | 450.8 → 403.9 | +2.36% |
| B4 N3 | −0.13% | 405.7 → 430.6 | +4.99% |
| A G4 | +0.94% | 377.4 → 351.5 | +1.50% |
| A G6 | +0.48% | 352.1 → 351.4 | −0.29% |
| A N3 | +0.28% | 346.4 → 363.0 | **+7.40%** |

For G4 against B4, the median paired difference from task start to the
first request was +84.9 ms. The corresponding figure for N3 against A
was +72.0 ms. In both cases the task was already behind before the
adapter returned the fill. The median paired differences for the full
task were +90.8 and +83.3 ms respectively.

## Full comparison

The [17-case run](ab/summary.json) passed the original criteria. All
680 attempts succeeded. Local requests decreased from 800 to 700 and
useful first results increased from 240 to 340. No individual task
used more requests. These 340 pairs are separate from the focused runs.

| Case | Useful change | p95, ms | Task change |
| --- | ---: | ---: | ---: |
| G4 | +0.66% | 354 → 350 | +1.68% |
| G6 | +1.86% | 332 → 350 | +0.75% |
| N3 | +1.12% | 350 → 359 | +2.52% |

Both the [historical](historical.json) and [current](current.json)
UI controls passed their respective checks.
