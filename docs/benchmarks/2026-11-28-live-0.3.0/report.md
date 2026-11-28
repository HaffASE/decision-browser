# Decision Browser 0.3.0 live qualification

**63/63 cases verified** on the final build, with 63/63 confirmed on first attempts.

The standalone Rust CDP runner attempted 21 cases with each of three live decision routes on 28 November 2026.
Each case was counted once per model. The best verified count includes successful same-build follow-ups to first-attempt failures.

| Route | Model | First confirmed | Follow-up attempts | Recovered cases | Best verified | First p50 | First p95 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| TypeSafe Jev | `jev-1.14.0` | 21/21 | 0 | 0 | 21/21 | 2.670 s | 5.711 s |
| OpenAI Decision Luna | `gpt-6-luna` | 21/21 | 0 | 0 | 21/21 | 2.724 s | 6.270 s |
| Gemini Decision | `gemini-decision-1` | 21/21 | 0 | 0 | 21/21 | 3.609 s | 8.905 s |

## Short scenarios and long workflows

The short chart covers 16 distinct cases per model. The long chart covers five.

![First and best verified results across 16 short scenarios per model](short.svg)

![First and best verified results across five long workflows per model](long.svg)

| Route | Short p50 | Short p95 | Long p50 | Long p95 |
| --- | ---: | ---: | ---: | ---: |
| TypeSafe Jev | 2.365 s | 3.132 s | 4.887 s | 6.009 s |
| OpenAI Decision Luna | 2.581 s | 3.070 s | 5.408 s | 6.606 s |
| Gemini Decision | 3.053 s | 4.013 s | 8.874 s | 10.095 s |

## Attempt history

- Build `9d21f22e65cfc10b43e15e45a43118b8c00c7972` confirmed 62/63 cases. OpenAI Decision Luna reached the case limit on `rail_itinerary`.
- Build `18410a0d1073dc6261029ba0d2d0b312503e0acf` confirmed 61/63 cases. Gemini Decision reached the case limit on `hotel` and `exhibit_planner` in the first pass and again in targeted follow-ups.
- Pre-review candidate `4626cd2aeaa5593b85e6a022af6026d5e191fd00` confirmed all 63 cases on first attempts. The release-candidate run was repeated after review fixes to extraction.

The matrix names the selected dropdown option and describes whether a native checkbox click checks or unchecks it.
Qualification uses the original corpus, case limits, assertions and fixture verifiers.

All first attempts on the final build confirmed without follow-ups.

## Method and evidence

- Qualified source `8ecf2844744edc34b6ec22c756fd367f2e48c3bb`
- Matrix executable SHA-256 `2db37ea3b435dd480170306d6ba0c0d6bfe3b24a02028c249a202f4a489c08c2`
- macOS 27.0.1 arm64 with Google Chrome 158.0.8127.89

Twenty cases use local fixtures with page checks and independent server-side oracles. The public About case verifies the final HTTPS URL.
The runner requires a clean browser outcome and at least one live decision in every confirmed case. First-attempt p50 and p95 include failures and Chrome lifecycle time.

The extraction review fixes bind capture to the original main frame and loader and check the full page URL. Browser regressions cover same-URL reload, document replacement through `document.open()`, and fragment handling. [Extraction verification](../../verification.md)

The JSON keeps the safe fields from each first and follow-up attempt, including reported model, timings, API calls, page checks and oracle outcome.
Each row carries the SHA-256 of its original result bytes. Each aggregate attempt digest covers compact JSON records with recursively sorted object keys in listed order, each terminated by one LF.

Recompute the final-build attempt digest with `jq -Sc '.attempts[]' results.json | shasum -a 256`.

[Machine-readable results](results.json) · [Matrix reproduction and verification](../../verification.md#timed-browser-matrix)

## Release reviews

Sol and Astra independently requested changes to the pre-review candidate
after finding that an extraction could adopt a replaced document before
capture. Astra also reproduced rejection of a valid URL with a fragment.
Both approved the repaired source. Verification covered the initial request
and document loader, a same-URL reload, explicit document replacement, and
a starting URL with a fragment. The separate Codex App Server run exercised
provider-free extraction, artifact retrieval and hash verification.
[Codex acceptance](codex-acceptance.json)
