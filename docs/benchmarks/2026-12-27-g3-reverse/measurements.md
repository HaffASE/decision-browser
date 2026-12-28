# Paired measurements

[Decision and scope](README.md) · [Controlled scheduling experiment](diagnostic/README.md)

Each arrow compares A with B4. All times are milliseconds. First request
means the first decision request after input. Useful latency L ends when
the adapter sees the required result. A response that still shows a busy
state can arrive earlier and require another decision. Changes and savings
are medians of paired measurements. The p95 is the nearest rank on each
side. A win means a smaller L on B4. Full task time includes the whole MCP
task. Process startup and shutdown are reported separately in the journals.

## G3-reverse

The dedicated pairs and the pairs from the full schedule are disjoint.
Only the full schedule contributes to the overall P1 decision.

| Series | Pairs | First useful | HTTP | First request p50 | L p50 | L p95 | L change | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [macOS dedicated](macos/g3/summary.json) | 20 | 0 → 20 | 60 → 40 | 519.0 → 820.5 | 980.6 → 820.5 | 986.1 → 827.1 | −16.17% | −8.42% |
| [macOS full](macos/ab/summary.json) | 20 | 0 → 20 | 60 → 40 | 514.4 → 814.2 | 975.2 → 814.2 | 985.7 → 829.7 | −16.77% | −8.75% |
| [Linux dedicated](linux/g3/summary.json) | 20 | 0 → 20 | 60 → 40 | 519.7 → 826.5 | 984.1 → 826.5 | 991.6 → 835.5 | −15.91% | −11.56% |
| [Linux full](linux/ab/summary.json) | 20 | 0 → 20 | 60 → 40 | 520.0 → 823.8 | 986.0 → 823.8 | 991.0 → 827.3 | −16.57% | −11.86% |

## Host and observer controls

The first three columns compare the same A executable against itself.
The last two compare observer on with observer off. Each entry uses four
pairs. The A/A limit is 5% in either direction.

[Mac pilot](macos/pilot/summary.json) · [Linux pilot](linux/pilot/summary.json) · [Mac observer](macos/overhead/summary.json) · [Linux observer](linux/overhead/summary.json) · [Mac smoke](macos/smoke/summary.json) · [Linux smoke](linux/smoke/summary.json)

| A/A | F1 | F2-120 | N1 | Observer F1 | Observer G1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [macOS](macos/aa/summary.json) | −0.59% | −0.43% | −1.15% | +0.50% | −0.06% |
| [Linux](linux/aa/summary.json) | +1.13% | −0.15% | +0.26% | +0.67% | −0.10% |

## macOS · full comparison

[Manifest](macos/frozen.json) · [Attempts](macos/ab/attempts.jsonl) · [HTTP](macos/ab/calls.jsonl) · [Events](macos/ab/events.jsonl) · [All metrics](macos/ab/summary.json)

| Case | Pairs | First useful | L p50 | Saving | L change | L p95 | L maximum | B4 wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| F1 | 20 | 20 → 20 | 316.7 → 169.8 | 146.4 | −46.44% | 331.1 → 185.0 | 332.1 → 192.5 | 20 | −12.34% |
| F2-0 | 20 | 20 → 20 | 318.4 → 175.9 | 142.2 | −44.52% | 325.7 → 184.8 | 368.5 → 188.5 | 20 | −9.67% |
| F2-120 | 20 | 20 → 20 | 446.9 → 174.3 | 273.2 | −60.93% | 454.5 → 182.5 | 457.2 → 187.6 | 20 | −21.55% |
| F3 | 20 | 20 → 20 | 343.9 → 168.9 | 173.8 | −51.02% | 350.0 → 180.5 | 360.7 → 181.3 | 20 | −15.47% |
| G1 | 20 | 0 → 20 | 976.0 → 760.7 | 218.0 | −22.33% | 985.1 → 776.4 | 989.3 → 779.9 | 20 | −10.18% |
| G2 | 20 | 0 → 20 | 975.1 → 767.9 | 208.4 | −21.33% | 988.0 → 775.7 | 990.6 → 780.2 | 20 | −11.10% |
| G3 | 20 | 0 → 20 | 975.9 → 819.8 | 155.5 | −15.91% | 989.1 → 837.0 | 990.0 → 846.9 | 20 | −8.83% |
| G3-reverse | 20 | 0 → 20 | 975.2 → 814.2 | 163.2 | −16.77% | 985.7 → 829.7 | 988.3 → 838.2 | 20 | −8.75% |
| G4 | 20 | 20 → 20 | 319.1 → 323.1 | −5.4 | +1.68% | 328.0 → 346.8 | 331.2 → 350.4 | 3 | +1.05% |
| G5 | 20 | 0 → 20 | 780.6 → 467.5 | 318.1 | −40.73% | 792.3 → 472.2 | 797.2 → 489.6 | 20 | −20.00% |
| G6 | 20 | 20 → 20 | 317.2 → 322.6 | −4.6 | +1.45% | 335.6 → 329.5 | 336.0 → 330.4 | 4 | −0.09% |
| N1 | 20 | 20 → 20 | 365.1 → 366.1 | −3.1 | +0.84% | 370.9 → 380.9 | 371.8 → 383.5 | 6 | −1.30% |
| N2 | 20 | 20 → 20 | 320.0 → 171.4 | 148.2 | −46.51% | 328.2 → 183.6 | 328.5 → 186.9 | 20 | −12.13% |
| N3 | 20 | 20 → 20 | 318.1 → 324.2 | −4.1 | +1.29% | 327.7 → 332.1 | 327.9 → 333.8 | 3 | +0.81% |
| C1 | 20 | 20 → 20 | 333.7 → 189.4 | 142.8 | −42.85% | 340.3 → 199.6 | 341.4 → 296.9 | 20 | −12.69% |
| C2 | 20 | 20 → 20 | 206.6 → 211.6 | −4.0 | +2.14% | 347.7 → 347.5 | 348.9 → 389.9 | 10 | +1.61% |
| C2-spa | 20 | 20 → 20 | 746.3 → 748.2 | −2.1 | +0.29% | 759.1 → 763.4 | 760.0 → 764.0 | 6 | +0.48% |

