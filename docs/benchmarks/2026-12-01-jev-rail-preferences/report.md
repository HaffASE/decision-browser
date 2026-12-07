# Jev submission of coach preferences

In the [full product matrix](../2026-12-01-full-product-matrix/report.md),
Jev on both macOS and Linux found the York–Durham trains, selected Express
09:20 and then returned `UNABLE`. The fixture received two of five expected
events. The [earlier rail fix](../2026-12-01-jev-rail/report.md) addressed
the station-entry form at the start of the task.

## Reproduced decision

An instrumented macOS build of `1bb58a3` on the original fixture port
58961 reproduced the matrix result with seven provider calls, six browser
steps and 12,644 input bytes. The trace captured the final three decisions.

| Call | Decision | Next observation |
| ---: | --- | --- |
| 5 | Select Window for Seat | Seat = Window |
| 6 | Check Quiet coach | Seat = Window, Quiet coach checked |
| 7 | UNABLE | No preferences POST |

The offered native button was `Click "Apply preferences" with current form settings: "Seat" selected "Window", "Quiet coach" checked`.
The browser observed a POST destination on this button. The goal and the
timetable entry listing platform 4 were still present in the provider
request. The trace locates the refusal after both edits. It provides no
record of the provider's internal reasoning.

## Comparing submission captions

Three replays of the reproduced decision yielded two refusals with the
original menu. Changing just the initial verb to `Submit` yielded three
submissions. That first candidate (`545d19a`) completed only two of four
scheduled whole-workflow trials. On macOS it failed on port 58961 and
passed on a fresh port. On Linux it passed on the original port 45601
and failed on fresh port 42667. Both failures again stopped after the
second event.

The next comparison reused the reproduced goal, history and available
actions, with the macOS origin and a second copy using the original Linux
origin. These were calls to the live Jev provider on fixed inputs. The
Linux-origin copy changed the URL in the captured macOS state. Within
each origin the variants differed only in the submission caption or form
instruction.

| Variant | macOS-origin submits | Linux-origin submits |
| --- | ---: | ---: |
| Original button plus a conditional instruction to submit when ready | 0/5 | 1/5 |
| Submit verb plus that instruction | 4/5 | 4/5 |
| Earlier checkbox-only caption | 5/5 | 5/5 |
| Submit button explains it applies the displayed settings and continues | 5/5 | 5/5 |

The implementation uses the last caption and keeps both settings visible.
The concrete choice reads `Submit "Apply preferences" to apply these settings and continue: "Seat" selected "Window", "Quiet coach" checked`.
It describes a single native submission. The runner still observes the
next page and independently checks completion. Keyboard submission is
described as pressing Enter. [Caption behavior](../../mcp-compatibility.md#completion-and-budget-evidence-in-development-builds)

In additional fixed-state probes, Jev chose Window in 3/3 decisions with
an empty seat and checked Quiet coach in 3/3 with just the seat selected.
Luna submitted the exhibit form with 12:30 in 3/3 decisions and Gemini
submitted the support search with Network in 3/3. A shorter
`using these settings` alternative and the checkbox-only control each
produced 3/3 submissions at both original URLs in a separate comparison.

## Final whole-workflow runs

The final source is `93aedf0787180162b6262fd2d0ad23fb7bacd948`.
Each platform scheduled three fresh Jev runs through the product MCP
server in isolated `task_scope` mode with the original case limits.
The fixed-port fixture harnesses differ from stock only in their bind port.
All runs used a clean product executable.

| Platform | Ports | Verified | Calls and steps per run | Exact server events per run |
| --- | --- | ---: | --- | ---: |
| macOS arm64, Google Chrome 158.0.8127.89 | 58961, 56182, 56476 | 3/3 | 10 calls, 10 steps | 5/5 |
| Linux amd64 under Rosetta, Debian Chromium 156.0.8078.114 | 45601, 42667, 39535 | 3/3 | 10 calls, 10 steps | 5/5 |

Every fixture recorded the York–Durham search, Express 09:20, Window with
Quiet coach on, Platform 4, and Save itinerary. All six product servers
exited cleanly, with distinct run IDs and a verified artifact. This
qualification covers Jev's rail workflow. The Luna and Gemini decisions
above are fixed-state probes.

## Local transport and privacy

Seven cases exercised a local decision provider over Codex App Server, MCP
and Chrome on macOS. Selecting either Submit or Enter made exactly one POST
with the requested settings and returned a verified artifact. Selecting
`UNABLE` made zero browser steps and zero POSTs. An ordinary button still
appeared as a click. The provider request excluded opaque option values,
hidden data and settings from a different form.

Blocking the new caption phrase triggered the shorter labels and preserved
both submission paths. With a 1,264-byte input ceiling, the shorter request
used 1,149 bytes and succeeded. A 1,148-byte ceiling stopped before the local
provider received a request or the browser sent a POST.

The full Rust suite on macOS passed all 289 tests across 13 executables with
ignored tests enabled. All 14 Node tests passed. Rust formatting, all-target
Clippy with warnings denied and the Python-free packaging check passed.

## Retained evidence

The local run records are under `.review/jev-rail-preferences/`.

| Artifact | SHA-256 |
| --- | --- |
| Reproduced macOS decision trace | `4c4d6c61d64bdb720d7ed5ee06eef34ad5c5585ffdb310ab30817915abcb96ef` |
| Initial four-arm replay results | `8c9339b064a6487f412c1cfb3a9eb83fe90928bce0a89b83a86dface5a915529` |
| Two-origin replay results | `51eba236e20c19d0c9b138c2893b603f1528882e724031be965b05fda1d7a6a6` |
| Compatibility probe summary | `1c16cfaf9a7eab4166150dd5627fa71df704a6ffa694a3826b23ab8f1e0d04d8` |
| Final macOS run summary with individual JSONL hashes | `689a8e36cbad9ba70e7f23fca0173b89dafd4af11b89755b8175fec89524c262` |
| Final Linux run results with individual JSONL hashes | `8979038c1619885d1808e8a5724249fe4c6b77e90ddd9a8cbb9b6023a7f653cc` |
| Final local transport and privacy summary | `f2c4b95b527a7fd1e597502eee06dc24d00b3ba45760b67989b8518c3516a0fe` |
