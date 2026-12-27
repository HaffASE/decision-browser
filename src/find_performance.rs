//! Local, paired Chrome measurements. Run the ignored test with
//! --features find-benchmark and --nocapture to see the per-size JSON.
#![cfg(feature = "find-benchmark")]

use super::*;

const PAIRS: usize = 30;

fn percentiles(mut samples: Vec<i64>) -> [i64; 2] {
    samples.sort_unstable();
    [50, 95].map(|p| samples[(PAIRS * p).div_ceil(100) - 1])
}

fn report(size: &str, baseline: Vec<i64>, read: Vec<i64>, check: Vec<i64>) {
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
            "find_total":full, "total_percentile_delta":delta, "paired_delta":percentiles(paired),
            "review_p95_over_50ms":delta[1] > 50_000
        })
    );
}

#[test]
#[ignore = "requires sandboxed Chrome on an idle benchmark host"]
fn find_performance_paired_chrome_reads() -> BrowserResult<()> {
    assert!(!MatrixPage::find_viewport_only(), "run with the C arm");
    let fixture = crate::matrix_fixtures::start_settle("counter", Duration::ZERO)?;
    let timeout = Duration::from_secs(120);
    let deadline = Instant::now() + timeout;
    let guard = || {
        if Instant::now() >= deadline {
            return Err(failure("find benchmark deadline"));
        }
        Ok(())
    };
    run_task_scenario(&fixture.url, timeout, &guard, |page| {
        page.set_navigation_goal("Inspect shipping");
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
                    document.body.innerHTML = '<button>Details</button><div style="margin-top:200vh;width:320px"></div>';
                    const root = document.body.lastElementChild;
                    if ({rows}) root.innerHTML = '<p>Product</p>'.repeat({rows}) + 'Shipping $8';
                    else root.textContent = 'stock '.repeat(40000) + 'Shipping $8';
                    return root.childNodes.length;
                }})()"#
            );
            assert_eq!(page.eval_until(&setup, deadline, &guard)?, rows + 1);
            let mut baseline = Vec::with_capacity(PAIRS);
            let mut read = Vec::with_capacity(PAIRS);
            let mut check = Vec::with_capacity(PAIRS);
            // Warm up both paths, then alternate their order in the same document.
            for iteration in 0..=PAIRS {
                let first = iteration % 2 == 0;
                for enabled in [first, !first] {
                    page.find = Default::default();
                    if enabled {
                        page.enable_find(&["shipping".into()]);
                    }
                    let started = Instant::now();
                    let base = page.observe_with_find(&expression, &guard)?;
                    let elapsed = started.elapsed().as_micros() as i64;
                    assert_eq!(base["oversized"], false);
                    assert!(!base["text"].as_str().unwrap().contains("Shipping"));
                    if !enabled {
                        assert!(page.find_observation().is_none());
                        if iteration > 0 {
                            baseline.push(elapsed);
                        }
                        continue;
                    }
                    let observed = page.find_observation().unwrap();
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
                    let started = Instant::now();
                    let current = page.find_is_current(&guard)?;
                    let revalidation = started.elapsed().as_micros() as i64;
                    assert!(current);
                    if iteration > 0 {
                        read.push(elapsed);
                        check.push(revalidation);
                    } else {
                        let cancelled = || Err(failure("cancelled"));
                        assert!(page.find_is_current(&cancelled).is_err());
                        assert!(page.observe_with_find(&expression, &cancelled).is_err());
                        assert!(page.find_observation().is_none());
                    }
                }
            }
            report(size, baseline, read, check);
        }
        Ok(())
    })
}
