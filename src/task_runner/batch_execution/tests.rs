mod qualification;

use super::*;

use crate::task_runner::{
    ActionMenu, ExistingTabPresentation, Provider, RecoveryDispatch, RunControl, TaskExecution,
    TaskOutcome, execute_with_policy,
};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn action_batches_configuration_is_closed_and_strict_is_a_non_batch_control() {
    assert_eq!(BatchMode::parse(""), Some(BatchMode::Off));
    assert_eq!(BatchMode::parse("off"), Some(BatchMode::Off));
    assert_eq!(BatchMode::parse("strict"), Some(BatchMode::Strict));
    assert!(!BatchMode::Strict.offers_groups());
    assert!(!BatchMode::Off.offers_groups());
    assert!(BatchMode::parse("fields").unwrap().offers_groups());
    assert!(BatchMode::parse("mixed").unwrap().offers_groups());
    for invalid in ["1", "true", "mixed ", "all", "strict,fields"] {
        assert!(BatchMode::parse(invalid).is_none());
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Decline,
    Cancel,
    Expire,
    LoseInsertAck,
    Drift,
    Traffic,
    Conflict,
    AdmittedDrift,
    AdmittedTraffic,
}

thread_local! {
    static AFTER_PREFIX: Cell<Option<Stop>> = const { Cell::new(None) };
}

pub(super) fn inject_after_prefix(page: &mut MatrixPage, group: &mut Pending) -> BrowserResult<()> {
    match AFTER_PREFIX.take() {
        Some(Stop::Conflict) => group.plan.targets[group.confirmed].clear(),
        Some(Stop::Drift) => page.inject_batch_prefix_change(false)?,
        Some(Stop::Traffic) => page.inject_batch_prefix_change(true)?,
        _ => {}
    }
    Ok(())
}

struct Control {
    stop: Option<(u64, Stop)>,
    cancelled: Cell<bool>,
    proposals: RefCell<Vec<Value>>,
}

impl RunControl for Control {
    fn cancelled(&self) -> bool {
        self.cancelled.get()
    }

    fn approve(&self, scope: Value) -> Result<(), &'static str> {
        assert_eq!(scope["kind"], "alpha");
        Ok(())
    }

    fn approve_step(&self, scope: Value) -> Result<Option<Instant>, &'static str> {
        assert_eq!(scope["kind"], "beta");
        assert_eq!(scope["classification"], "ordinary");
        assert_eq!(scope["operation"], "fill");
        let ordinal = scope["action_ordinal"].as_u64().unwrap();
        let mut proposals = self.proposals.borrow_mut();
        assert_eq!(ordinal, proposals.len() as u64 + 1);
        assert_eq!(scope["input_value"], ["Alice", "Paris"][proposals.len()]);
        proposals.push(scope);
        if let Some((at, stop)) = self.stop
            && at == ordinal
        {
            match stop {
                Stop::Decline => return Err("admission_declined"),
                Stop::Cancel => self.cancelled.set(true),
                Stop::Expire => return Ok(Some(Instant::now())),
                Stop::LoseInsertAck => crate::browser::LOSE_FIRST_INSERT_ACK.set(Some(0)),
                Stop::Drift | Stop::Traffic | Stop::Conflict => AFTER_PREFIX.set(Some(stop)),
                Stop::AdmittedDrift => AFTER_ADMISSION_TRAFFIC.set(Some(false)),
                Stop::AdmittedTraffic => AFTER_ADMISSION_TRAFFIC.set(Some(true)),
            }
        }
        Ok(None)
    }
}

fn run(url: &str, stop: Option<(u64, Stop)>, bytes: u64) -> TaskOutcome {
    let control = Control {
        stop,
        cancelled: Cell::new(false),
        proposals: RefCell::new(Vec::new()),
    };
    let result = execute_with_policy(
        &json!({
            "goal":"Fill the supplied required fields",
            "start_url":url, "values":{"First name":"Alice","City":"Paris"},
            "checks":[{"kind":"value","target":"#first","expected":"Alice"},
                      {"kind":"value","target":"#city","expected":"Paris"}],
            "limits":{"max_steps":3,"max_provider_calls":2,"max_input_bytes":bytes,"max_seconds":30}
        }),
        TaskExecution::Model(Provider::Local, None),
        &control,
        ExistingTabPresentation::Foreground,
        ActionMenu::All,
        BatchMode::Fields,
    );
    assert_eq!(
        control.proposals.borrow().len() as u64,
        stop.map_or(2, |s| s.0),
        "{:?} {:?}",
        result.reason,
        result.evidence
    );
    assert_eq!(result.usage["calls"], 1);
    result
}

