//! Test-only Luna decision transport for offline page-context measurements.
use super::{MatrixDecision, Provider, ProviderResult, ProviderSession, failure};
use crate::task_runner::page_context::{Measurement, Mode};
use serde_json::{Value, json};

pub(super) struct Lab {
    mode: Mode,
    script: Script,
}

impl ProviderSession {
    pub(crate) fn page_context_mode(&self) -> Mode {
        self.lab.as_ref().map_or(Mode::A, |lab| lab.mode)
    }
}

// The stub exists only in unit-test builds. Capture it at session construction
// so the choosing thread can differ from the task's browser thread.
type Script = std::sync::Arc<dyn Fn(&[u8], Option<&Measurement>) -> usize + Send + Sync>;

thread_local! {
    static SCRIPT: std::cell::RefCell<Option<(Mode, Script)>> = const { std::cell::RefCell::new(None) };
}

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
        lab: Some(Lab { mode, script }),
    })
}

impl Lab {
    pub(super) fn scripted_decision(
        &self,
        bytes: &[u8],
        count: usize,
        limit: u64,
        measurement: Option<&Measurement>,
        before_send: impl FnOnce() -> Option<std::time::Duration>,
    ) -> ProviderResult<MatrixDecision> {
        if let Some(m) = measurement
            && (self.mode != m.mode || bytes != m.selected())
        {
            return Err(failure("page_context_wire_mismatch"));
        }
        if before_send().ok_or_else(|| failure("cancelled"))?.is_zero() {
            return Err(failure("budget_limit"));
        }
        let index = (self.script)(bytes, measurement);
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
}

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
    fn ordinary_session_rejects_even_matching_measurements_before_admission() {
        let provider = Provider::Luna;
        let session = ProviderSession {
            provider,
            client: reqwest::blocking::Client::builder()
                .no_proxy()
                .build()
                .unwrap(),
            key: None,
            endpoint: "http://127.0.0.1:1".into(),
            model: provider.model().into(),
            max_choices: provider.max_choices(),
            text: None,
            lab: None,
        };
        let state = json!({});
        let choices = ["one".into()];
        let bytes = session
            .decision_request_bytes("task", &state, &choices)
            .unwrap();
        for mode in [Mode::A, Mode::Shadow, Mode::B1] {
            let measurement = Measurement {
                mode,
                baseline: bytes.clone(),
                candidate: Some(bytes.clone()),
                reason: "eligible",
            };
            assert_eq!(
                session
                    .decide_guarded(
                        "task",
                        &state,
                        &choices,
                        4096,
                        4096,
                        Some(&measurement),
                        || panic!("unexpected HTTP admission")
                    )
                    .err()
                    .unwrap()
                    .to_string(),
                "page_context_offline_required"
            );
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
