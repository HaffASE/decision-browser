# Paired measurements

[Decision and scope](README.md) · [Linux observation timing](phases.md)

Each arrow compares the indicated baseline with B6. All times are milliseconds. First request
means the first decision request after input. Useful latency L ends when
the adapter sees the required result. A response that still shows a busy
state can arrive earlier and require another decision. Changes and savings
are medians of paired measurements. The p95 is the nearest rank on each
side. A win means a smaller L on B6. Full task time includes the whole MCP
task. Process startup and shutdown are reported separately in the journals.

## Input snapshots

Each dedicated schedule has 20 pairs per case against B4 or A. The
A full rows come from the independent 17-case comparison. Every side
had 20 useful first results in each row. HTTP counts include decisions
and text generation. Positive savings mean less waiting.

| OS, baseline and case | Pairs | HTTP | L p50 | Saving | L change | L p95 | L maximum | B6 wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [Linux B4 G4](linux/direct/summary.json) | 20 | 40 → 40 | 337.7 → 328.5 | 8.9 | −2.65% | 341.7 → 333.4 | 341.8 → 336.9 | 17 | −1.72% |
| [Linux B4 G6](linux/direct/summary.json) | 20 | 40 → 40 | 339.1 → 328.9 | 9.2 | −2.70% | 344.3 → 332.0 | 345.3 → 333.8 | 19 | −1.61% |
| [Linux B4 N3](linux/direct/summary.json) | 20 | 40 → 40 | 340.0 → 330.0 | 10.2 | −3.00% | 345.9 → 335.3 | 350.0 → 339.5 | 19 | −0.95% |
| [Linux A G4](linux/targets/summary.json) | 20 | 40 → 40 | 325.8 → 328.1 | −2.0 | +0.62% | 330.7 → 330.8 | 333.1 → 331.9 | 5 | +0.44% |
| [Linux A G6](linux/targets/summary.json) | 20 | 40 → 40 | 326.3 → 327.6 | −1.4 | +0.41% | 330.9 → 330.3 | 338.8 → 331.3 | 8 | −0.82% |
| [Linux A N3](linux/targets/summary.json) | 20 | 40 → 40 | 326.0 → 328.9 | −2.8 | +0.86% | 329.5 → 333.9 | 330.6 → 338.2 | 5 | +0.74% |
| [Linux A full G4](linux/ab/summary.json) | 20 | 40 → 40 | 325.6 → 329.6 | −3.0 | +0.92% | 332.0 → 332.9 | 335.8 → 334.1 | 5 | +0.54% |
| [Linux A full G6](linux/ab/summary.json) | 20 | 40 → 40 | 324.7 → 328.7 | −3.5 | +1.09% | 328.7 → 332.2 | 345.7 → 334.3 | 3 | +0.08% |
| [Linux A full N3](linux/ab/summary.json) | 20 | 40 → 40 | 326.0 → 330.3 | −4.3 | +1.32% | 329.5 → 333.7 | 334.2 → 336.2 | 3 | −0.20% |
| [macOS B4 G4](macos/direct/summary.json) | 20 | 40 → 40 | 321.5 → 318.0 | 2.9 | −0.91% | 329.3 → 331.3 | 341.0 → 331.6 | 14 | −0.14% |
| [macOS B4 G6](macos/direct/summary.json) | 20 | 40 → 40 | 322.3 → 317.7 | 6.2 | −1.93% | 333.2 → 325.0 | 337.6 → 326.6 | 15 | −0.85% |
| [macOS B4 N3](macos/direct/summary.json) | 20 | 40 → 40 | 322.3 → 318.1 | 4.2 | −1.30% | 330.5 → 327.5 | 331.5 → 328.8 | 15 | −0.79% |
| [macOS A G4](macos/targets/summary.json) | 20 | 40 → 40 | 315.2 → 316.1 | −0.2 | +0.07% | 321.1 → 318.8 | 321.7 → 321.0 | 9 | −1.55% |
| [macOS A G6](macos/targets/summary.json) | 20 | 40 → 40 | 315.7 → 315.9 | −0.5 | +0.15% | 320.4 → 324.3 | 321.1 → 325.2 | 9 | −1.52% |
| [macOS A N3](macos/targets/summary.json) | 20 | 40 → 40 | 315.9 → 316.8 | −0.9 | +0.28% | 321.0 → 323.1 | 321.3 → 325.9 | 8 | +0.86% |
| [macOS A full G4](macos/ab/summary.json) | 20 | 40 → 40 | 315.4 → 317.6 | −0.9 | +0.29% | 323.8 → 325.8 | 325.5 → 329.1 | 6 | −1.11% |
| [macOS A full G6](macos/ab/summary.json) | 20 | 40 → 40 | 315.8 → 316.1 | −0.6 | +0.20% | 321.1 → 328.2 | 323.2 → 331.5 | 9 | +1.09% |
| [macOS A full N3](macos/ab/summary.json) | 20 | 40 → 40 | 317.3 → 318.6 | −1.9 | +0.61% | 324.7 → 330.1 | 327.9 → 331.0 | 6 | +0.07% |