## Linux · full comparison

[Manifest](linux/frozen.json) · [Attempts](linux/ab/attempts.jsonl) · [HTTP](linux/ab/calls.jsonl) · [Events](linux/ab/events.jsonl) · [All metrics](linux/ab/summary.json)

| Case | Pairs | First useful | L p50 | Saving | L change | L p95 | L maximum | B4 wins | Task change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| F1 | 20 | 20 → 20 | 325.5 → 185.7 | 139.9 | −42.97% | 327.3 → 186.9 | 333.3 → 187.2 | 20 | −18.53% |
| F2-0 | 20 | 20 → 20 | 323.9 → 185.1 | 140.1 | −43.08% | 327.7 → 187.2 | 330.6 → 187.6 | 20 | −18.64% |
| F2-120 | 20 | 20 → 20 | 451.0 → 184.2 | 268.5 | −59.33% | 458.0 → 186.6 | 460.4 → 186.7 | 20 | −29.55% |
| F3 | 20 | 20 → 20 | 348.3 → 180.1 | 169.1 | −48.47% | 354.7 → 182.2 | 356.3 → 182.7 | 20 | −22.30% |
| G1 | 20 | 0 → 20 | 985.9 → 777.5 | 208.5 | −21.14% | 992.0 → 787.4 | 992.6 → 789.9 | 20 | −14.67% |
| G2 | 20 | 0 → 20 | 982.8 → 779.3 | 204.1 | −20.77% | 989.7 → 786.4 | 992.3 → 788.8 | 20 | −13.79% |
| G3 | 20 | 0 → 20 | 984.8 → 837.7 | 148.2 | −15.07% | 990.2 → 844.6 | 990.6 → 847.4 | 20 | −10.90% |
| G3-reverse | 20 | 0 → 20 | 986.0 → 823.8 | 163.2 | −16.57% | 991.0 → 827.3 | 992.9 → 833.5 | 20 | −11.86% |
| G4 | 20 | 20 → 20 | 325.4 → 338.9 | −14.1 | +4.34% | 327.4 → 343.9 | 329.1 → 346.4 | 0 | +1.44% |
| G5 | 20 | 0 → 20 | 791.0 → 478.1 | 313.5 | −39.61% | 795.4 → 483.1 | 800.3 → 483.7 | 20 | −25.30% |
| G6 | 20 | 20 → 20 | 324.4 → 338.1 | −13.2 | +4.09% | 329.0 → 340.6 | 329.0 → 340.9 | 0 | +0.08% |
| N1 | 20 | 20 → 20 | 371.2 → 373.6 | −3.7 | +0.99% | 376.0 → 376.9 | 378.2 → 378.5 | 8 | +0.08% |
| N2 | 20 | 20 → 20 | 324.5 → 185.6 | 138.5 | −42.65% | 326.8 → 188.1 | 327.2 → 189.0 | 20 | −18.08% |
| N3 | 20 | 20 → 20 | 325.1 → 338.1 | −12.9 | +3.94% | 329.4 → 345.1 | 329.5 → 412.4 | 0 | +2.90% |
| C1 | 20 | 20 → 20 | 335.4 → 193.7 | 142.1 | −42.35% | 339.6 → 196.6 | 423.9 → 198.4 | 20 | −19.03% |
| C2 | 20 | 20 → 20 | 190.9 → 260.1 | −1.3 | +0.38% | 339.7 → 344.1 | 339.8 → 347.1 | 8 | −1.47% |
| C2-spa | 20 | 20 → 20 | 747.6 → 749.1 | −1.2 | +0.16% | 754.2 → 755.1 | 759.1 → 755.9 | 9 | +0.41% |

## Independent timing checks

Separate instrumented test binaries record the start of the first full
read from dispatch. The 250 and 450 ms timer results were already visible.
The 750 ms result was still pending. G4 and N3 each retained two 150 ms
intervals. These traces do not contribute to the release timings.

| Start of read | F1 | F2-0 | F2-120 | F3 | G4 | N3 | 250 ms | 450 ms | 750 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [macOS](macos/trace.json) | 154.2 | 153.5 | 152.6 | 154.0 | 306.1 | 306.3 | 502.6 | 505.6 | 499.1 |
| [Linux](linux/trace.json) | 152.8 | 153.6 | 154.0 | 153.7 | 304.1 | 306.4 | 501.3 | 502.6 | 499.9 |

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
| macOS counter | −48.96% | −37.73% | +0.31% | +1.48% |
| macOS autocomplete | −43.75% | −31.42% | −0.65% | +1.00% |
| macOS delayed_menu | −49.30% | −34.32% | +0.10% | −3.71% |
| macOS loading_overlay | −48.40% | −33.73% | +0.28% | +1.62% |
| macOS background_stream | −30.10% | −22.38% | +0.53% | −0.05% |
| Linux counter | −48.41% | −43.48% | −0.08% | +0.31% |
| Linux autocomplete | −42.78% | −37.34% | +0.45% | −0.36% |
| Linux delayed_menu | −49.11% | −42.51% | −0.45% | −0.97% |
| Linux loading_overlay | −47.61% | −41.24% | +0.66% | +0.82% |
| Linux background_stream | −27.63% | −23.38% | −0.44% | +0.93% |
