Run this arm once under the common hosted macOS15 arm64 job with Python3.13.5:

```sh
python -B jev_run.py --chrome /absolute/owned/CfT160/executable --fixture /absolute/shared-fixture.html --evidence /absolute/fresh/jev-evidence
```

`jev_run.py` validates the exact hosted branch/job, creates a private hash-locked venv, verifies the downloaded public wheels and installed Jev/browser-harness Python sources, then invokes:

```sh
private-venv/bin/python -B jev_probe.py --chrome /absolute/owned/CfT160/executable --fixture /absolute/shared-fixture.html --evidence /absolute/fresh/native-evidence
```

The direct probe requires existing pinned Jev-ra0.2.8/browser-harness0.1.13 and a fresh evidence directory. It performs one native MCP `browser_open`, `browser_observe`, a passive own-target DOM read, and `browser_close`. It performs no `browser_run`, decisions or inference. An owned refusing HTTP endpoint catches unexpected provider requests and fails the proof. Chrome inherits an explicit whitelist with HOME omitted; daemon/MCP keep private HOME and other directories. The ordinary Chrome launch uses a fresh profile, headless900x700, no language flag, supported `JEV_RA_VIEWPORT=900x557`, `JEV_RA_LOCALE=''`, and process TZUTC. Actual language/languages, effective Intl locale/timezone and renderer viewport/DPR are measured before close. The common aggregator decides cross-engine matches.

Top-level `realm.json` uses the shared required schema plus `fixture_sha256`, `github_run_id`, and `github_job`. Raw first error, messages, DOM observation, processes and cleanup remain in `native/`; installation provenance and source hashes remain in `dependencies/`. The runner preserves the probe realm and writes a top-level realm that also requires dependency-runtime cleanup. A missing fact or failed step yields `INCOMPLETE_NATIVE_REALM` and nonzero exit.

This is unscored readiness only. It does not establish paired T19 results, action admission, live provider behavior or a cause of prior local failures. Offline-only checks:

```sh
python -B jev_test.py -v
```

The frozen requirement bytes and native MCP transport derive from the authenticated successful hosted HOME-contrast preflight run48593589387 (artifact16429100176). Earlier local failures remain unchanged.