The [other Linux runs](linux/concurrent/README.md) include the task
time overruns seen under concurrent activity.

## G3-reverse

The totals for the 17-case schedule exclude the dedicated pairs.
The verifier checks the dedicated run separately.

| Series | Pairs | First useful | HTTP | First request p50 | L p50 | L p95 | L change | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [Linux dedicated](linux/g3/summary.json) | 20 | 0 → 20 | 60 → 40 | 521.6 → 822.6 | 985.9 → 822.6 | 994.8 → 841.1 | −16.73% | −10.78% |
| [Linux full](linux/ab/summary.json) | 20 | 0 → 20 | 60 → 40 | 523.1 → 821.8 | 988.7 → 821.8 | 995.1 → 830.9 | −16.77% | −11.58% |
| [macOS dedicated](macos/g3/summary.json) | 20 | 0 → 20 | 60 → 40 | 516.9 → 810.2 | 980.7 → 810.2 | 992.0 → 821.5 | −17.35% | −9.43% |
| [macOS full](macos/ab/summary.json) | 20 | 0 → 20 | 60 → 40 | 521.2 → 808.5 | 983.0 → 808.5 | 995.3 → 817.3 | −17.37% | −8.92% |

## Host and observer controls

The first three columns compare the same A executable against itself.
The last two compare observer on with observer off. Each entry uses four
pairs. The A/A limit is 5% in either direction.

[Mac pilot](macos/pilot/summary.json) · [Linux pilot](linux/pilot/summary.json) · [Mac observer](macos/overhead/summary.json) · [Linux observer](linux/overhead/summary.json) · [Mac smoke](macos/smoke/summary.json) · [Linux smoke](linux/smoke/summary.json)

| A/A | F1 | F2-120 | N1 | Observer F1 | Observer G1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [Linux](linux/aa/summary.json) | −0.24% | +0.02% | −1.63% | +0.82% | +0.47% |
| [macOS](macos/aa/summary.json) | +0.41% | +0.83% | +0.87% | −0.02% | −0.39% |

## Linux · full comparison

[Manifest](linux/frozen.json) · [Attempts](linux/ab/attempts.jsonl) · [HTTP](linux/ab/calls.jsonl) · [Events](linux/ab/events.jsonl) · [All metrics](linux/ab/summary.json)

