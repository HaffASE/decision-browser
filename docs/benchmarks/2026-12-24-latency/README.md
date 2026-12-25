# Navigation time after startup · 24 December 2026

Decision Browser (DB) finished **72/72** attempts. On tasks both tools
finished, DB took **9.6% less time than jev-ultrafast** and **15.6% less
than jev-ra** after subtracting each attempt's own startup. In the previous
comparison DB took 3.8% and 1.2% more time, respectively.

The biggest change was the time to the first model request. DB still spent
longer between calls and after the final response. On Books it remained
**12.4% slower than jev-ultrafast**. A [later change and Books-only
repeat](../2026-12-24-books/README.md) reduced that gap to 4.2%.
The 216 results here describe the earlier executable.

## Results

Median durations below include failures. Reaching a page requires the final
observed URL and title to match. Finishing also requires a normal terminal
status. These checks measure navigation, without grading comprehension.

| Tool | Reached | Finished | Median with startup | Median without startup | Calls | API equivalent |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Decision Browser | 72 | 72/72 | 4.491 s | 4.4745 s | 202 | $0.028383267 |
| jev-ultrafast | 68 | 60/72 | 5.044 s | 4.6830 s | 259 | $0.057654406 |
| jev-ra | 60 | 40/72 | 5.706 s | 5.1320 s | 246 | $0.052405629 |

On MDN, DB finished 12/12. The proxy stopped all 12 jev-ultrafast attempts
at the six-call limit, eight after the target was reached. On jev-ra, eight
MDN attempts requested a value and four exhausted the step budget. On the
other five sites, jev-ra with Luna stopped with `invalid_decision` in all
20 attempts, 16 after reaching the target. With Jev and Gemini it finished
every attempt on those five sites.

## Paired speed

Match the same model, task and round, keeping only shared finishes.
For each pair, divide DB time by the other tool's time. The table reports
the median ratio minus one. The last column also requires the same number
of provider calls. A negative value means DB took less time.

| Comparator | Pairs | Including startup | Excluding startup | Excluding startup, equal calls |
| --- | ---: | ---: | ---: | ---: |
| jev-ultrafast | 60 | −14.4% | −9.6% | −5.1% (31 pairs) |
| jev-ra | 40 | −23.7% | −15.6% | −13.2% (24 pairs) |

The result also holds with the **same pairs on both dates**. On 58 pairs
with jev-ultrafast the startup-excluded difference moved from +3.8% to
−9.6%. On 40 pairs with jev-ra it moved from +1.1% to −15.6%. No MDN
attempt entered either timing comparison, and no Luna attempt qualified
against jev-ra in the repeat.

| Site, excluding startup | DB / jev-ultrafast | DB / jev-ra |
| --- | ---: | ---: |
| Python | −14.9% | −24.0% |
| Rust | −11.8% | −13.1% |
| Books | +12.4% | −10.3% |
| GitHub | −3.1% | −8.3% |
| W3C | −22.2% | −25.1% |

Each site above contributed 12 pairs against jev-ultrafast and eight
against jev-ra. On Books, DB and jev-ultrafast each made 36 requests.
DB spent a median 328.5 ms more between calls and 150.5 ms more after the
last call. Those intervals include two browser actions and DB's cleanup.

## Where the time went

The [original 216 attempts](../2026-12-23-ultrafast/README.md) showed
two sources of overhead. Decision Browser (DB) spent longer between model
requests and longer finishing the task after the last response. It usually
reached the first model request sooner. Removing startup still counts
Chrome launch, navigation, model requests, browser actions and finalization.
DB closes Chrome and removes its profile before returning. Both other tools
return with a live browser, so their subsequent cleanup falls outside the timer.

Each column below is the median of the per-pair differences in milliseconds,
**DB minus the other tool**. Negative numbers mean less time for DB. The
columns need not sum to the median difference in total time.

| Sample | Other tool | Pairs | Before first call | API time | Between calls | After last call |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 23 Dec | jev-ultrafast | 58 | −72 | −195 | +314.5 | +174.5 |
| 23 Dec | jev-ra | 47 | −350 | −52 | +356 | +175 |
| 24 Dec | jev-ultrafast | 60 | −448.5 | −295 | +247.5 | +147.5 |
| 24 Dec | jev-ra | 40 | −967 | −112 | +182.5 | +146.5 |

DB made 144 requests to jev-ultrafast's 187 on the 60 pairs, and 96 to
jev-ra's 113 on the 40 pairs. The smaller advantage on equal-call pairs
suggests that request counts mattered, though the mix of tasks also changed.
The gap between requests includes action dispatch, page loads, waiting and
observation. The tail includes final checks and any cleanup inside the
call. Neither interval measures a single operation.

