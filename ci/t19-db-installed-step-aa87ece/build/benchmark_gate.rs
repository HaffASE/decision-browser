// Compile-time benchmark opt-in only. Each task worker owns one counter.
#[cfg(feature = "benchmark-step-limit")]
#[derive(Default)]
struct BenchmarkStartedOperations {
    started: u64,
}

#[cfg(feature = "benchmark-step-limit")]
impl BenchmarkStartedOperations {
    const LIMIT: u64 = 24;

    fn reserve(&mut self) -> Result<(), &'static str> {
        if self.started >= Self::LIMIT {
            return Err("budget_limit");
        }
        self.started += 1;
        Ok(())
    }
}

#[cfg(all(test, feature = "benchmark-step-limit"))]
mod benchmark_step_limit_tests {
    use super::*;

    #[test]
    fn allows24_and_refuses25_without_changing_counter() {
        let mut counter = BenchmarkStartedOperations::default();
        for _ in 0..24 { counter.reserve().unwrap(); }
        assert_eq!(counter.reserve(), Err("budget_limit"));
        assert_eq!(counter.started, 24);
    }

    #[test]
    fn native_refund_does_not_return_a_started_slot() {
        let mut counter = BenchmarkStartedOperations::default();
        let mut native_steps = 0;
        for index in 0..24 {
            counter.reserve().unwrap();
            native_steps += 1;
            if index == 0 { native_steps -= 1; }
        }
        assert_eq!(native_steps, 23);
        assert_eq!(counter.started, 24);
        assert_eq!(counter.reserve(), Err("budget_limit"));
    }

    #[test]
    fn refusal_precedes_native_charge_and_modeled_act_entry() {
        let mut counter = BenchmarkStartedOperations::default();
        let mut native_steps = 0;
        let mut act_entries = 0;
        for _ in 0..25 {
            if counter.reserve().is_err() { break; }
            native_steps += 1;
            act_entries += 1;
        }
        assert_eq!((counter.started, native_steps, act_entries), (24, 24, 24));
    }

    #[test]
    fn each_worker_has_fresh_counter_and_observation_is_not_reservation() {
        let mut first = BenchmarkStartedOperations::default();
        first.reserve().unwrap();
        for _ in 0..10 { assert_eq!(first.started, 1); }
        let second = BenchmarkStartedOperations::default();
        assert_eq!((first.started, second.started), (1, 0));
    }

    #[test]
    fn cancelled_before_admission_reports_zero_starts_without_browser() {
        struct Cancelled;
        impl RunControl for Cancelled {
            fn cancelled(&self) -> bool { true }
            fn approve(&self, _: Value) -> Result<(), &'static str> { panic!("cancelled task must not reach approval") }
        }
        let request = json!({"goal":"Read owned text", "start_url":"http://127.0.0.1:1/", "values":{}, "checks":[]});
        let result = execute(&request, Provider::Fixture, &Cancelled);
        assert_eq!(result.reason.as_deref(), Some("cancelled"));
        assert!(result.evidence.iter().any(|row|row == "benchmark:started_operations=0"));
        assert!(result.evidence.iter().any(|row|row == "benchmark:started_operations_limit=24"));
    }
}