| Case | Pairs | First useful | L p50 | Saving | L change | L p95 | L maximum | B6 wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| F1 | 20 | 20 → 20 | 325.5 → 177.8 | 148.3 | −45.62% | 329.8 → 180.9 | 331.7 → 182.1 | 20 | −19.54% |
| F2-0 | 20 | 20 → 20 | 325.5 → 176.6 | 149.1 | −45.93% | 328.5 → 180.5 | 330.9 → 197.6 | 20 | −20.10% |
| F2-120 | 20 | 20 → 20 | 449.8 → 176.2 | 273.6 | −60.95% | 457.2 → 180.1 | 467.9 → 181.1 | 20 | −30.52% |
| F3 | 20 | 20 → 20 | 348.3 → 172.4 | 177.0 | −50.57% | 354.0 → 174.4 | 354.1 → 176.8 | 20 | −21.03% |
| G1 | 20 | 0 → 20 | 985.8 → 770.3 | 216.2 | −21.97% | 991.2 → 781.4 | 991.3 → 788.7 | 20 | −14.22% |
| G2 | 20 | 0 → 20 | 987.8 → 773.6 | 211.9 | −21.59% | 993.3 → 783.8 | 993.7 → 784.5 | 20 | −14.23% |
| G3 | 20 | 0 → 20 | 988.7 → 834.1 | 154.3 | −15.59% | 994.9 → 843.9 | 995.8 → 844.0 | 20 | −10.71% |
| G3-reverse | 20 | 0 → 20 | 988.7 → 821.8 | 165.8 | −16.77% | 995.1 → 830.9 | 995.2 → 834.5 | 20 | −11.58% |
| G4 | 20 | 20 → 20 | 325.6 → 329.6 | −3.0 | +0.92% | 332.0 → 332.9 | 335.8 → 334.1 | 5 | +0.54% |
| G5 | 20 | 0 → 20 | 790.8 → 468.7 | 323.3 | −40.92% | 797.6 → 477.6 | 797.8 → 478.6 | 20 | −25.53% |
| G6 | 20 | 20 → 20 | 324.7 → 328.7 | −3.5 | +1.09% | 328.7 → 332.2 | 345.7 → 334.3 | 3 | +0.08% |
| N1 | 20 | 20 → 20 | 373.6 → 371.7 | 0.5 | −0.14% | 377.2 → 376.5 | 380.3 → 381.3 | 11 | −0.52% |
| N2 | 20 | 20 → 20 | 326.1 → 177.0 | 149.3 | −45.70% | 328.6 → 178.7 | 328.7 → 179.0 | 20 | −19.28% |
| N3 | 20 | 20 → 20 | 326.0 → 330.3 | −4.3 | +1.32% | 329.5 → 333.7 | 334.2 → 336.2 | 3 | −0.20% |
| C1 | 20 | 20 → 20 | 337.2 → 186.5 | 150.9 | −44.64% | 338.2 → 187.7 | 345.1 → 190.5 | 20 | −19.07% |
| C2 | 20 | 20 → 20 | 340.0 → 335.2 | 0.8 | −0.23% | 344.2 → 344.3 | 350.8 → 346.9 | 11 | −0.10% |
| C2-spa | 20 | 20 → 20 | 749.3 → 750.4 | −0.6 | +0.08% | 754.6 → 755.3 | 757.0 → 755.5 | 9 | −0.57% |

## macOS · full comparison

[Manifest](macos/frozen.json) · [Attempts](macos/ab/attempts.jsonl) · [HTTP](macos/ab/calls.jsonl) · [Events](macos/ab/events.jsonl) · [All metrics](macos/ab/summary.json)

