//! Local, paired Chrome measurements. Run the ignored test with
//! --features find-benchmark and --nocapture to see the per-size JSON.
#![cfg(feature = "find-benchmark")]

use super::*;
use std::collections::BTreeMap;

const PAIRS: usize = 30;

fn percentiles(mut samples: Vec<i64>) -> [i64; 2] {
    samples.sort_unstable();
    [50, 95].map(|p| samples[(PAIRS * p).div_ceil(100) - 1])
}

fn report(
    size: &str,
    baseline: Vec<i64>,
    read: Vec<i64>,
    check: Vec<i64>,
    counts: BTreeMap<usize, usize>,
) {
    // Sum within each iteration before ranking. A has no find revalidation.
    let sum: Vec<_> = read.iter().zip(&check).map(|(r, c)| r + c).collect();
    let paired = sum.iter().zip(&baseline).map(|(c, a)| c - a).collect();
    let base = percentiles(baseline);
    let full = percentiles(sum);
    let delta = [full[0] - base[0], full[1] - base[1]];
    println!(
        "{}",
        json!({
            "find_performance":size, "pairs":PAIRS, "percentiles":[50,95], "unit":"us",
            "base_read":base, "find_read":percentiles(read), "revalidation":percentiles(check),
            "rechecks_per_click_histogram":counts, "find_total":full, "total_percentile_delta":delta, "paired_delta":percentiles(paired),
            "review_p95_over_50ms":delta[1] > 50_000
        })
    );
}

fn bind_shipping(page: &mut MatrixPage) {
    let observed = page
        .find_observation()
        .expect("missing shipping observation");
    assert_eq!(observed["coverage"], "complete");
    let matches = observed["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    let item = &matches[0];
    assert!(item["text"].as_str().unwrap().contains("Shipping $8"));
    page.bind_find(&json!({
        "scope":"loaded_document", "coverage":observed["coverage"],
        "truncated":observed["truncated"],
        "matches":[{"kind":item["kind"],"text":item["text"]}]
    }));
}

#[test]
#[ignore = "requires sandboxed Chrome on an idle benchmark host"]
fn find_performance_paired_chrome_reads() -> BrowserResult<()> {
    assert!(!MatrixPage::find_viewport_only(), "run with the C arm");
    let fixture = crate::matrix_fixtures::start_settle("counter", Duration::ZERO)?;
    let timeout = Duration::from_secs(600);
    let deadline = Instant::now() + timeout;
    let guard = || {
        if Instant::now() >= deadline {
            return Err(failure("find benchmark deadline"));
        }
        Ok(())
    };
    run_task_scenario(&fixture.url, timeout, &guard, |page| {
        page.set_navigation_goal("Choose pickup when shipping costs more than $5");
        page.snapshot_guarded(&guard)?;
        let expression = format!("{OBSERVE}({})", json!(page.navigation_goal));
        for (size, rows) in [
            ("small_20_rows", 20),
            ("medium_500_rows", 500),
            ("large_3000_rows", 3000),
            ("wrapped_240k", 0),
        ] {
            // Assign textContent directly so the HTML parser cannot split the long node.
            let setup = format!(
                r#"(() => {{
                    document.body.innerHTML = '<label><input type="checkbox">Pickup</label><div style="margin-top:200vh;width:320px"></div>';
                    const root = document.body.lastElementChild;
                    globalThis.pickup = document.querySelector('input');
                    pickup.addEventListener('change', () => globalThis.changes++);
                    if ({rows}) root.innerHTML = '<p>Product</p>'.repeat({rows}) + 'Shipping $8';
                    else root.textContent = 'stock '.repeat(40000) + 'Shipping $8';
                    return root.childNodes.length;
                }})()"#
            );
            assert_eq!(page.eval_until(&setup, deadline, &guard)?, rows + 1);
            let mut baseline = Vec::with_capacity(PAIRS);
            let mut read = Vec::with_capacity(PAIRS);
            let mut check = Vec::with_capacity(PAIRS);
            let mut counts = BTreeMap::new();
            // Warm up both paths, then alternate their order in the same document.
            for iteration in 0..=PAIRS {
                let first = iteration % 2 == 0;
                for enabled in [first, !first] {
                    page.find = Default::default();
                    if enabled {
                        page.enable_find(&["shipping".into()]);
                    }
                    page.eval_until(
                        "pickup.checked = false; globalThis.changes = 0",
                        deadline,
                        &guard,
                    )?;
                    // Use the production observation path so dispatch sees the current
                    // target resolver and observed_choices, without timing settlement.
                    let started = Instant::now();
                    let base = page.observe_with_guard(&guard)?;
                    let elapsed = started.elapsed().as_micros() as i64;
                    let observation_time = page.find.search_time;
                    assert_eq!(page.find.search_reads, usize::from(enabled));
                    assert_eq!(base["oversized"], false);
                    assert!(!base["text"].as_str().unwrap().contains("Shipping"));
                    let choice = &base["choices"][0];
                    assert_eq!(choice["inputType"], "checkbox");
                    assert_eq!(choice["current"], "false");
                    let target = choice["id"].as_str().unwrap();
                    if enabled {
                        bind_shipping(page);
                    } else {
                        assert!(page.find_observation().is_none());
                    }
                    assert!(page.find_is_current(&guard)?);
                    let before_dispatch = page.find.search_reads;
                    // This fixture updates synchronously and has no network effects.
                    // Exercise the real pointer dispatch and all pre-input checks
                    // without mixing the post-click UI idle timer into this probe.
                    page.dispatch_guarded(
                        "click",
                        target,
                        None,
                        DispatchChecks::default(),
                        &guard,
                    )?;
                    // Sum only the actual search reads, excluding mouse, layout
                    // settlement and dispatch costs common to both arms.
                    let extra = page.find.search_time - observation_time;
                    assert_eq!(
                        page.eval_until("[pickup.checked, changes, scrollY]", deadline, &guard)?,
                        json!([true, 1, 0])
                    );
                    if enabled {
                        assert!(before_dispatch > 1);
                        assert!(page.find.search_reads > before_dispatch);
                        if iteration > 0 {
                            read.push(elapsed);
                            check.push(extra.as_micros() as i64);
                            *counts.entry(page.find.search_reads - 1).or_default() += 1;
                        } else {
                            let cancelled = || Err(failure("cancelled"));
                            assert!(page.find_is_current(&cancelled).is_err());
                            assert!(page.observe_with_find(&expression, &cancelled).is_err());
                            assert!(page.find_observation().is_none());
                        }
                    } else {
                        assert_eq!(page.find.search_reads, 0);
                        if iteration > 0 {
                            baseline.push(elapsed);
                        }
                    }
                }
            }
            report(size, baseline, read, check, counts);
        }
        Ok(())
    })
}