// Run the real Local provider in a clean child environment. Changing process-wide
// provider settings here would race unrelated tests running in the same binary.
fn with_form(expected_calls: usize, test: impl FnOnce(&str)) {
    if let Ok(port) = std::env::var("TEST_BATCH_FORM_PORT") {
        let url = format!("http://127.0.0.1:{}/", port.parse::<u16>().unwrap());
        assert_eq!(
            std::env::var("DECISION_BROWSER_PROVIDER").as_deref(),
            Ok("local")
        );
        assert_eq!(
            std::env::var("DECISION_BROWSER_ENDPOINT").unwrap(),
            format!("{url}v1/systemone")
        );
        test(&url);
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            std::thread::current().name().unwrap(),
        ])
        .env_clear()
        .env(
            "TEST_BATCH_FORM_PORT",
            listener.local_addr().unwrap().port().to_string(),
        )
        .env(
            "DECISION_BROWSER_CHROME",
            crate::browser::chrome_executable().unwrap(),
        )
        .env("DECISION_BROWSER_PROVIDER", "local")
        .env("DECISION_BROWSER_ENDPOINT", format!("{url}/v1/systemone"))
        .env("DECISION_BROWSER_MODEL", "nimble-latest")
        .spawn()
        .unwrap();
    let mut served = 0;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            assert_eq!(served, expected_calls);
            break;
        }
        let (mut stream, _) = match listener.accept() {
            Ok(connection) => connection,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or_default() == 0 {
            continue;
        }
        let mut size = 0;
        for header in reader.by_ref().lines() {
            let header = header.unwrap();
            if header.is_empty() {
                break;
            }
            if let Some(n) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                size = n.parse().unwrap();
                assert!(size < 262144);
            }
        }
        let (kind, body) = if line.starts_with("POST /v1/systemone ") {
            served += 1;
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            (
                "application/json",
                decision(&serde_json::from_slice(&body).unwrap()),
            )
        } else {
            assert!(line.starts_with("GET / ") || line.starts_with("GET /favicon.ico"));
            (
                "text/html",
                r#"<!doctype html><link rel="icon" href="data:,"><form method="post" action="/save">
                <label>First name<input id="first" name="first" required></label>
                <label>City<input id="city" name="city" required></label>
                <button>Save</button></form>"#
                    .to_owned(),
            )
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
}

