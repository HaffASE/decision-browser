# Linux observation timing

The [previous run](../2026-12-27-g3-reverse/measurements.md) showed a
consistent loss in G4, G6 and N3. In all three cases the browser needs
both quiet intervals. G4 replaces a temporary list with the result of a
GET. G6 hides a temporary list and then shows the final options. N3
keeps a GET open while showing stable local choices.

## Where the time went

The columns are median elapsed times in milliseconds for six fills per
row. Each starts at the first named marker and ends at the second. The
last column includes the two scans, validation and cleanup. The columns
overlap and their medians cannot be added.

| Case | Build | Prepare watcher | UI done to read | Read to observed | Validated to inspected | Read to finished |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| G4 | B4 | 1.65 | 304.42 | 6.63 | 8.85 | 19.14 |
| G4 | B5 | 1.77 | 302.28 | 4.80 | 1.30 | 8.00 |
| G6 | B4 | 1.76 | 302.61 | 7.17 | 9.50 | 21.34 |
| G6 | B5 | 1.76 | 300.48 | 6.68 | 2.49 | 12.23 |
| N3 | B4 | 1.95 | 304.15 | 5.76 | 3.85 | 11.59 |
| N3 | B5 | 1.85 | 303.00 | 5.00 | 2.44 | 11.10 |

The second live scan became cheaper in all three cases. G4 and G6 show
the largest differences. The full read phase changed little in N3.
These measurements include scheduling and transport. They do not
isolate the cost of parsing JavaScript. All 36 traces record one text
insertion and at least 300 ms from the end of UI polling to the read.

For a watched input, [the caller](../../../src/matrix_browser.rs)
can now send a [281-byte invocation](../../../assets/input_observation.js)
in place of the [28,404-byte script](../../../assets/matrix_observation.js)
before adding arguments. The function lives on the isolated resolver.
Each call builds fresh maps and reads the live DOM. The second call
preserves the new resolver created by the first. A missing function
allows a full script evaluation. A protocol or script failure propagates.
The [snapshot checks](../../../src/action_readiness.rs) still compare
the full values, revalidate the document and check network revisions
through observer cleanup.

The [socket wait](../../../src/browser.rs) also stops its last poll at
the quiet boundary for a watched input. The next iteration checks the
guard, deadline and queued messages before it can credit the interval.
Both changes were measured together. The timings do not identify the
independent contribution of the polling change.

## Reproduction

The [diagnostic script](../../../scripts/instrument-input-phases.mjs)
extracts the named commit into a new directory and adds fixed phase
labels with offsets in microseconds. Run it separately for B4
(`e8f4730b5d8fd1973a376066162240c5d2eda292`) and B5
(`e82debcd962dd8c3f3a444d7d00fc43188b40d25`).

```bash
node scripts/instrument-input-phases.mjs "$revision" "$new_directory"
cd "$new_directory"
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release --bin decision-browser
node scripts/action-readiness-ab.mjs --mode smoke --cases G4,G6,N3 --pairs 6 \
  --baseline "$A_BIN" --candidate "$PWD/target/release/decision-browser" \
  --revision "$revision" --out "$new_output"
```

The [reference](linux/profile-reference/phases.jsonl) and
[improved](linux/profile-improved/phases.jsonl) logs are from two
separate runs against A. Only side B emitted markers. The diagnostic
build writes a new file after the last marker, before the next request.
This makes provider arrival times unsuitable for release comparison.
B6 changes a Rust test from B5 and contains no instrumentation. The
[release comparisons](README.md) use clean binaries.
