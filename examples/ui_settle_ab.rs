use decision_browser_rust_cdp::{browser, matrix_fixtures};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const CASES: [&str; 5] = [
    "counter",
    "autocomplete",
    "delayed_menu",
    "loading_overlay",
    "background_stream",
];
const SOURCE_REVISION: &str = match option_env!("DECISION_BROWSER_SOURCE_REVISION") {
    Some(revision) => revision,
    None => "unrecorded",
};
const SOURCE_DIRTY: &str = match option_env!("DECISION_BROWSER_SOURCE_DIRTY") {
    Some(dirty) => dirty,
    None => "unknown",
};

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn digest(path: &Path) -> Result<String> {
    Ok(Sha256::digest(fs::read(path)?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut output = OpenOptions::new().write(true).create_new(true).open(path)?;
    serde_json::to_writer_pretty(&mut output, value)?;
    output.write_all(b"\n")?;
    output.sync_all()?;
    Ok(())
}

fn actions(name: &str) -> Vec<(&'static str, &'static str, Option<&'static str>)> {
    match name {
        "counter" | "background_stream" => vec![("click", "Increase", None); 3],
        "autocomplete" => vec![
            ("fill", "Search", Some("orbital")),
            ("click", "Orbital mechanics", None),
        ],
        "delayed_menu" => vec![("click", "Open sections", None), ("click", "Science", None)],
        "loading_overlay" => vec![
            ("click", "Load result", None),
            ("click", "Confirm result", None),
        ],
        _ => Vec::new(),
    }
}

fn sample(name: &str, delay_ms: u64) -> Result<Value> {
    if !CASES.contains(&name) || delay_ms > 2000 {
        return Err("unknown case or delay outside 0..=2000 ms".into());
    }
    let started = Instant::now();
    let fixture = matrix_fixtures::start_settle(name, Duration::from_millis(delay_ms))?;
    let checks = fixture
        .checks
        .as_array()
        .ok_or("fixture checks missing")?
        .iter()
        .map(|check| {
            if check["type"] != "text_equals" {
                return Err("unexpected UI settlement check".into());
            }
            Ok(json!({"kind":"text", "target":check["target"], "expected":check["value"]}))
        })
        .collect::<Result<Vec<_>>>()?;
    let fixture_ms = ms(started.elapsed());
    let browser_started = Instant::now();
    let mut entered_at = None;
    let mut browser_ms = 0.0;
    let mut phase = Value::Null;
    let mut settlement = Value::Null;
    let mut completed_actions = 0;
    let mut input_unobserved = false;
    let mut snapshots = 0;
    let mut verified = false;
    let result =
        browser::run_task_scenario(&fixture.url, Duration::from_secs(20), &|| Ok(()), |page| {
            let entered = Instant::now();
            entered_at = Some(entered);
            let deadline = entered + Duration::from_secs(15);
            let interaction = (|| -> Result<()> {
                for (operation, label, value) in actions(name) {
                    let target = loop {
                        if Instant::now() >= deadline {
                            return Err(format!("timed out waiting for {label}").into());
                        }
                        let snapshot = page.snapshot()?;
                        snapshots += 1;
                        let choice = snapshot["choices"]
                            .as_array()
                            .ok_or("snapshot choices missing")?
                            .iter()
                            .find(|choice| choice["label"] == label);
                        if let Some(choice) = choice {
                            break choice["id"].as_str().ok_or("target id missing")?.to_owned();
                        }
                        thread::sleep(Duration::from_millis(10));
                    };
                    input_unobserved = true;
                    page.act_guarded(operation, &target, value, &|| {
                        if Instant::now() >= deadline {
                            Err("sample deadline exceeded".into())
                        } else {
                            Ok(())
                        }
                    })?;
                    input_unobserved = false;
                    completed_actions += 1;
                }
                loop {
                    if Instant::now() >= deadline {
                        return Err("completion check deadline exceeded".into());
                    }
                    page.snapshot()?;
                    snapshots += 1;
                    if page.read_public_checks(&checks)? {
                        verified = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(())
            })();
            let timings = page.phase_timings();
            phase = json!({
                "dispatch_ms": ms(timings.dispatch),
                "settle_ms": ms(timings.settle),
                "observe_ms": ms(timings.observe),
                "verify_ms": ms(timings.verify)
            });
            settlement = json!({
                "ready": timings.ui_ready,
                "window_elapsed": timings.ui_window_elapsed,
                "document_changed": timings.ui_document_changed
            });
            browser_ms = ms(entered.elapsed());
            interaction
        });
    let browser_total_ms = ms(browser_started.elapsed());
    let startup_ms = entered_at.map(|at| ms(at.duration_since(browser_started)));
    let cleanup_ms = startup_ms.map(|startup| (browser_total_ms - startup - browser_ms).max(0.0));
    let oracle = fixture.oracle()?;
    let exact_effects = oracle["success"] == true && oracle["observed"] == oracle["expected"];
    let success = result.is_ok() && verified && exact_effects;
    let error = result.err().map(|error| error.to_string());
    drop(fixture);
    Ok(json!({
        "schema": "decision-browser-ui-settle-sample-v1",
        "case": name,
        "delay_ms": delay_ms,
        "source_revision": SOURCE_REVISION,
        "source_tree_dirty": SOURCE_DIRTY,
        "executable_sha256": digest(&std::env::current_exe()?)?,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "browser_mode": "isolated",
        "profile": "fresh for every sample",
        "policy": "fixed actions, fresh snapshot before each dispatch, no mutation retries",
        "provider_calls": 0,
        "verified": success,
        "checks_passed": verified,
        "exact_effects": exact_effects,
        "outcome_unknown": input_unobserved,
        "extra_effects": oracle["observed"].as_array().map(Vec::len)
            > oracle["expected"].as_array().map(Vec::len),
        "oracle": oracle,
        "completed_actions": completed_actions,
        "snapshots": snapshots,
        "fixture_startup_ms": fixture_ms,
        "browser_startup_ms": startup_ms,
        "browser_ms": browser_ms,
        "browser_cleanup_ms": cleanup_ms,
        "end_to_end_ms": ms(started.elapsed()),
        "phases": phase,
        "settlement": settlement,
        "error": error
    }))
}

fn percentile(values: &mut [f64], quantile: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let position = quantile * (values.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    Some(values[lower] + (values[upper] - values[lower]) * (position - lower as f64))
}

fn metrics(samples: &[Value], case: &str, side: &str, field: &str) -> Value {
    let mut values = samples
        .iter()
        .filter(|sample| {
            sample["case"] == case && sample["side"] == side && sample["verified"] == true
        })
        .filter_map(|sample| {
            sample
                .pointer(field)
                .or_else(|| sample.get(field))
                .and_then(Value::as_f64)
        })
        .collect::<Vec<_>>();
    let median = percentile(&mut values, 0.5);
    let p95 = percentile(&mut values, 0.95);
    json!({"n": values.len(), "median_ms": median, "p95_ms": p95})
}

fn summarize(samples: &[Value], pairs: usize) -> Value {
    let mut results = Vec::new();
    let mut all_passed = true;
    for case in CASES {
        let baseline = metrics(samples, case, "baseline", "browser_ms");
        let candidate = metrics(samples, case, "candidate", "browser_ms");
        let baseline_total = metrics(samples, case, "baseline", "end_to_end_ms");
        let candidate_total = metrics(samples, case, "candidate", "end_to_end_ms");
        let ratio = |a: &Value, b: &Value| {
            Some(b["median_ms"].as_f64()? / a["median_ms"].as_f64()?)
                .filter(|ratio| ratio.is_finite())
        };
        let browser_ratio = ratio(&baseline, &candidate);
        let total_ratio = ratio(&baseline_total, &candidate_total);
        let requires_speedup = matches!(case, "autocomplete" | "delayed_menu");
        let sample_count = samples
            .iter()
            .filter(|sample| sample["case"] == case)
            .count();
        let complete =
            sample_count == pairs * 2 && baseline["n"] == pairs && candidate["n"] == pairs;
        let passed = complete
            && total_ratio.is_some_and(|ratio| ratio <= 1.05)
            && (!requires_speedup || browser_ratio.is_some_and(|ratio| ratio <= 0.90));
        all_passed &= passed;
        let phases = ["dispatch", "settle", "observe", "verify"]
            .map(|phase| {
                let field = format!("/phases/{phase}_ms");
                (
                    phase,
                    json!({
                        "baseline": metrics(samples, case, "baseline", &field),
                        "candidate": metrics(samples, case, "candidate", &field)
                    }),
                )
            })
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        results.push(json!({
            "case": case,
            "baseline_browser": baseline,
            "candidate_browser": candidate,
            "baseline_end_to_end": baseline_total,
            "candidate_end_to_end": candidate_total,
            "phases": phases,
            "browser_median_ratio": browser_ratio,
            "end_to_end_median_ratio": total_ratio,
            "required_browser_median_ratio_max": if requires_speedup { Some(0.9) } else { None },
            "required_end_to_end_median_ratio_max": 1.05,
            "all_samples_verified": complete,
            "passed": passed
        }));
    }
    json!({"passed": all_passed && pairs >= 10, "qualification_pairs": pairs >= 10, "cases": results})
}

fn compare(
    baseline: &Path,
    candidate: &Path,
    output: &Path,
    pairs: usize,
    delay_ms: u64,
) -> Result<bool> {
    if pairs == 0 || pairs > 100 || delay_ms > 2000 {
        return Err("pairs must be 1..=100 and delay 0..=2000 ms".into());
    }
    let baseline = baseline.canonicalize()?;
    let candidate = candidate.canonicalize()?;
    let chrome = PathBuf::from(std::env::var_os("DECISION_BROWSER_CHROME").ok_or(
        "set DECISION_BROWSER_CHROME to the same absolute Chrome executable for both builds",
    )?);
    if !chrome.is_absolute() || !chrome.is_file() {
        return Err("DECISION_BROWSER_CHROME must be an existing absolute executable".into());
    }
    let version = Command::new(&chrome).arg("--version").output()?;
    if !version.status.success() {
        return Err("Chrome --version failed".into());
    }
    fs::create_dir(output)?;
    let output = output.canonicalize()?;
    let executables = BTreeMap::from([("baseline", baseline), ("candidate", candidate)])
        .into_iter()
        .map(|(side, path)| {
            let sha = digest(&path)?;
            Ok((side, (path, sha)))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut samples = Vec::new();
    let mut sequence = 0;
    for case in CASES {
        for pair in 0..pairs {
            let order = if pair % 2 == 0 {
                ["baseline", "candidate"]
            } else {
                ["candidate", "baseline"]
            };
            for side in order {
                let (executable, sha) = &executables[side];
                let started = Instant::now();
                let child = Command::new(executable)
                    .args(["sample", case, &delay_ms.to_string()])
                    .env("DECISION_BROWSER_CHROME", &chrome)
                    .output()?;
                let raw_path = output.join(format!("{sequence:03}-{case}-{pair:02}-{side}.json"));
                let stderr_path = raw_path.with_extension("stderr.log");
                fs::write(&stderr_path, &child.stderr)?;
                let mut report: Value = serde_json::from_slice(&child.stdout).unwrap_or_else(
                    |_| json!({"verified": false, "error": "sample returned invalid JSON"}),
                );
                let provenance_valid = report["executable_sha256"] == *sha
                    && report["case"] == case
                    && report["delay_ms"] == delay_ms
                    && report["source_tree_dirty"] == "false"
                    && report["source_revision"].as_str().is_some_and(|revision| {
                        revision.len() == 40
                            && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
                    });
                report["verified"] =
                    json!(report["verified"] == true && child.status.success() && provenance_valid);
                report["case"] = json!(case);
                report["side"] = json!(side);
                report["pair"] = json!(pair);
                report["sequence"] = json!(sequence);
                report["pair_order"] = json!(order);
                report["launch_phase"] = json!(if pair == 0 {
                    "first fresh-profile pair"
                } else {
                    "repeated fresh-profile pair"
                });
                report["process_wall_ms"] = json!(ms(started.elapsed()));
                report["exit_code"] = json!(child.status.code());
                report["provenance_valid"] = json!(provenance_valid);
                write_json(&raw_path, &report)?;
                println!(
                    "{}",
                    json!({"case": case, "pair": pair, "side": side, "verified": report["verified"], "browser_ms": report["browser_ms"]})
                );
                samples.push(report);
                sequence += 1;
            }
        }
    }
    let summary = summarize(&samples, pairs);
    let revisions = |side: &str| {
        samples
            .iter()
            .filter(|s| s["side"] == side)
            .map(|s| s["source_revision"].clone())
            .collect::<Vec<_>>()
    };
    let report = json!({
        "schema": "decision-browser-ui-settle-ab-v1",
        "pairs_per_case": pairs,
        "delay_ms": delay_ms,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "chrome_executable": chrome,
        "chrome_version": String::from_utf8_lossy(&version.stdout).trim(),
        "baseline_executable_sha256": executables["baseline"].1,
        "candidate_executable_sha256": executables["candidate"].1,
        "baseline_source_revisions": revisions("baseline"),
        "candidate_source_revisions": revisions("candidate"),
        "thresholds_fixed_before_samples": {"autocomplete_and_delayed_menu_browser_ratio_max": 0.9, "all_end_to_end_ratio_max": 1.05},
        "sampling": "alternating AB/BA pairs; sequential; fresh browser process and profile in every sample; first pair separately labeled; no discarded samples or mutation retries",
        "summary": summary,
        "samples": samples
    });
    write_json(&output.join("report.json"), &report)?;
    println!(
        "{}",
        json!({"report": output.join("report.json"), "passed": summary["passed"]})
    );
    Ok(summary["passed"] == true)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let passed = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["sample", name, delay] => {
            let report = sample(name, delay.parse()?)?;
            println!("{}", serde_json::to_string(&report)?);
            report["verified"] == true
        }
        ["compare", baseline, candidate, output, pairs, delay] => compare(
            Path::new(baseline), Path::new(candidate), Path::new(output), pairs.parse()?, delay.parse()?,
        )?,
        _ => return Err("usage: ui_settle_ab sample CASE DELAY_MS | compare BASELINE CANDIDATE NEW_OUTPUT_DIR PAIRS DELAY_MS".into()),
    };
    if !passed {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualification_rejects_missing_or_failed_samples() {
        let samples = CASES
            .into_iter()
            .flat_map(|case| {
                (0..10).flat_map(move |_| {
                    ["baseline", "candidate"].into_iter().map(move |side| {
                        json!({
                            "case": case, "side": side, "verified": true,
                            "browser_ms": if side == "baseline" { 100.0 } else { 80.0 },
                            "end_to_end_ms": 1000.0
                        })
                    })
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(summarize(&samples, 10)["passed"], true);
        let mut failed = samples.clone();
        failed[0]["verified"] = json!(false);
        assert_eq!(summarize(&failed, 10)["passed"], false);
        assert_eq!(summarize(&samples[..99], 10)["passed"], false);
        assert_eq!(summarize(&samples, 1)["passed"], false);
    }

    #[test]
    fn qualification_preserves_the_per_case_regression_limits() {
        let mut samples = CASES.into_iter().flat_map(|case| {
            (0..10).flat_map(move |_| {
                ["baseline", "candidate"].into_iter().map(move |side| json!({
                    "case": case, "side": side, "verified": true,
                    "browser_ms": if side == "baseline" { 100.0 } else { 80.0 },
                    "end_to_end_ms": if case == "counter" && side == "candidate" { 1060.0 } else { 1000.0 }
                }))
            })
        }).collect::<Vec<_>>();
        assert_eq!(summarize(&samples, 10)["passed"], false);
        for sample in &mut samples {
            sample["end_to_end_ms"] = json!(1000.0);
            if sample["case"] == "autocomplete" && sample["side"] == "candidate" {
                sample["browser_ms"] = json!(95.0);
            }
        }
        assert_eq!(summarize(&samples, 10)["passed"], false);
    }
}