| Case | Pairs | First useful | L p50 | Saving | L change | L p95 | L maximum | B6 wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| F1 | 20 | 20 → 20 | 316.6 → 170.9 | 148.6 | −46.54% | 325.2 → 177.5 | 326.9 → 178.6 | 20 | −14.07% |
| F2-0 | 20 | 20 → 20 | 317.4 → 166.9 | 151.0 | −47.36% | 323.5 → 175.6 | 324.6 → 180.4 | 20 | −13.74% |
| F2-120 | 20 | 20 → 20 | 445.5 → 167.7 | 278.8 | −62.28% | 453.1 → 173.4 | 453.6 → 188.3 | 20 | −24.74% |
| F3 | 20 | 20 → 20 | 342.8 → 161.0 | 180.8 | −52.86% | 348.0 → 164.4 | 350.9 → 169.1 | 20 | −17.13% |
| G1 | 20 | 0 → 20 | 974.1 → 759.3 | 216.9 | −22.23% | 983.8 → 771.7 | 984.2 → 773.6 | 20 | −10.39% |
| G2 | 20 | 0 → 20 | 977.7 → 762.3 | 216.2 | −22.10% | 986.6 → 770.8 | 989.8 → 771.8 | 20 | −12.86% |
| G3 | 20 | 0 → 20 | 977.4 → 814.7 | 161.5 | −16.42% | 988.8 → 830.9 | 993.9 → 833.2 | 20 | −10.32% |
| G3-reverse | 20 | 0 → 20 | 983.0 → 808.5 | 169.7 | −17.37% | 995.3 → 817.3 | 995.8 → 825.1 | 20 | −8.92% |
| G4 | 20 | 20 → 20 | 315.4 → 317.6 | −0.9 | +0.29% | 323.8 → 325.8 | 325.5 → 329.1 | 6 | −1.11% |
| G5 | 20 | 0 → 20 | 781.2 → 459.6 | 322.0 | −41.19% | 786.9 → 465.0 | 793.3 → 468.4 | 20 | −22.07% |
| G6 | 20 | 20 → 20 | 315.8 → 316.1 | −0.6 | +0.20% | 321.1 → 328.2 | 323.2 → 331.5 | 9 | +1.09% |
| N1 | 20 | 20 → 20 | 359.8 → 359.0 | 0.3 | −0.08% | 364.9 → 373.3 | 369.5 → 374.1 | 10 | +0.28% |
| N2 | 20 | 20 → 20 | 314.8 → 168.3 | 146.5 | −46.63% | 323.5 → 181.2 | 326.7 → 199.2 | 20 | −15.60% |
| N3 | 20 | 20 → 20 | 317.3 → 318.6 | −1.9 | +0.61% | 324.7 → 330.1 | 327.9 → 331.0 | 6 | +0.07% |
| C1 | 20 | 20 → 20 | 324.3 → 176.0 | 147.7 | −45.66% | 336.7 → 188.5 | 337.1 → 191.8 | 20 | −13.46% |
| C2 | 20 | 20 → 20 | 334.6 → 333.8 | −2.2 | +0.80% | 348.5 → 344.8 | 351.2 → 345.1 | 8 | −1.97% |
| C2-spa | 20 | 20 → 20 | 748.3 → 747.6 | 0.7 | −0.09% | 756.8 → 754.8 | 760.5 → 757.7 | 11 | −0.99% |

## Independent timing checks

Separate instrumented test binaries record the start of the first full
read from dispatch. The 250 and 450 ms timer results were already visible.
The 750 ms result was still pending. G4 and N3 each retained two 150 ms
intervals. These traces do not contribute to the release timings.

| Start of read | F1 | F2-0 | F2-120 | F3 | G4 | N3 | 250 ms | 450 ms | 750 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [Linux](linux/trace.json) | 152.1 | 153.7 | 151.4 | 154.9 | 303.0 | 303.1 | 496.6 | 494.5 | 502.4 |
| [macOS](macos/trace.json) | 155.7 | 151.5 | 152.6 | 152.1 | 302.4 | 301.9 | 500.7 | 495.2 | 504.2 |

The [Mac](macos/timings.txt) and [Linux](linux/timings.txt) diagnostics
also compare five alternating samples per configuration. They check one
use of the completed interval, a fresh independent wait and the effect
of sequential UI and network waits.

## Five UI controls

Each row uses ten alternating pairs per baseline at a 150 ms delay. For
the historical reference the change is the ratio of medians minus one.
The browser reduction required for autocomplete and delayed_menu is 10%.
For the current reference use the median paired change with a +5% limit
for browser and task time. The Rust example always prints the historical
speed target. Only the historical comparison uses that target.

[Mac historical](macos/historical.json) · [Linux historical](linux/historical.json) · [Mac current](macos/current.json) · [Linux current](linux/current.json)

| OS and case | Historical browser | Historical task | Current browser | Current task |
| --- | ---: | ---: | ---: | ---: |
| Linux counter | −48.44% | −42.07% | +0.11% | −1.68% |
| Linux autocomplete | −43.22% | −34.06% | +0.08% | −2.07% |
| Linux delayed_menu | −48.99% | −42.41% | +0.15% | −0.22% |
| Linux loading_overlay | −47.50% | −39.98% | +0.33% | +0.44% |
| Linux background_stream | −27.99% | −23.46% | −0.04% | −0.73% |
| macOS counter | −49.01% | −38.69% | +0.17% | −0.33% |
| macOS autocomplete | −43.38% | −32.64% | −0.38% | −0.36% |
| macOS delayed_menu | −49.28% | −36.07% | −0.12% | +3.54% |
| macOS loading_overlay | −48.08% | −35.92% | −0.40% | −1.63% |
| macOS background_stream | −30.45% | −23.00% | −0.45% | −3.94% |
