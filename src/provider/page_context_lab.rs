//! Opt-in measurements at the Luna decision transport boundary.
use super::{MatrixDecision, Provider, ProviderResult, ProviderSession, failure};
use crate::task_runner::page_context::{Measurement, Mode};
use serde_json::{Value, json};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub(super) struct Lab {
    mode: Mode,
    session: u64,
    ordinal: AtomicU64,
    #[cfg(test)]
    pub(super) script: Option<Script>,
}

impl Lab {
    pub(super) fn configured(provider: Provider) -> Option<Self> {
        if !cfg!(feature = "page-context-lab") || !matches!(provider, Provider::Luna) {
            return None;
        }
        let mode = match std::env::var("DECISION_BROWSER_PAGE_CONTEXT")
            .ok()?
            .as_str()
        {
            "a" => Mode::A,
            "shadow" => Mode::Shadow,
            "b1" => Mode::B1,
            _ => return None,
        };
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Some(Self {
            mode,
            session: NEXT.fetch_add(1, Ordering::Relaxed),
            ordinal: AtomicU64::new(1),
            #[cfg(test)]
            script: None,
        })
    }
}

impl ProviderSession {
    pub(crate) fn page_context_mode(&self) -> Mode {
        self.lab.as_ref().map_or(Mode::A, |lab| lab.mode)
    }
}

// No page-derived strings or hashes cross this boundary. A missing receipt (even
// after a successful send) leaves the attempt unresolved for the external ledger.
pub(super) struct Audit<'a> {
    lab: &'a Lab,
    fields: Value,
    started: Option<Instant>,
}

impl<'a> Audit<'a> {
    pub(super) fn prepare(
        lab: Option<&'a Lab>,
        measurement: Option<&Measurement>,
        bytes: &[u8],
    ) -> ProviderResult<Option<Self>> {
        if let Some(m) = measurement
            && (lab.is_none_or(|l| l.mode != m.mode) || bytes != m.selected())
        {
            return Err(failure("page_context_wire_mismatch"));
        }
        let Some(lab) = lab else { return Ok(None) };
        #[cfg(test)]
        if lab.script.is_some() {
            return Ok(None);
        }
        let fields = json!({
            "event":"page_context",
            "session":lab.session,
            "mode":match lab.mode { Mode::A=>"a", Mode::Shadow=>"shadow", Mode::B1=>"b1" },
            "baseline_bytes":measurement.map_or(bytes.len(), |m|m.baseline.len()),
            "candidate_bytes":measurement.and_then(|m|m.candidate.as_ref().map(Vec::len)),
            "request_bytes":bytes.len(),
            "transformed":measurement.is_some_and(|m|m.baseline!=bytes),
            "reason":measurement.map_or("baseline", |m|m.reason)
        });
        Ok(Some(Self {
            lab,
            fields,
            started: None,
        }))
    }

    fn emit(&mut self, status: &str) {
        self.fields["status"] = json!(status);
        let _ = writeln!(std::io::stderr().lock(), "{}", self.fields);
    }

    pub(super) fn start(&mut self) {
        self.fields["ordinal"] = json!(self.lab.ordinal.fetch_add(1, Ordering::Relaxed));
        self.emit("attempt");
        self.started = Some(Instant::now());
    }

    pub(super) fn received(mut self, result: &MatrixDecision) {
        if let Some(start) = self.started.take() {
            self.fields["elapsed_us"] = json!(start.elapsed().as_micros());
            self.fields["input_tokens"] = json!(result.input_tokens);
            self.fields["output_tokens"] = json!(result.output_tokens);
            self.emit("received");
        }
    }
}

impl Drop for Audit<'_> {
    fn drop(&mut self) {
        if self.started.is_some() {
            self.emit("unknown");
        }
    }
}

// The stub exists only in unit-test builds. Capture it at session construction
// so the choosing thread can differ from the task's browser thread.
#[cfg(test)]
type Script = std::sync::Arc<dyn Fn(&[u8], Option<&Measurement>) -> usize + Send + Sync>;