All three tools were faster on the second date. Comparing each tool to
itself on runs it finished both times, median paired time without startup
fell 31.8% for DB (70 pairs), 23.3% for jev-ultrafast (58) and 21.9% for
jev-ra (40). The live data cannot attribute that whole improvement to the
patch. Websites, provider latency and host load varied. The one-minute load
sampled before attempts peaked at 23.2 this time and 186.26 previously.

## What changed

- A simple isolated task no longer opens a spare default window before
  creating the task page. It still gets a fresh browser context and profile.
- The first snapshot services intercepted requests and waits for network
  quiet while Chrome parses HTML. Previously a readiness poll preceded the
  network wait. The snapshot still checks readiness, styles, URL and document
  identity before handing the page to the model.
- After a same-document link, the next snapshot can reuse the full 400 ms
  render wait once the event queue drains. Previously it always started
  another 150 ms wait. A truncated wait or a transient destination still
  requires a fresh interval. The snapshot drains queued events again and
  new activity restarts the wait.

### Controlled local checks

We alternated the original and new executables over six pairs per fixture.
All [24 local attempts](local.csv) finished with the expected URL and title
and two mock decisions. These are separate from the 216 live attempts.

| Fixture and interval | Old median | New median | Median paired change |
| --- | ---: | ---: | ---: |
| Blocking script, time to first request after startup | 1,562.5 ms | 1,150 ms | −246.5 ms |
| History API, time between request starts | 575.5 ms | 430 ms | −145 ms |

The parser fixture delayed a blocking script by 290 ms before the link.
This first interval includes Chrome launch and varies with host load.
The second fixture called `pushState` on click, then rendered the result
280 ms later. The interval between mock request starts fell in all six
pairs. Both builds saw the rendered result. These checks exercise the
changed waits, but they do not isolate the contribution of each change
to live-site performance.

## Repeat protocol

We used the [same six tasks](../2026-12-20-navigation/tasks.json), four
rounds, three models, three tools and all 216 original positions in order.
The [original scoring, adapters and rates](../2026-12-23-ultrafast/README.md#what-ran)
apply. Each attempt used a fresh signed-out Chrome 159.0.8154.113 on macOS
arm64, a 1280 × 813 viewport, a 45-second task deadline, at most six steps
and at most six provider requests. The model adapters, jev-ra 0.2.8 and
[jev-ultrafast 0.1.0](https://github.com/browser-use/jev-ultrafast/tree/86e0096bf086cc327dccfc365e6cf06af38ac7e6)
were unchanged.

The measured release-mode executable came from
[`2c42613`](https://github.com/HaffASE/decision-browser/commit/2c426135ee4060b15d465e248d53e86c20b1e219)
and reported the main branch version 0.4.0. Its SHA-256 was
`000d274cd3b33705cc0d9ca8b59eb051fddc15f94a91d21c3dd6435ca08fb35d`.
The prior unpublished build `5ab1703` was labelled 1.0.0. Its source
under `src/` and `assets/` matched this branch's parent `264ddf2`.

The local proxy reserved each request before forwarding it. It charged
the recorded usage against a single $1 API-equivalent limit, doubling
the Jev estimate from $0.021 to $0.042 per million input tokens for the
conservative check. OpenCode Go allowance use is reported separately.

All **707** requests returned HTTP 200 with usage and matched a reservation.
There were no retries or outstanding reservations. The total was
**$0.138443302** at comparison rates, **$0.157057114** at the conservative
rate. Gemini's list price was $0.063716600, with 0.382299600 in reported
Go allowance use and zero balance charge. The subscription figure is
separate from the API-equivalent total.

## Verify offline

From the repository root with Node.js 20 or newer, run

```sh
node docs/benchmarks/2026-12-24-latency/verify.mjs
```

The [verifier](verify.mjs) checks both inventories, the identical schedule,
checksums, call intervals, URL/title flags, terminal statuses, token and
cost arithmetic, and the budget. It prints paired timings with and without
startup, including equal-call subsets and matches common to both dates.
API time is the union of the request intervals clipped to the attempt.
Gaps are the uncovered intervals between them. The last phase runs from
the end of the last covered interval to the terminal response.

The [attempts](attempts.csv) and [calls](calls.csv) omit credentials,
page bodies and model responses. The saved data can verify the arithmetic.
Independent page checks and provider billing cannot be replayed offline.
