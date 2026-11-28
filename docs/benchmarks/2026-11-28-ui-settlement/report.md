# UI settlement A/B

On 28 November 2026, the fixed-wait baseline and the UI settlement candidate
each verified 100/100 samples across Ubuntu and macOS. Every sample passed the
final page check and matched its exact fixture event sequence. There were zero
provider calls. [GitHub Actions run](https://github.com/HaffASE/decision-browser/actions/runs/46171825774)

- Baseline `76ae8a4d6da8b65c06a300ff598a91a335efe9a8`
- Candidate `634dd7bfdfb95492998cd178921f61d669e342df`
- Rust 1.100.0 with locked dependencies
- Ubuntu 22.04 x64 with Chrome 158.0.8127.36
- macOS 15 arm64 with Chrome 158.0.8127.37

## Median times

Median browser time fell by 21.7% for autocomplete and 27.6% for the delayed
menu on Ubuntu, and by 21.0% and 30.4% on macOS. Both exceeded the required 10%
improvement. Median end-to-end time fell for every fixture on both runners,
passing the limit of 5% regression.

| Runner | Fixture | Browser p50 (s), baseline → candidate | Change | End-to-end p50 (s), baseline → candidate | Change |
| --- | --- | ---: | ---: | ---: | ---: |
| Ubuntu 22.04 x64 | `counter` | 2.693 → 1.919 | −28.7% | 3.351 → 2.584 | −22.9% |
| Ubuntu 22.04 x64 | `autocomplete` | 1.970 → 1.543 | −21.7% | 2.623 → 2.195 | −16.3% |
| Ubuntu 22.04 x64 | `delayed_menu` | 1.982 → 1.435 | −27.6% | 2.642 → 2.095 | −20.7% |
| Ubuntu 22.04 x64 | `loading_overlay` | 1.974 → 1.454 | −26.3% | 2.643 → 2.116 | −19.9% |
| Ubuntu 22.04 x64 | `background_stream` | 1.921 → 1.468 | −23.6% | 2.574 → 2.126 | −17.4% |
| macOS 15 arm64 | `counter` | 2.875 → 2.052 | −28.6% | 4.604 → 4.102 | −10.9% |
| macOS 15 arm64 | `autocomplete` | 2.175 → 1.718 | −21.0% | 4.183 → 3.749 | −10.4% |
| macOS 15 arm64 | `delayed_menu` | 2.285 → 1.591 | −30.4% | 4.114 → 3.353 | −18.5% |
| macOS 15 arm64 | `loading_overlay` | 2.242 → 1.619 | −27.8% | 3.920 → 3.006 | −23.3% |
| macOS 15 arm64 | `background_stream` | 2.722 → 1.918 | −29.5% | 4.565 → 3.843 | −15.8% |

## Method and reproduction

Each runner executed ten alternating baseline/candidate pairs per fixture with
a fixed 150 ms fixture delay. Every sample started a fresh isolated Chrome
process and profile. Browser time covers the interaction loop and final page
checks. End-to-end time also includes fixture startup, browser startup and
cleanup, and fixture verification. P95 values are diagnostic.

Use the two revisions above with the local A/B commands and the same Chrome
executable for both builds on each runner. The JSON preserves both hosted
reports, each source report's SHA-256, executable digests, all 200 raw samples,
exact event sequences, and aggregate p50 and p95 timings. [Reproduction commands](../../verification.md#ui-settlement-ab-acceptance) · [Machine-readable evidence](results.json)