#[cfg(test)]
thread_local! {
    static SCRIPT: std::cell::RefCell<Option<(Mode, Script)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn offline_luna<T>(
    mode: Mode,
    choose: impl Fn(&[u8], Option<&Measurement>) -> usize + Send + Sync + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Reset(Option<(Mode, Script)>);
    impl Drop for Reset {
        fn drop(&mut self) {
            SCRIPT.replace(self.0.take());
        }
    }
    let _reset = Reset(SCRIPT.replace(Some((mode, std::sync::Arc::new(choose)))));
    run()
}

#[cfg(test)]
pub(super) fn offline_session() -> Option<ProviderSession> {
    let (mode, script) = SCRIPT.with_borrow(Clone::clone)?;
    let provider = Provider::Luna;
    Some(ProviderSession {
        provider,
        client: reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap(),
        key: None,
        endpoint: String::new(),
        model: provider.model().into(),
        max_choices: provider.max_choices(),
        text: None,
        lab: Some(Lab {
            mode,
            session: 0,
            ordinal: AtomicU64::new(1),
            script: Some(script),
        }),
    })
}

#[cfg(test)]
pub(super) fn scripted_decision(
    script: &Script,
    bytes: &[u8],
    count: usize,
    limit: u64,
    measurement: Option<&Measurement>,
    before_send: impl FnOnce() -> Option<std::time::Duration>,
) -> ProviderResult<MatrixDecision> {
    if before_send().ok_or_else(|| failure("cancelled"))?.is_zero() {
        return Err(failure("budget_limit"));
    }
    let index = script(bytes, measurement);
    let probabilities: Vec<_> = (0..count)
        .map(|i| json!({"value":format!("c{i}"),"probability":u8::from(i==index)}))
        .collect();
    let response = json!({
        "model": Provider::Luna.model(),
        "usage": {"input_tokens": 0, "output_tokens": 0},
        "answers": [{
            "type":"choice", "name":"action", "choice":format!("c{index}"),
            "confidence":1, "probabilities":probabilities
        }]
    });
    let size = response.to_string().len();
    if size as u64 > limit {
        return Err(failure("output_limit"));
    }
    Provider::Luna.matrix_response(&response, count, bytes.len(), size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn offline_scope_observes_luna_wire_only_after_limits_and_guard() {
        offline_luna(
            Mode::A,
            |bytes, measurement| {
                assert!(measurement.is_none());
                let request: Value = serde_json::from_slice(bytes).unwrap();
                assert_eq!(request["model"], "gpt-6-luna");
                assert_eq!(
                    request["questions"][0]["choices"].as_array().unwrap().len(),
                    27
                );
                assert!(request["input"].is_string());
                26
            },
            || {
                let session = Provider::Luna.session().unwrap();
                assert_eq!(session.max_choices(), 255);
                assert!(session.key.is_none());
                assert_eq!(session.page_context_mode(), Mode::A);
                let choices: Vec<_> = (0..27).map(|i| format!("choice {i}")).collect();
                let state = json!({"page":{"text":"cat 🐈"}});
                let size = session
                    .decision_request_bytes("find", &state, &choices)
                    .unwrap()
                    .len();
                assert_eq!(
                    session
                        .decide("find", &state, &choices, size - 1)
                        .err()
                        .unwrap()
                        .to_string(),
                    "provider_input_budget_exhausted"
                );
                assert_eq!(
                    session
                        .decide_guarded("find", &state, &choices, size, 4096, None, || None)
                        .err()
                        .unwrap()
                        .to_string(),
                    "cancelled"
                );
                let result = std::thread::scope(|s| {
                    s.spawn(|| {
                        session.decide_with_timeout(
                            "find",
                            &state,
                            &choices,
                            size,
                            4096,
                            Duration::from_secs(2),
                        )
                    })
                    .join()
                    .unwrap()
                    .unwrap()
                });
                assert_eq!(result.request_bytes, size);
                assert_eq!(result.choice, 26);
                assert_eq!(
                    session
                        .generate_text_guarded("find", "field", "cat", &[], (4096, 4096), || {
                            panic!("unexpected text admission")
                        })
                        .err()
                        .unwrap()
                        .to_string(),
                    "offline_luna_text_unavailable"
                );
            },
        );
        assert!(offline_session().is_none());
    }

    #[test]
    fn audit_identifies_sent_payload_without_exporting_content() {
        let baseline = b"private observation";
        let candidate = b"summary";
        for mode in [Mode::A, Mode::Shadow, Mode::B1] {
            let lab = Lab {
                mode,
                session: 3,
                ordinal: AtomicU64::new(1),
                script: None,
            };
            let measurement = (mode != Mode::A).then(|| Measurement {
                mode,
                baseline: baseline.to_vec(),
                candidate: Some(candidate.to_vec()),
                reason: "eligible",
            });
            let sent: &[u8] = if mode == Mode::B1 {
                candidate
            } else {
                baseline
            };
            let audit = Audit::prepare(Some(&lab), measurement.as_ref(), sent)
                .unwrap()
                .unwrap();
            assert_eq!(audit.fields["transformed"], mode == Mode::B1);
            assert_eq!(audit.fields["request_bytes"], sent.len());
            assert_eq!(audit.fields["baseline_bytes"], baseline.len());
            assert!(!audit.fields.to_string().contains("private"));
            assert!(!audit.fields.to_string().contains("summary"));
            assert!(audit.started.is_none());
        }
    }

    #[test]
    fn rejects_wrong_wire_before_admission() {
        offline_luna(
            Mode::B1,
            |_, _| panic!("unexpected send"),
            || {
                let session = Provider::Luna.session().unwrap();
                let measurement = Measurement {
                    mode: Mode::B1,
                    baseline: vec![1],
                    candidate: Some(vec![2]),
                    reason: "eligible",
                };
                assert_eq!(
                    session
                        .decide_guarded(
                            "task",
                            &json!({}),
                            &["one".into()],
                            4096,
                            4096,
                            Some(&measurement),
                            || panic!("unexpected admission")
                        )
                        .err()
                        .unwrap()
                        .to_string(),
                    "page_context_wire_mismatch"
                );
            },
        )
    }
}