fn decision(request: &Value) -> String {
    let options = request["questions"]["action"]["criteria"]
        .as_object()
        .unwrap();
    let (key, _) = ["Batch ", "Fill \"First name\""]
        .into_iter()
        .find_map(|prefix| {
            options
                .iter()
                .find(|(_, v)| v.as_str().unwrap().starts_with(prefix))
        })
        .unwrap_or_else(|| panic!("unexpected choices: {options:?}"));
    let probabilities = options
        .keys()
        .map(|k| (k.clone(), json!(if k == key { 1.0 } else { 0.0 })))
        .collect::<serde_json::Map<_, _>>();
    json!({"model":"nimble-latest","usage":{"input_tokens":1,"output_tokens":1},
        "answers":{"action":{"type":"choice","choice":key,"confidence":1,"probabilities":probabilities}}}).to_string()
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_each_fill_needs_its_own_live_admission() {
    with_form(6, |url| {
        for (stop, reason, terminal) in [
            (Stop::Decline, "admission_declined", "blocked"),
            (Stop::Cancel, "cancelled", "cancelled"),
            (Stop::Expire, "admission_expired", "blocked"),
        ] {
            for at in [1, 2] {
                let result = run(url, Some((at, stop)), 262144);
                assert_eq!(
                    result.reason.as_deref(),
                    Some(reason),
                    "{:?}",
                    result.evidence
                );
                assert_eq!(result.terminal, terminal);
                assert_eq!(result.usage["steps"], at - 1);
                assert!(result.artifacts.is_empty());
                let recovery = result.recovery.unwrap();
                assert_eq!(recovery.action_ordinal, Some(at));
                assert_eq!(recovery.dispatch, RecoveryDispatch::NotDispatched);
                assert!(!recovery.continuation_available);
                assert!(result.evidence.contains(&format!(
                    "batches:offered=1 selected=1 planned=2 confirmed={} stopped=1",
                    at - 1
                )));
            }
        }
    });
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_per_call_input_budget_keeps_the_single_fill_one_byte_below() {
    with_form(4, |url| {
        let full = run(url, None, 262144);
        assert_eq!(full.terminal, "verified");
        assert_eq!(full.usage["steps"], 2);
        let size = full.usage["input_bytes"].as_u64().unwrap();
        for allowance in [size - 1, size, size + 1] {
            let result = run(url, Some((1, Stop::Decline)), 2 * allowance);
            assert_eq!(result.reason.as_deref(), Some("admission_declined"));
            assert_eq!(result.usage["steps"], 0);
            assert_eq!(
                result
                    .evidence
                    .iter()
                    .any(|e| e.starts_with("batches:offered=1 selected=1 ")),
                allowance >= size
            );
            assert!(result.usage["input_bytes"].as_u64().unwrap() <= allowance);
        }
    });
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_lost_first_insert_ack_never_replays_or_continues() {
    with_form(1, |url| {
        let result = run(url, Some((1, Stop::LoseInsertAck)), 262144);
        assert_eq!(crate::browser::LOSE_FIRST_INSERT_ACK.replace(None), Some(1));
        assert_eq!(result.terminal, "outcome_unknown");
        assert_eq!(result.reason.as_deref(), Some("action_outcome_unknown"));
        assert_eq!(result.usage["steps"], 1);
        assert!(result.artifacts.is_empty());
        assert!(
            result
                .evidence
                .iter()
                .any(|e| e == "batches:offered=1 selected=1 planned=2 confirmed=0 stopped=1")
        );
        let recovery = result.recovery.unwrap();
        assert_eq!(recovery.action_ordinal, Some(1));
        assert_eq!(recovery.dispatch, RecoveryDispatch::MayHaveBeenDispatched);
        assert!(!recovery.continuation_available);
        let proof = &recovery.to_value()["proof"];
        assert_eq!(proof["operation"], "fill");
        assert_eq!(proof["input_phase"], "before_insert_text");
        assert_eq!(proof["input_completion"], "unknown");
        assert_eq!(proof["released_controls"], "acknowledged");
        assert_eq!(proof["effect_correlation"], "unknown");
    });
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_stale_suffix_keeps_the_last_confirmed_proof() {
    with_form(3, |url| {
        for (stop, terminal, code) in [
            (Stop::Drift, "verification_failed", "postcondition_failed"),
            (
                Stop::Conflict,
                "verification_failed",
                "postcondition_failed",
            ),
            (Stop::Traffic, "outcome_unknown", "outcome_unknown"),
        ] {
            let result = run(url, Some((1, stop)), 262144);
            assert!(AFTER_PREFIX.take().is_none());
            assert_eq!(result.terminal, terminal, "{:?}", result.evidence);
            assert_eq!(result.usage["steps"], 1);
            assert!(
                result
                    .evidence
                    .contains(&format!("batch_stop:reason={code}"))
            );
            assert!(
                result.evidence.iter().any(|record| record
                    == "batches:offered=1 selected=1 planned=2 confirmed=1 stopped=1")
            );
            let recovery = result.recovery.unwrap();
            assert_eq!(recovery.action_ordinal, Some(1));
            assert_eq!(recovery.dispatch, RecoveryDispatch::Completed);
            assert!(!recovery.continuation_available);
            let proof = &recovery.to_value()["proof"];
            assert_eq!(proof["operation"], "fill");
            assert_eq!(proof["input_phase"], "completed");
            assert_eq!(proof["input_completion"], "acknowledged");
        }
    });
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_stale_after_second_admission_keeps_undispatched_proof() {
    with_form(2, |url| {
        for (stop, terminal, reason) in [
            (
                Stop::AdmittedDrift,
                "verification_failed",
                "verification_failed",
            ),
            (
                Stop::AdmittedTraffic,
                "outcome_unknown",
                "action_outcome_unknown",
            ),
        ] {
            let result = run(url, Some((2, stop)), 262144);
            assert!(AFTER_ADMISSION_TRAFFIC.take().is_none());
            assert_eq!(result.terminal, terminal, "{:?}", result.evidence);
            assert_eq!(result.reason.as_deref(), Some(reason));
            assert_eq!(result.usage["steps"], 1);
            assert!(
                result.evidence.iter().any(|record| record
                    == "batches:offered=1 selected=1 planned=2 confirmed=1 stopped=1")
            );
            let recovery = result.recovery.unwrap();
            assert_eq!(recovery.action_ordinal, Some(2));
            assert_eq!(recovery.dispatch, RecoveryDispatch::NotDispatched);
            assert!(!recovery.continuation_available);
            let proof = &recovery.to_value()["proof"];
            assert_eq!(proof["operation"], "fill");
            assert_eq!(proof["input_phase"], "before_input");
            assert_eq!(proof["input_completion"], "not_dispatched");
        }
    });
}
