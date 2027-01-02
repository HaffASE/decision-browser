use crate::browser::{
    ActionPrecondition, BrowserResult, ExistingTabPresentation, LinkWait, MatrixPage,
    NetworkGuardCommandError, PageGrant, RecoveryEvidence, RouteReconciliation,
    browser_diagnostics, run_existing_task_scenario_with_presentation, run_extraction_scenario,
    run_navigation_scenario, run_task_scenario,
};
use crate::native_policy::{Classification, classify, validate_url};
use crate::provider::Provider;
use crate::tool_contracts::EXTRACT_DEFAULT_MAX_BYTES;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

mod action_batches;
mod batch_execution;
mod find;
mod preparation;
mod scroll_wait;

pub(crate) use batch_execution::BatchMode;
use batch_execution::{BatchRun, DecisionSource};

pub trait RunControl {
    /// Allow a provider worker to see cancellation while the browser thread
    /// is busy. A synchronous controller may implement only cancelled().
    fn cancellation_flag(&self) -> Option<&AtomicBool> {
        None
    }
    fn cancelled(&self) -> bool;
    fn approve(&self, proposal: Value) -> Result<(), &'static str>;
    fn approve_step(&self, proposal: Value) -> Result<Option<Instant>, &'static str> {
        self.approve(proposal)?;
        Ok(None)
    }
    fn proposal_correlation(&self) -> Option<String> {
        None
    }
    #[cfg(test)]
    fn action_permit_now(&self, _revalidating: bool) -> Instant {
        Instant::now()
    }
}

#[derive(Clone)]
struct ActionTrace {
    ordinal: u64,
    snapshot: u64,
    proposal: String,
}

impl ActionTrace {
    fn new(ordinal: u64, snapshot: u64) -> Self {
        Self {
            ordinal,
            snapshot,
            proposal: format!("local-{ordinal}"),
        }
    }

    fn admitted(&mut self, control: &dyn RunControl) {
        if let Some(correlation) = control.proposal_correlation().filter(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        }) {
            self.proposal = correlation;
        }
    }

    fn record(&self, evidence: &mut Vec<String>, stage: &'static str, status: &'static str) {
        evidence.push(format!(
            "action_trace:decision={} snapshot={} ordinal={} proposal={} stage={stage} status={status}",
            self.ordinal, self.snapshot, self.ordinal, self.proposal,
        ));
    }
}

pub(crate) enum TaskExecution {
    Model(Provider, Option<String>),
    Extract(Option<PageGrant>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryDispatch {
    NotDispatched,
    MayHaveBeenDispatched,
    Completed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryReconciliation {
    NotAttempted,
    Confirmed,
    Unresolved,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryNextAction {
    InspectResult,
    ContinueSameRun,
    ObserveAndRepropose,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecoveryProof {
    snapshot: Option<u64>,
    target_fingerprint: Option<[u8; 32]>,
    operation: Option<&'static str>,
    proposal_correlation: Option<[u8; 64]>,
    proposal_binding: Option<&'static str>,
    driver: RecoveryEvidence,
    failure_stage: Option<&'static str>,
    failure_code: Option<&'static str>,
}

impl RecoveryProof {
    fn for_action(snapshot: u64, action: &Action) -> Self {
        Self {
            snapshot: Some(snapshot),
            target_fingerprint: Some(Sha256::digest(action.target.as_bytes()).into()),
            operation: match action.operation.as_str() {
                "click" => Some("click"),
                "submit" => Some("submit"),
                "fill" => Some("fill"),
                "select" => Some("select"),
                "enter" => Some("enter"),
                "wait" => Some("wait"),
                "scroll" => Some("scroll"),
                _ => None,
            },
            ..Self::default()
        }
    }

    fn admitted(&mut self, control: &dyn RunControl, ordinary: bool) {
        self.proposal_correlation = control.proposal_correlation().and_then(|value| {
            (value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
            .then(|| {
                value
                    .as_bytes()
                    .try_into()
                    .expect("validated digest length")
            })
        });
        self.proposal_binding = Some(if self.proposal_correlation.is_some() {
            "sha256"
        } else if ordinary {
            "not_applicable"
        } else {
            "unknown"
        });
    }

    fn note_error(&mut self, error: &(dyn std::error::Error + 'static)) {
        if let Some(code) = match error.to_string().as_str() {
            "admission_declined" => Some("admission_declined"),
            "admission_expired" => Some("admission_expired"),
            "cancelled" => Some("cancelled"),
            "budget_limit" => Some("budget_limit"),
            _ => None,
        } {
            self.failure_stage = Some("task_lifecycle");
            self.failure_code = Some(code);
        }
        if let Some(diagnostic) = browser_diagnostics(error).last() {
            self.failure_stage = Some(match diagnostic.stage {
                "action_approval" => "action_approval",
                "action_dispatch" => "action_dispatch",
                "action_settlement" => "action_settlement",
                "action_reconciliation" => "action_reconciliation",
                "action_observation" => "action_observation",
                "final_checks" => "final_checks",
                _ => "other",
            });
            self.failure_code = Some(match diagnostic.code {
                "cdp_command_timeout" => "cdp_command_timeout",
                "cdp_protocol_error" => "cdp_protocol_error",
                "cdp_transport_failed" => {
                    self.driver.cdp = "failed";
                    "cdp_transport_failed"
                }
                "network_settlement_timeout" => "network_settlement_timeout",
                "network_guard_failed" => "network_guard_failed",
                "mouse_release_ack_timeout" => "mouse_release_ack_timeout",
                "cancelled" => "cancelled",
                "budget_limit" => "budget_limit",
                "origin_changed" => "origin_changed",
                "document_changed" => "document_changed",
                "target_unavailable" => "target_unavailable",
                "target_changed_after_hover" => "target_changed_after_hover",
                "target_semantics_changed" => "target_semantics_changed",
                "route_reconciliation_failed" => "route_reconciliation_failed",
                "dispatch_failed" => "dispatch_failed",
                _ => "other",
            });
        }
        let mut source = Some(error);
        while let Some(error) = source {
            if error.is::<NetworkGuardCommandError>() {
                self.driver.origin_guard = "failed";
            }
            source = error.source();
        }
    }

    fn to_value(self) -> Value {
        json!({
            "version":1,
            "snapshot":self.snapshot,
            "target_fingerprint":self.target_fingerprint.map(|hash| {
                hash.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
            }),
            "operation":self.operation.unwrap_or("unknown"),
            "proposal_binding":self.proposal_binding.unwrap_or("unknown"),
            "proposal_correlation":self.proposal_correlation.map(|hash| {
                String::from_utf8(hash.to_vec()).expect("validated ASCII digest")
            }),
            "input_phase":self.driver.input_phase,
            "input_completion":self.driver.input_completion,
            "released_controls":self.driver.released_controls,
            "cdp":self.driver.cdp,
            "origin_guard":self.driver.origin_guard,
            "effect_correlation":self.driver.effect_correlation,
            "route_basis":self.driver.route_basis,
            "failure_stage":self.failure_stage,
            "failure_code":self.failure_code,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionRecovery {
    pub action_ordinal: Option<u64>,
    pub dispatch: RecoveryDispatch,
    pub reconciliation: RecoveryReconciliation,
    pub continuation_available: bool,
    pub next_action: RecoveryNextAction,
    pub proof: Option<RecoveryProof>,
}

impl ActionRecovery {
    pub fn to_value(&self) -> Value {
        let mut value = json!({
            "version":1,
            "action_ordinal":self.action_ordinal,
            "dispatch":match self.dispatch {
                RecoveryDispatch::NotDispatched => "not_dispatched",
                RecoveryDispatch::MayHaveBeenDispatched => "may_have_been_dispatched",
                RecoveryDispatch::Completed => "completed",
            },
            "reconciliation":match self.reconciliation {
                RecoveryReconciliation::NotAttempted => "not_attempted",
                RecoveryReconciliation::Confirmed => "confirmed",
                RecoveryReconciliation::Unresolved => "unresolved",
                RecoveryReconciliation::Unsupported => "unsupported",
            },
            "continuation_available":self.continuation_available,
            "next_action":match self.next_action {
                RecoveryNextAction::InspectResult => "inspect_result",
                RecoveryNextAction::ContinueSameRun => "continue_same_run",
                RecoveryNextAction::ObserveAndRepropose => "observe_and_repropose",
                RecoveryNextAction::Stop => "stop",
            },
        });
        if let Some(proof) = self.proof {
            value["proof"] = proof.to_value();
        }
        value
    }
}

pub struct TaskOutcome {
    pub terminal: String,
    pub functional: String,
    pub visual_diagnostic: String,
    pub reason: Option<String>,
    pub last_url: Option<String>,
    pub usage: Value,
    pub timings: Value,
    pub evidence: Vec<String>,
    pub recovery: Option<ActionRecovery>,
    pub artifacts: Vec<(String, Vec<u8>)>,
}

impl TaskOutcome {
    fn check_provider_network(
        &mut self,
        network: BrowserResult<()>,
        after_action: bool,
    ) -> BrowserResult<()> {
        if let Err(error) = network {
            if after_action {
                self.note_browser_error(error.as_ref());
                return reject("action_outcome_unknown");
            }
            return Err(error);
        }
        Ok(())
    }

    fn note_browser_diagnostic(&mut self, stage: &'static str, code: &'static str) {
        self.evidence
            .push(format!("browser:stage={stage} code={code}"));
    }

    fn note_browser_error(&mut self, error: &(dyn std::error::Error + 'static)) {
        for diagnostic in browser_diagnostics(error) {
            self.note_browser_diagnostic(diagnostic.stage, diagnostic.code);
        }
        let mut source = Some(error);
        while let Some(error) = source {
            if let Some(timeout) = error.downcast_ref::<crate::browser::NetworkSettlementTimeout>()
            {
                self.evidence
                    .push(format!("browser:settlement:{}", timeout.0));
            }
            if let Some(error) = error.downcast_ref::<NetworkGuardCommandError>() {
                self.evidence.push(format!(
                    "browser:network_guard command={} code={}",
                    error.command, error.code
                ));
                self.evidence.push(error.request_evidence());
            }
            source = error.source();
        }
    }
}

#[derive(Clone)]
struct Action {
    operation: String,
    target: String,
    value: Option<String>,
    description: String,
    preparation_label: Option<String>,
}

impl Action {
    fn is_reveal(&self) -> bool {
        self.operation == "scroll" && self.value.as_deref() == Some("reveal")
    }
}

struct Budget {
    deadline: Instant,
    steps: u64,
    calls: u64,
    input_bytes: usize,
    output_bytes: usize,
    max_steps: u64,
    max_calls: u64,
    max_input: usize,
    max_output: usize,
    max_stored: usize,
}

struct DecisionWindow {
    loading: bool,
    remaining: u64,
}

impl Budget {
    fn decision_window(&self, loading: bool) -> DecisionWindow {
        DecisionWindow {
            loading,
            remaining: self
                .max_steps
                .saturating_sub(self.steps)
                .min(self.max_calls.saturating_sub(self.calls)),
        }
    }

    fn decision_limit(&self) -> Option<&'static str> {
        match (self.steps >= self.max_steps, self.calls >= self.max_calls) {
            (true, true) => Some("steps+provider_calls"),
            (true, false) => Some("steps"),
            (false, true) => Some("provider_calls"),
            (false, false) => None,
        }
    }
}

#[derive(Default)]
struct BrowserStepCounts {
    wait: u64,
    scroll: u64,
    submit: u64,
    enter: u64,
    click: u64,
    fill: u64,
    select: u64,
}

#[derive(Clone, Copy)]
enum BrowserStep {
    Wait,
    Scroll(Option<&'static str>),
    Submit,
    Enter,
    Click,
    Fill,
    Select,
}

impl BrowserStepCounts {
    fn count(&mut self, step: BrowserStep) {
        match step {
            BrowserStep::Wait => self.wait += 1,
            BrowserStep::Scroll(_) => self.scroll += 1,
            BrowserStep::Submit => self.submit += 1,
            BrowserStep::Enter => self.enter += 1,
            BrowserStep::Click => self.click += 1,
            BrowserStep::Fill => self.fill += 1,
            BrowserStep::Select => self.select += 1,
        }
    }

    fn input_total(&self) -> u64 {
        self.submit + self.enter + self.click + self.fill + self.select
    }
}

#[derive(Default)]
struct BudgetProgress {
    steps: BrowserStepCounts,
    more_controls: u64,
    unchanged: u64,
    repeated: BrowserStepCounts,
    streak: u64,
    scroll_wait: scroll_wait::Progress,
    unchanged_wait_streak: u64,
    was_loading: bool,
    last_shown_find: Option<String>,
    longest_unchanged: u64,
    omitted_invalid_submits: u64,
    // Keys are local to one run and never included in evidence or model input.
    state: Option<String>,
    pending: Option<(BrowserStep, String)>,
    unchanged_actions: HashMap<String, u64>,
}

impl BudgetProgress {
    fn observe(&mut self, snapshot: &Value, context: Option<(i64, &str)>) -> BrowserResult<()> {
        let complete = context.is_some()
            && snapshot["textTruncated"] == false
            && snapshot["depthTruncated"] == false
            && snapshot["oversized"] == false
            && snapshot["scroll"]["x"].is_number()
            && snapshot["scroll"]["y"].is_number();
        let state = if complete {
            // Includes URL, visible text, controls and their state, and scroll position.
            Some(crate::sha256_hex(&serde_json::to_vec(&(
                context, snapshot,
            ))?))
        } else {
            None
        };
        let pending = self.pending.take();
        let unchanged = state.is_some() && state == self.state;
        self.scroll_wait.observe(
            snapshot,
            context.filter(|_| complete),
            pending.as_ref().map(|p| p.0),
            self.unchanged_wait_streak,
            unchanged,
        );
        let waited = matches!(pending, Some((BrowserStep::Wait, _)));
        // A click can start a delayed change while the page still looks the same.
        self.unchanged_wait_streak = if unchanged && waited {
            self.unchanged_wait_streak + 1
        } else {
            0
        };
        if !unchanged {
            self.streak = 0;
            self.unchanged_actions.clear();
        } else if let Some((step, key)) = pending {
            self.unchanged += 1;
            self.streak += 1;
            self.longest_unchanged = self.longest_unchanged.max(self.streak);
            let count = self.unchanged_actions.entry(key).or_default();
            *count += 1;
            if *count > 1 {
                self.repeated.count(step);
            }
        }
        self.state = state;
        Ok(())
    }

    // Use only the search evidence that survived projection. A new offscreen
    // match is progress even when the viewport itself hasn't moved.
    fn guide_wait(
        &mut self,
        state: &Value,
        offered: &[Action],
        labels: &mut [String],
        window: DecisionWindow,
        choices: &[Value],
        mut fits: impl FnMut(&[String]) -> BrowserResult<bool>,
    ) -> BrowserResult<()> {
        let shown = state.get("find");
        let digest = shown.map(|v| crate::sha256_hex(v.to_string().as_bytes()));
        // A wait that spans the end of loading is not an idle wait, even
        // when the completed request leaves the visible snapshot unchanged.
        let DecisionWindow { loading, remaining } = window;
        let was_loading = std::mem::replace(&mut self.was_loading, loading);
        if loading || was_loading || self.last_shown_find != digest {
            self.last_shown_find = digest;
            self.scroll_wait.latest = None;
            self.unchanged_wait_streak = 0;
            return Ok(());
        }
        if self.unchanged_wait_streak < 2 && self.scroll_wait.latest.is_none() {
            return Ok(());
        }
        let Some(wait) = offered.iter().position(|a| a.operation == "wait") else {
            return Ok(());
        };
        let matches = shown.is_some_and(|v| v["matches"].as_array().is_some_and(|m| !m.is_empty()));
        // The original two-wait reminder gets first use of the remaining
        // budget. A scroll hint must never displace it or projected evidence.
        let mut suggest = |index: usize, hint: String| -> BrowserResult<()> {
            let original = std::mem::replace(&mut labels[index], hint);
            if !fits(labels)? {
                labels[index] = original;
            }
            Ok(())
        };
        if self.unchanged_wait_streak >= 2 {
            // Check the projected results before claiming an invalid field
            // has persisted through two waits without progress.
            if let Some(repair) = wait_repair(offered, choices) {
                return suggest(wait, repair);
            }
            let scroll = remaining > 1
                && offered.iter().any(|a| {
                    a.operation == "scroll" && matches!(a.value.as_deref(), Some("up" | "down"))
                });
            let advice = match (matches, scroll) {
                (true, true) => "Use relevant find matches. If details are missing, scroll.",
                (true, false) => "Use relevant find matches to choose the next action.",
                (false, true) => {
                    "If details are missing, scroll. Otherwise use an appropriate control."
                }
                (false, false) => "Use an offered control if it can advance the goal.",
            };
            suggest(
                wait,
                format!(
                    "Wait again only for pending changes. Two waits left the observation unchanged. {advice}"
                ),
            )?;
        }
        if let Some(scroll) = &self.scroll_wait.latest
            && let Some((index, hint)) = scroll.hint(offered, matches, remaining)
        {
            suggest(index, hint)?;
        }
        Ok(())
    }

    fn start_browser_step(&mut self, action: &Action) -> BrowserResult<()> {
        let step = match action.operation.as_str() {
            "wait" => BrowserStep::Wait,
            "scroll" => BrowserStep::Scroll(match action.value.as_deref() {
                Some("down") => Some("down"),
                Some("up") => Some("up"),
                _ => None, // A targeted reveal is not a directional scroll.
            }),
            "submit" => BrowserStep::Submit,
            "enter" => BrowserStep::Enter,
            "click" => BrowserStep::Click,
            "fill" => BrowserStep::Fill,
            "select" => BrowserStep::Select,
            _ => return reject("unsupported_operation"),
        };
        self.steps.count(step);
        if self.state.is_some() {
            let key = Self::action_key(&action.operation, &action.target, action.value.as_deref())?;
            self.pending = Some((step, key));
        }
        Ok(())
    }

    fn action_key(operation: &str, target: &str, value: Option<&str>) -> BrowserResult<String> {
        Ok(crate::sha256_hex(&serde_json::to_vec(&(
            operation, target, value,
        ))?))
    }

    fn omit_repeated_invalid_submits(
        &mut self,
        snapshot: &Value,
        available: &mut Vec<Action>,
    ) -> BrowserResult<()> {
        if !self.unchanged_actions.values().any(|count| *count >= 2) {
            return Ok(());
        }
        let choices = snapshot["choices"].as_array().ok_or("observation_failed")?;
        let repair_targets: HashSet<_> = available
            .iter()
            .filter(|a| {
                matches!(a.operation.as_str(), "fill" | "select")
                    && a.value.as_deref().is_some_and(|v| !v.is_empty())
            })
            .map(|a| a.target.as_str())
            .collect();
        let repair_forms: HashSet<_> = choices
            .iter()
            .filter(|choice| {
                choice["nativeInvalid"] == true
                    && choice["id"]
                        .as_str()
                        .is_some_and(|id| repair_targets.contains(id))
            })
            .filter_map(|choice| choice["formOwner"].as_u64())
            .collect();

        let mut omitted = HashSet::new();
        for choice in choices {
            let Some(id) = choice["id"].as_str() else {
                continue;
            };
            if choice["validatingSubmit"] == true
                && choice["formOwner"]
                    .as_u64()
                    .is_some_and(|owner| repair_forms.contains(&owner))
                && self
                    .unchanged_actions
                    .get(&Self::action_key("submit", id, None)?)
                    .is_some_and(|count| *count >= 2)
            {
                omitted.insert(id);
            }
        }
        let before = available.len();
        available.retain(|a| a.operation != "submit" || !omitted.contains(a.target.as_str()));
        self.omitted_invalid_submits += (before - available.len()) as u64;
        Ok(())
    }

    fn evidence(&self, exhausted: &'static str) -> Vec<String> {
        let repeated = &self.repeated;
        let mut evidence = vec![
            format!("budget:exhausted={exhausted}"),
            format!(
                "budget:steps wait={} scroll={} more_controls={} browser_input={}",
                self.steps.wait,
                self.steps.scroll,
                self.more_controls,
                self.steps.input_total()
            ),
            format!(
                "budget:progress unchanged={} repeated_wait={} repeated_scroll={} repeated_browser_input={} longest_unchanged={}",
                self.unchanged,
                repeated.wait,
                repeated.scroll,
                repeated.input_total(),
                self.longest_unchanged
            ),
        ];
        if repeated.input_total() > 0 {
            evidence.push(format!(
                "budget:repeated_input submit={} enter={} click={} fill={} select={}",
                repeated.submit, repeated.enter, repeated.click, repeated.fill, repeated.select
            ));
        }
        evidence
    }
}

fn bounded(request: &Value, key: &str, default: u64, upper: u64) -> BrowserResult<u64> {
    match request["limits"].get(key) {
        Some(value) => value
            .as_u64()
            .filter(|v| (1..=upper).contains(v))
            .ok_or_else(|| key.into()),
        None => Ok(default),
    }
}

fn reject<T>(reason: &'static str) -> BrowserResult<T> {
    Err(reason.into())
}

fn recoverable_undispatched_target(error: &(dyn std::error::Error + 'static)) -> bool {
    let diagnostics = browser_diagnostics(error);
    diagnostics.iter().any(|diagnostic| {
        matches!(diagnostic.stage, "action_approval" | "action_dispatch")
            && matches!(
                diagnostic.code,
                "document_changed" | "target_unavailable" | "target_semantics_changed"
            )
    }) || matches!(
        error.to_string().as_str(),
        "document changed before input"
            | "target was not offered in the snapshot"
            | "target became stale, obscured or offscreen"
            | "target semantics changed after snapshot"
    )
}

fn private_text(value: &Value, blocked: &[String]) -> BrowserResult<()> {
    let contains = |text: &str| blocked.iter().any(|literal| text.contains(literal));
    match value {
        Value::String(text) if contains(text) => reject("privacy_blocked"),
        Value::Array(items) => items
            .iter()
            .try_for_each(|item| private_text(item, blocked)),
        Value::Object(items) => {
            for (key, item) in items {
                if contains(key) {
                    return reject("privacy_blocked");
                }
                private_text(item, blocked)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[derive(PartialEq)]
enum DoneRecovery {
    Available,
    Pending,
    Used,
    VerifyFinal,
}

impl DoneRecovery {
    fn request(&mut self, operation: &str, model_with_checks: bool, budget: &Budget) -> bool {
        if *self == Self::Available
            && operation == "done"
            && model_with_checks
            && budget.calls < budget.max_calls
            && budget.steps < budget.max_steps
            && budget.input_bytes < budget.max_input
            && budget.output_bytes < budget.max_output
        {
            *self = Self::Pending;
            return true;
        }
        false
    }
}

#[derive(Default)]
struct PageHistory {
    pages: Vec<(String, String)>,
}

impl PageHistory {
    fn decision_state(
        &mut self,
        snapshot: &Value,
        actions: &[String],
        blocked: &[String],
        reconsidering_done: bool,
        reconsidering_ordered_unable: bool,
        fits: impl Fn(&Value) -> BrowserResult<bool>,
    ) -> BrowserResult<Value> {
        let url = snapshot["url"].as_str().ok_or("observation_failed")?;
        let text = snapshot["text"].as_str().ok_or("observation_failed")?;
        private_text(&snapshot["text"], blocked)?;
        let mut state = json!({
            "page": {"url": url, "text": text},
            "recent_actions": actions.iter().rev().take(8).collect::<Vec<_>>(),
        });
        if reconsidering_done {
            state["completion_feedback"] = json!(
                "The previous DONE did not pass the independent completion checks. Choose an offered action that advances the goal, or choose UNABLE if you cannot proceed."
            );
        }
        if reconsidering_ordered_unable {
            state["ordered_submit_feedback"] = json!(
                "The previous UNABLE stopped before applying the requested order. A fresh observation confirms the requested option is selected and the same native Apply control is still available and unsubmitted. Choose an offered action to proceed, or UNABLE to stop."
            );
        }
        let choices = snapshot["choices"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let checkbox_forms: HashSet<_> = choices
            .iter()
            .filter(|choice| native_checkbox_state(choice).is_some())
            .filter_map(|choice| choice["formOwner"].as_u64())
            .collect();
        if !checkbox_forms.is_empty() {
            let mixed_form = choices.iter().any(|choice| {
                choice["tag"] == "SELECT"
                    && choice["operation"] == "select"
                    && choice["multiple"] != true
                    && choice["formOwner"]
                        .as_u64()
                        .is_some_and(|owner| checkbox_forms.contains(&owner))
            });
            for instruction in [
                mixed_form.then_some("Compare the available options for each requested field against its conditions and ordering in the goal. Keep matching selections and unrelated settings as they are. Change only what is needed before submitting."),
                Some("Match the requested checkbox settings before submitting. Keep unrelated settings as they are."),
            ].into_iter().flatten() {
                state["form_instruction"] = json!(instruction);
                if private_text(&state, blocked).is_ok() && fits(&state)? {
                    break;
                }
                state.as_object_mut().unwrap().remove("form_instruction");
            }
        }
        // A wheel step can land in whitespace between sections. Keep the model's
        // view bounded to this viewport while exposing observed remaining scroll.
        let scroll = &snapshot["scroll"];
        if text.trim().is_empty()
            && scroll["x"].is_number()
            && scroll["y"].is_number()
            && let (Some(up), Some(down)) = (scroll["up"].as_bool(), scroll["down"].as_bool())
            && (up || down)
        {
            state["viewport_scroll"] = json!({
                "x": scroll["x"], "y": scroll["y"],
                "up": up, "down": down,
            });
            state["viewport_instruction"] = json!(
                "No visible text was captured in this viewport. Consider the offered controls. If the goal points beyond this view, use an offered scroll action in that direction to look for the target. Each scroll moves only part of the page."
            );
            // Coordinates and direction flags are scalars, so check their
            // serialized form as well as the usual strings and field names.
            if private_text(&state, blocked).is_err()
                || private_text(&json!(state["viewport_scroll"].to_string()), blocked).is_err()
                || !fits(&state)?
            {
                let fields = state.as_object_mut().unwrap();
                fields.remove("viewport_scroll");
                fields.remove("viewport_instruction");
            }
        }
        let excerpt = &text[..text.floor_char_boundary(800)];
        // Revisiting a page replaces its old observation; repeated visible text adds no context.
        self.pages
            .retain(|(page, old)| page != url && old != excerpt);
        for count in (1..=self.pages.len()).rev() {
            state["earlier_page_observations"] = json!(
                self.pages[..count]
                    .iter()
                    .map(|(_, text)| text)
                    .collect::<Vec<_>>()
            );
            if fits(&state)? {
                break;
            }
            state
                .as_object_mut()
                .unwrap()
                .remove("earlier_page_observations");
        }
        if !excerpt.trim().is_empty() {
            self.pages.insert(0, (url.to_owned(), excerpt.to_owned()));
            self.pages.truncate(4);
        }
        Ok(state)
    }
}

fn native_checkbox_state(choice: &Value) -> Option<bool> {
    if choice["operation"] == "click"
        && choice["tag"] == "INPUT"
        && choice["inputType"] == "checkbox"
    {
        choice["current"].as_str()?.parse().ok()
    } else {
        None
    }
}

fn selected_option_label(choice: &Value) -> Option<&str> {
    if choice["tag"] != "SELECT" || choice["operation"] != "select" || choice["multiple"] == true {
        return None;
    }
    let current = choice["current"].as_str().filter(|v| !v.is_empty())?;
    let mut matching = choice["options"]
        .as_array()?
        .iter()
        .filter(|opt| opt["value"] == current);
    let selected = matching.next()?;
    if matching.next().is_some() || selected["disabled"] == true {
        return None;
    }
    selected["label"]
        .as_str()
        .filter(|label| !label.trim().is_empty())
}

fn supplied_field_value<'a>(
    choice: &Value,
    values: &'a serde_json::Map<String, Value>,
) -> Option<&'a Value> {
    values
        .get(choice["label"].as_str().unwrap_or_default())
        .or_else(|| {
            choice["aliases"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .find_map(|alias| values.get(alias))
        })
}

fn submit_caption(
    base: &str,
    control: &Value,
    choices: &[Value],
    values: &serde_json::Map<String, Value>,
) -> String {
    let Some(owner) = control["formOwner"].as_u64() else {
        return base.to_owned();
    };
    // Use only named controls the browser offered on this snapshot. Form
    // fingerprints also contain hidden data and are not decision input.
    let mut settings = Vec::new();
    let mut bytes = 0;
    let mut omitted = 0;
    let mut includes_select = false;
    let mut includes_checkbox = false;
    let mut includes_empty_field = false;
    for choice in choices
        .iter()
        .filter(|choice| choice["formOwner"].as_u64() == Some(owner))
    {
        let Some(label) = choice["label"]
            .as_str()
            .filter(|label| !label.trim().is_empty())
        else {
            continue;
        };
        let setting = if let Some(checked) = native_checkbox_state(choice) {
            includes_checkbox = true;
            let status = if checked { "checked" } else { "unchecked" };
            format!("{label:?} {status}")
        } else if let Some(option_label) = selected_option_label(choice) {
            includes_select = true;
            format!("{label:?} selected {option_label:?}")
        } else if choice["operation"] == "fill"
            && matches!(choice["tag"].as_str(), Some("INPUT" | "TEXTAREA"))
            && choice["inputType"] != "hidden"
            && choice["current"] == ""
            && supplied_field_value(choice, values)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.is_empty())
        {
            includes_empty_field = true;
            format!("{label:?} still empty")
        } else {
            continue;
        };
        if settings.len() < 6 && bytes + setting.len() <= 384 {
            bytes += setting.len();
            settings.push(setting);
        } else {
            omitted += 1;
        }
    }
    if omitted > 0 {
        settings.push(format!("{omitted} more"));
    }
    if settings.is_empty() {
        return base.to_owned();
    }
    let settings = settings.join(", ");
    if includes_empty_field && !includes_select && !includes_checkbox {
        return match base.strip_prefix("Click ") {
            Some(button) => format!("Submit {button} with {settings}"),
            None => format!("{base} with {settings}"),
        };
    }
    if let Some(button) = base.strip_prefix("Click ") {
        return format!("Submit {button} to apply these settings and continue: {settings}");
    }
    let kind = if includes_select || includes_empty_field {
        "current form settings"
    } else {
        "checkbox settings"
    };
    format!("{base} with {kind}: {settings}")
}

fn base_labels(offered: &[Action], reconsidering_done: bool) -> Vec<String> {
    offered
        .iter()
        .map(|action| {
            if reconsidering_done && action.operation == "done" {
                "DONE".to_owned()
            } else {
                action.description.clone()
            }
        })
        .collect()
}

// Only explicit branching in the user's goal warrants a conditional reminder.
// Do not infer a condition from page text or an option's position.
fn conditional_goal(goal: &str) -> bool {
    let lower = goal.to_lowercase();
    let mut condition = false;
    for word in lower.split(|c: char| !c.is_alphanumeric() && c != '_') {
        match word {
            "if" | "unless" | "если" => condition = true,
            "otherwise" | "else" | "иначе" if condition => return true,
            _ => {}
        }
    }
    false
}

// Unchecked alternatives can be offered before the evidence below the fold.
// Their order, including the order in a conditional goal, is not evidence.
fn guide_alternatives(
    state: &mut Value,
    choices: &[Value],
    offered: &[Action],
    fits: impl FnOnce(&Value) -> BrowserResult<bool>,
) -> BrowserResult<()> {
    if !offered
        .iter()
        .any(|a| a.operation == "scroll" && matches!(a.value.as_deref(), Some("up" | "down")))
    {
        return Ok(());
    }
    let mut alternatives = choices.iter().filter(|c| {
        (c["inputType"] == "radio" || c["role"] == "radio")
            && offered
                .iter()
                .any(|a| a.operation == "click" && c["id"] == a.target)
    });
    if alternatives.nth(1).is_none() {
        return Ok(());
    }
    state["choice_guidance"] = json!(
        "For a conditional choice, verify the condition from page facts. Do not infer it from option order or missing details. Scroll if needed."
    );
    if !fits(state)?
        && let Some(fields) = state.as_object_mut()
    {
        fields.remove("choice_guidance");
    }
    Ok(())
}

fn wait_repair(offered: &[Action], choices: &[Value]) -> Option<String> {
    offered.iter().find_map(|action| {
        if !matches!(action.operation.as_str(), "fill" | "select")
            || !action
                .value
                .as_deref()
                .is_some_and(|value| !value.is_empty())
        {
            return None;
        }
        let field = choices.iter().find(|choice| {
            choice["id"] == action.target
                && choice["nativeInvalid"] == true
                && choice["formOwner"].is_u64()
                && matches!(
                    choice["tag"].as_str(),
                    Some("INPUT" | "SELECT" | "TEXTAREA")
                )
        })?;
        let operation = &action.operation;
        let field = field["label"].as_str()?;
        Some(format!(
            "Wait again — two waits left the page unchanged. Field {field:?} is invalid; an offered {operation} action can change its value."
        ))
    })
}

fn decision_labels(
    offered: &[Action],
    choices: &[Value],
    values: &serde_json::Map<String, Value>,
    reconsidering_done: bool,
) -> Vec<String> {
    offered
        .iter()
        .map(|action| {
            if let Some(label) = &action.preparation_label {
                return label.clone();
            }
            if reconsidering_done && action.operation == "done" {
                return "DONE — stop now even though the latest completion checks failed".to_owned();
            }
            if action.operation == "fill"
                && action.value.as_deref().is_some_and(|value| !value.is_empty())
                && choices.iter().any(|choice| {
                    choice["id"] == action.target
                        && choice["tag"] == "INPUT"
                        && choice["role"] == "combobox"
                        && choice["current"] == ""
                        && choice["effect"]["ariaState"]["expanded"] == "false"
                })
            {
                return format!(
                    "{} to request suggestions. Inspect the matching option after suggestions appear.",
                    action.description
                );
            }
            if matches!(action.operation.as_str(), "enter" | "submit")
                && let Some(control) = choices.iter().find(|choice| choice["id"] == action.target)
            {
                return submit_caption(&action.description, control, choices, values);
            }
            action.description.clone()
        })
        .collect()
}

fn link_caption(choice: &Value, document: Option<&reqwest::Url>) -> String {
    let effect = &choice["effect"];
    let Some(url) = effect["href"].as_str().and_then(|s| validate_url(s).ok()) else {
        return String::new();
    };
    // Path alone makes section links look like a reload. Keep query and
    // fragment values out of the caption and the full URL in the proposal.
    if choice["tag"] == "A"
        && effect["download"] != true
        && matches!(effect["linkTarget"].as_str(), None | Some("" | "_self"))
        && url.fragment().is_some_and(|f| !f.is_empty())
        && document.is_some_and(|page| {
            page != &url && page.as_str().split('#').next() == url.as_str().split('#').next()
        })
    {
        return " on this page (fragment link)".to_owned();
    }
    format!("; path {:?}", url.path())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionMenu {
    All,
    WithoutOpaque,
}

#[cfg(test)]
fn actions(snapshot: &Value, values: &Value, helper_available: bool) -> BrowserResult<Vec<Action>> {
    menu_actions(snapshot, values, helper_available, ActionMenu::All, |_| {
        true
    })
}

// The menu can omit unavailable actions, but a proposal always checks
// the original target independently, including actions from preparation.
fn opaque_effect(choice: &Value, operation: &str) -> bool {
    (operation == "fill" && choice["editable"] == true)
        || (operation == "click"
            && choice["effect"]["href"].is_null()
            && !(choice["tag"] == "INPUT"
                && matches!(choice["inputType"].as_str(), Some("checkbox" | "radio"))))
}

// A script-backed button (including a prepared search) can submit a form.
// Strict decisions never synthesize an activation for it.
fn requires_model_choice(snapshot: &Value, action: &Action) -> bool {
    matches!(action.operation.as_str(), "submit" | "enter")
        || (action.operation == "click"
            && snapshot["choices"]
                .as_array()
                .and_then(|choices| choices.iter().find(|choice| choice["id"] == action.target))
                .is_none_or(|choice| opaque_effect(choice, "click")))
}

fn menu_actions(
    snapshot: &Value,
    values: &Value,
    helper_available: bool,
    menu: ActionMenu,
    submit_available: impl Fn(&str) -> bool,
) -> BrowserResult<Vec<Action>> {
    let mut actions = Vec::new();
    let document = snapshot["url"].as_str().and_then(|s| validate_url(s).ok());
    let mut first_required_fill = HashMap::new();
    let mut validating_submits = Vec::new();
    let choices = snapshot["choices"].as_array().ok_or("observation_failed")?;
    let values = values.as_object().ok_or("invalid_request")?;
    for choice in choices {
        let Some(operation) = choice["operation"].as_str() else {
            continue;
        };
        let Some(target) = choice["id"].as_str() else {
            continue;
        };
        let label = choice["label"].as_str().unwrap_or_default();
        let current = choice["current"].as_str().unwrap_or_default();
        match operation {
            "scroll" => actions.push(Action {
                operation: operation.to_owned(),
                target: target.to_owned(),
                value: Some("reveal".to_owned()),
                preparation_label: None,
                description: format!("Scroll to the link {label:?} to bring it into view"),
            }),
            "fill" => {
                if menu == ActionMenu::WithoutOpaque && opaque_effect(choice, operation) {
                    continue;
                }
                let provided = supplied_field_value(choice, values);
                if let Some(value) = provided.and_then(Value::as_str).filter(|v| *v != current) {
                    if !value.is_empty()
                        && current.is_empty()
                        && choice["missingRequiredValue"] == true
                        && let Some(owner) = choice["formOwner"].as_u64()
                    {
                        first_required_fill
                            .entry(owner)
                            .or_insert((actions.len(), label));
                    }
                    actions.push(Action {
                        operation: operation.to_owned(),
                        target: target.to_owned(),
                        value: Some(value.to_owned()),
                        preparation_label: None,
                        description: format!("Fill {label:?} with its provided value"),
                    });
                } else if provided.is_none() && current.is_empty() && helper_available {
                    actions.push(Action {
                        operation: operation.to_owned(),
                        target: target.to_owned(),
                        value: None,
                        preparation_label: None,
                        description: format!("Fill {label:?} with a value generated for the task"),
                    });
                }
                if choice["effect"]["destination"].is_array()
                    && !current.is_empty()
                    && choice["tag"] == "INPUT"
                    && !actions
                        .iter()
                        .any(|action| action.target == target && action.operation == "fill")
                {
                    actions.push(Action {
                        operation: "enter".to_owned(),
                        target: target.to_owned(),
                        value: None,
                        preparation_label: None,
                        description: format!("Press Enter in {label:?}"),
                    });
                }
            }
            "select" => {
                let selected_label = choice["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|option| option["value"] == current)
                    .and_then(|option| option["label"].as_str())
                    .unwrap_or("");
                for option in choice["options"].as_array().into_iter().flatten() {
                    let Some(value) = option["value"].as_str() else {
                        continue;
                    };
                    if option["disabled"] == true || value == current || value.is_empty() {
                        continue;
                    }
                    actions.push(Action {
                        operation: operation.to_owned(),
                        target: target.to_owned(),
                        value: Some(value.to_owned()),
                        preparation_label: None,
                        description: format!(
                            "Select {:?} for {label:?}; selected {selected_label:?}",
                            option["label"].as_str().unwrap_or("")
                        ),
                    });
                }
            }
            "click" => {
                let submits = choice["effect"]["destination"].is_array()
                    && matches!(choice["inputType"].as_str(), Some("submit" | "image"));
                if submits && !submit_available(target) {
                    continue;
                }
                let operation = if submits { "submit" } else { operation };
                if menu == ActionMenu::WithoutOpaque && opaque_effect(choice, operation) {
                    continue;
                }
                if submits
                    && choice["validatingSubmit"] == true
                    && let Some(owner) = choice["formOwner"].as_u64()
                {
                    validating_submits.push((actions.len(), owner, label));
                }
                let description = if let Some(checked) = native_checkbox_state(choice) {
                    if checked {
                        format!("Uncheck {label:?} (currently checked)")
                    } else {
                        format!("Check {label:?} (currently unchecked)")
                    }
                } else if choice["effect"]["navigationToggle"].is_object() {
                    let verb = if choice["effect"]["ariaState"]["expanded"] == "true" {
                        "Close"
                    } else {
                        "Open"
                    };
                    format!("{verb} navigation — click {label:?}")
                } else {
                    let state = if choice["tag"] == "INPUT" && choice["inputType"] == "radio" {
                        match current {
                            "true" | "false" => format!("; checked {current}"),
                            _ => String::new(),
                        }
                    } else {
                        let field = match choice["role"].as_str() {
                            Some("checkbox" | "radio" | "switch") => "checked",
                            Some("tab" | "option") => "selected",
                            Some("combobox") => "expanded",
                            _ => "",
                        };
                        choice["effect"]["ariaState"][field]
                            .as_str()
                            .filter(|value| matches!(*value, "true" | "false" | "mixed"))
                            .map(|value| format!("; {field} {value}"))
                            .unwrap_or_default()
                    };
                    let destination = link_caption(choice, document.as_ref());
                    format!("Click {label:?}{state}{destination}")
                };
                actions.push(Action {
                    operation: operation.to_owned(),
                    target: target.to_owned(),
                    value: None,
                    preparation_label: None,
                    description,
                });
            }
            _ => {}
        }
    }
    // A blocked native submit can offer one real field edit toward that button's goal.
    // A later observation and decision are needed before any submission.
    for (submit_index, owner, button_label) in validating_submits {
        let Some(&(fill_index, field_label)) = first_required_fill.get(&owner) else {
            continue;
        };
        if [submit_index, fill_index].into_iter().all(|i| {
            proposal(snapshot, &actions[i]).is_ok_and(|p| p["classification"] == "ordinary")
        }) {
            let mut preparation = actions[fill_index].clone();
            preparation.preparation_label = Some(format!(
                "Prepare {button_label:?} — fill {field_label:?} with its supplied value (this step fills one field)"
            ));
            actions[submit_index] = preparation;
        }
    }
    for direction in ["down", "up"] {
        if snapshot["scroll"][direction] == true {
            actions.push(Action {
                operation: "scroll".to_owned(),
                target: String::new(),
                value: Some(direction.to_owned()),
                preparation_label: None,
                description: format!("Scroll {direction}"),
            });
        }
    }
    actions.push(Action {
        operation: "wait".to_owned(),
        target: String::new(),
        value: None,
        preparation_label: None,
        description: "Wait for a changing page".to_owned(),
    });
    for (operation, description) in [
        ("done", "DONE — the requested goal is complete"),
        (
            "unable",
            "UNABLE — the requested goal cannot be completed with available controls",
        ),
    ] {
        actions.push(Action {
            operation: operation.to_owned(),
            target: String::new(),
            value: None,
            preparation_label: None,
            description: description.to_owned(),
        });
    }
    Ok(actions)
}

fn paginate_actions(actions: Vec<Action>, offset: usize, maximum: usize) -> Vec<Action> {
    if actions.len() <= maximum {
        return actions;
    }
    let (stops, controls): (Vec<_>, Vec<_>) = actions
        .into_iter()
        .partition(|action| maximum >= 4 && matches!(action.operation.as_str(), "done" | "unable"));
    let width = maximum.saturating_sub(stops.len() + 1).max(1);
    let start = offset % controls.len();
    let mut offered = controls
        .iter()
        .skip(start)
        .take(width)
        .cloned()
        .collect::<Vec<_>>();
    offered.push(Action {
        operation: "more_controls".to_owned(),
        target: String::new(),
        value: None,
        preparation_label: None,
        description: format!(
            "Show the next group of controls on this page ({} total)",
            controls.len()
        ),
    });
    offered.extend(stops);
    offered
}

fn proposal(snapshot: &Value, action: &Action) -> BrowserResult<Value> {
    let document_url = snapshot["url"].as_str().ok_or("observation_failed")?;
    let document = validate_url(document_url)?;
    let choice = snapshot["choices"]
        .as_array()
        .and_then(|choices| choices.iter().find(|choice| choice["id"] == action.target));
    let mut signals = Vec::new();
    let mut destination = document_url;
    let mut semantics = json!([action.operation, action.target]);
    if let Some(choice) = choice {
        // Revealing an offscreen link only scrolls the current document.
        // Activation gets a fresh proposal with the visible link's full effect.
        if !action.is_reveal() {
            signals.push(choice["label"].as_str().unwrap_or_default().to_owned());
        }
        let effect = &choice["effect"];
        if effect["download"] == true {
            return reject("unsupported_operation");
        }
        if effect["sensitiveForm"] == true {
            return reject("privacy_blocked");
        }
        signals.extend(
            effect["signals"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
        destination = effect["href"]
            .as_str()
            .or_else(|| effect["destination"][0].as_str())
            .unwrap_or(document_url);
        semantics = json!([
            choice["label"],
            choice["operation"],
            choice["tag"],
            choice["inputType"],
            effect
        ]);
    }
    let destination = validate_url(destination)?;
    let opaque = choice.is_some_and(|choice| opaque_effect(choice, &action.operation));
    let classification = classify(destination.as_str(), &signals, opaque);
    match classification {
        Classification::Consequential => return reject("consequential_action_blocked"),
        Classification::Unresolved => {}
        Classification::Ordinary => {}
    }
    let origin = document.origin().ascii_serialization();
    let destination_origin = destination.origin().ascii_serialization();
    if origin != destination_origin {
        return reject("task_scope_expansion_required");
    }
    Ok(
        json!({"kind":"beta","url":document_url,"document_origin":origin,
        "destination_origin":destination_origin,"destination_url":destination.as_str(),
        "operation":action.operation,"target":action.target,"description":action.description,
        "input_value":action.value,
        "classification":if classification==Classification::Ordinary {"ordinary"}else{"unresolved"},
        "residual_risk":if opaque {"The control invokes page-defined behavior. Its exact browser-side effect is unknown."}else{"The page can run its own handlers during this native interaction."},
        "semantic_fingerprint":crate::sha256_hex(&serde_json::to_vec(&json!([semantics, action.value]))?)}),
    )
}

fn checks(page: &mut MatrixPage, requested: &[Value]) -> BrowserResult<bool> {
    page.read_public_checks(requested)
}

fn matches_destination(observed: &reqwest::Url, approved: &(reqwest::Url, bool)) -> bool {
    let (destination, query_allowed) = approved;
    observed == destination
        || (*query_allowed
            && observed.origin() == destination.origin()
            && observed.path() == destination.path()
            && observed.fragment() == destination.fragment())
}

fn finish(outcome: &mut TaskOutcome, has_checks: bool, unable: bool) {
    outcome.terminal = if has_checks {
        "verification_failed"
    } else if unable {
        "blocked"
    } else {
        "completed_unverified"
    }
    .to_owned();
    outcome.functional = if has_checks { "failed" } else { "unverified" }.to_owned();
    outcome.reason = Some(
        if has_checks {
            "verification_failed"
        } else if unable {
            "model_unable"
        } else {
            "completed_unverified"
        }
        .to_owned(),
    );
}

fn begin_decision(
    stopped: &AtomicBool,
    cancelled: Option<&AtomicBool>,
    deadline: Instant,
    calls: &mut u64,
) -> Option<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    // This is the handoff to the transport. An already dispatched request
    // still counts, even if the browser stops before an answer arrives.
    if stopped.load(Ordering::Acquire) || cancelled.is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return None;
    }
    if !remaining.is_zero() {
        *calls += 1;
    }
    Some(remaining)
}

fn decision_with_service<T: Send>(
    simple: bool,
    decide: impl FnOnce(&AtomicBool) -> T + Send,
    service: impl FnOnce(&dyn Fn() -> bool) -> BrowserResult<()>,
) -> BrowserResult<(T, BrowserResult<()>)> {
    let stopped = AtomicBool::new(false);
    if !simple {
        return Ok((decide(&stopped), Ok(())));
    }
    std::thread::scope(|scope| {
        let pending = std::thread::Builder::new().spawn_scoped(scope, || decide(&stopped))?;
        let network = service(&|| pending.is_finished());
        if network.is_err() {
            // Stop a pending send, but always join an in-flight request.
            stopped.store(true, Ordering::Release);
        }
        let answer = pending.join().map_err(|_| "provider_request_failed")?;
        Ok((answer, network))
    })
}

pub fn execute(request: &Value, provider: Provider, control: &dyn RunControl) -> TaskOutcome {
    execute_with_existing_tab(
        request,
        TaskExecution::Model(provider, None),
        control,
        ExistingTabPresentation::Foreground,
        ActionMenu::All,
    )
}

pub(crate) fn execute_with_existing_tab(
    request: &Value,
    execution: TaskExecution,
    control: &dyn RunControl,
    presentation: ExistingTabPresentation,
    menu: ActionMenu,
) -> TaskOutcome {
    execute_with_policy(
        request,
        execution,
        control,
        presentation,
        menu,
        BatchMode::Off,
    )
}

pub(crate) fn execute_with_policy(
    request: &Value,
    execution: TaskExecution,
    control: &dyn RunControl,
    presentation: ExistingTabPresentation,
    menu: ActionMenu,
    batch_mode: BatchMode,
) -> TaskOutcome {
    let mut normalized = request.clone();
    if let Some(fields) = normalized.as_object_mut() {
        for (field, default) in [
            ("mode", json!("isolated")),
            ("checks", json!([])),
            ("values", json!({})),
            ("privacy", json!({})),
            ("limits", json!({})),
        ] {
            fields.entry(field.to_owned()).or_insert(default);
        }
        if let Some(goal) = fields.get("goal").and_then(Value::as_str).map(str::trim) {
            fields.insert("goal".to_owned(), json!(goal));
        }
    }
    let request = &normalized;
    let started = Instant::now();
    let mut outcome = TaskOutcome {
        terminal: "failed".to_owned(),
        functional: "not_run".to_owned(),
        visual_diagnostic: if request["visual"] == true {
            "not_run"
        } else {
            "not_requested"
        }
        .to_owned(),
        reason: None,
        last_url: None,
        usage: json!({"calls":0,"steps":0,"input_bytes":0,"output_bytes":0,"stored_bytes":0}),
        timings: json!({}),
        evidence: Vec::new(),
        recovery: None,
        artifacts: Vec::new(),
    };
    let mut counters = None;
    let mut batches = BatchRun::default();
    let mut unobserved_input = false;
    let active_action_ordinal = Cell::new(None);
    let last_dispatch = Cell::new(RecoveryDispatch::NotDispatched);
    let active_recovery_proof = Cell::new(None);
    let mut progress = BudgetProgress::default();
    let exhausted = Cell::new("unknown");
    let note_provider_failure = |error: &crate::provider::ProviderError| {
        if error.to_string() == "budget_limit" {
            exhausted.set("provider_timeout");
        }
    };
    let alive = |deadline: Instant| -> BrowserResult<()> {
        if control.cancelled() {
            return reject("cancelled");
        }
        if Instant::now() >= deadline {
            exhausted.set("deadline");
            return reject("budget_limit");
        }
        Ok(())
    };
    let result = (|| -> BrowserResult<()> {
        let mode = request["mode"].as_str().unwrap_or("isolated");
        if !matches!(mode, "isolated" | "existing_chrome") {
            return reject("unsupported_mode");
        }

        let goal = request["goal"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.chars().count() <= 4000)
            .ok_or("invalid_request")?;
        let url = request["start_url"].as_str().ok_or("invalid_request")?;
        let parsed = validate_url(url)?;
        if classify(url, &[], false) == Classification::Consequential {
            return reject("consequential_action_blocked");
        }
        let requested = request["checks"]
            .as_array()
            .filter(|a| a.len() <= 32)
            .ok_or("invalid_request")?;
        let values = request["values"]
            .as_object()
            .filter(|v| {
                v.len() <= 32
                    && v.iter().all(|(k, v)| {
                        k.chars().count() <= 128
                            && v.as_str().is_some_and(|s| s.chars().count() <= 4000)
                    })
            })
            .ok_or("invalid_request")?;
        if !request["privacy"].is_object() || !request["limits"].is_object() {
            return reject("invalid_request");
        }
        let mut blocked = Vec::new();
        if let Some(items) = request["privacy"].get("blocked_literals") {
            for literal in items
                .as_array()
                .filter(|a| a.len() <= 32)
                .ok_or("invalid_request")?
            {
                blocked.push(
                    literal
                        .as_str()
                        .filter(|s| !s.is_empty() && s.chars().count() <= 256)
                        .ok_or("invalid_request")?
                        .to_owned(),
                );
            }
        }
        private_text(
            &json!({"goal":goal,"values":values,"start_url":url}),
            &blocked,
        )?;
        let mut pending_find = crate::tool_contracts::find_terms(request)?;
        if let Some(terms) = &pending_find {
            if !matches!(execution, TaskExecution::Model(..)) {
                return reject("invalid_request");
            }
            private_text(&request["find"], &blocked)?;
            private_text(&json!(terms), &blocked)?;
        }
        let seconds = request["limits"]
            .get("max_seconds")
            .map_or(Some(120.0), Value::as_f64)
            .filter(|s| s.is_finite() && *s > 0.0 && *s <= 600.0)
            .ok_or("invalid_request")?;
        let mut budget = Budget {
            deadline: started + Duration::from_secs_f64(seconds),
            steps: 0,
            calls: 0,
            input_bytes: 0,
            output_bytes: 0,
            max_steps: bounded(request, "max_steps", 12, 1000)?,
            max_calls: bounded(request, "max_provider_calls", 12, 1000)?,
            max_input: bounded(request, "max_input_bytes", 262144, 16777216)? as usize,
            max_output: bounded(request, "max_output_bytes", 262144, 16777216)? as usize,
            max_stored: bounded(request, "max_stored_bytes", 10485760, 104857600)? as usize,
        };
        let (provider_name, operations): (_, &[&str]) = match &execution {
            TaskExecution::Model(provider, _) => (
                provider.name(),
                &[
                    "navigate", "click", "fill", "select", "enter", "submit", "scroll", "wait",
                ],
            ),
            TaskExecution::Extract(None) => ("none", &["navigate", "read"]),
            TaskExecution::Extract(Some(PageGrant::WebSocket(_))) => {
                ("none", &["navigate", "read", "websocket"])
            }
            TaskExecution::Extract(Some(_)) => ("none", &["navigate", "read", "redirect"]),
        };
        alive(budget.deadline)?;
        let mut initial_scope = json!({
            "kind": "alpha",
            "mode": mode,
            "goal": goal,
            "start_url": url,
            "origin": parsed.origin().ascii_serialization(),
            "provider": provider_name,
            "operations": operations,
            "budgets": {
                "max_seconds": seconds,
                "max_steps": budget.max_steps,
                "max_provider_calls": budget.max_calls,
                "max_input_bytes": budget.max_input,
                "max_output_bytes": budget.max_output,
                "max_stored_bytes": budget.max_stored
            }
        });
        if pending_find.is_some() {
            initial_scope["find"] = request["find"].clone();
            private_text(&initial_scope, &blocked)?;
        }
        let permission = match &execution {
            TaskExecution::Extract(Some(PageGrant::WebSocket(endpoint))) => {
                Some(("websocket", endpoint))
            }
            TaskExecution::Extract(Some(PageGrant::AppendQuery(key))) => {
                Some(("append_query", key))
            }
            TaskExecution::Extract(Some(PageGrant::Redirect(url)))
            | TaskExecution::Model(_, Some(url)) => Some(("redirect", url)),
            _ => None,
        };
        if let Some((field, permission)) = permission {
            if mode != "isolated" {
                return reject("invalid_request");
            }
            private_text(&json!(permission), &blocked)?;
            if field == "redirect"
                && (validate_url(permission)?.origin() != parsed.origin()
                    || classify(permission, &[], false) != Classification::Ordinary)
            {
                return reject("consequential_action_blocked");
            }
            initial_scope[field] = json!(permission);
        }
        control.approve(initial_scope)?;
        alive(budget.deadline)?;
        let (provider, initial_redirect) = match execution {
            TaskExecution::Model(provider, redirect) => (provider, redirect),
            TaskExecution::Extract(grant) => {
                let extract_mode = request["extract"]["mode"]
                    .as_str()
                    .ok_or("invalid_request")?;
                let max_bytes = request["extract"]["max_bytes"]
                    .as_u64()
                    .unwrap_or(EXTRACT_DEFAULT_MAX_BYTES) as usize;
                let max_bytes = max_bytes.min(budget.max_stored);
                let deadline = budget.deadline;
                let guard = || alive(deadline);
                let existing = (mode == "existing_chrome").then_some(presentation);
                counters = Some(budget);
                let captured = run_extraction_scenario(
                    parsed.as_str(),
                    deadline.saturating_duration_since(Instant::now()),
                    &guard,
                    existing,
                    grant.as_ref(),
                    |page| {
                        let (raw, verified) =
                            page.capture_extraction(extract_mode, requested, &guard)?;
                        private_text(&raw, &blocked)?;
                        if !requested.is_empty() && !verified {
                            return Ok(None);
                        }
                        let appended_value = if let Some(PageGrant::AppendQuery(key)) = &grant
                            && raw["url"] != parsed.as_str()
                        {
                            let token = raw["url"]
                                .as_str()
                                .and_then(|url| url.strip_prefix(parsed.as_str()))
                                .and_then(|suffix| suffix.strip_prefix(&format!("&{key}=")))
                                .ok_or("document_changed")?;
                            Some(token)
                        } else {
                            None
                        };
                        let artifact = crate::page_extraction::encode(
                            &raw,
                            extract_mode,
                            max_bytes,
                            appended_value,
                        )?;
                        let published: Value = serde_json::from_slice(&artifact)?;
                        private_text(&published, &blocked)?;
                        let exported_url = published["url"].as_str().ok_or("observation_failed")?;
                        page.check_extraction_document(&guard)?;
                        Ok(Some((artifact, exported_url.to_owned(), verified)))
                    },
                )?;
                guard()?;
                finish(&mut outcome, !requested.is_empty(), false);
                if let Some((artifact, exported_url, verified)) = captured {
                    outcome.last_url = Some(exported_url);
                    outcome
                        .artifacts
                        .push(("application/json".to_owned(), artifact));
                    if verified {
                        outcome.functional = "verified".to_owned();
                        outcome.reason = None;
                        outcome
                            .evidence
                            .push("All independent completion checks passed.".to_owned());
                    }
                }
                return Ok(());
            }
        };
        let session = if matches!(provider, Provider::Fixture) {
            None
        } else {
            Some(provider.session()?)
        };
        let advise_alternatives =
            !crate::find_change_enabled("conditions") || conditional_goal(goal);
        let route_only =
            !requested.is_empty() && requested.iter().all(|check| check["kind"] == "route");
        let can_verify_large_destination =
            route_only && request["visual"] != true && blocked.is_empty();
        alive(budget.deadline)?;
        let deadline = budget.deadline;
        let cancelled = control.cancellation_flag();
        let run = {
            let simple = mode == "isolated"
                && session.is_some()
                && requested.is_empty()
                && request["visual"] != true
                && request["require_confirmation"] != true
                && blocked.is_empty();
            let run_page = |page: &mut MatrixPage| {
                let strict = batch_mode != BatchMode::Off && session.is_some();
                if strict {
                    page.enable_strict_forms();
                }
                // Each find-backed choice must use the evidence from its own
                // observation. A group spans multiple observations.
                let allow_groups = batch_mode.offers_groups()
                    && request.get("find").is_none()
                    && mode == "isolated"
                    && !requested.is_empty()
                    && request["visual"] != true;
                if page.background_focus_emulation_unavailable() {
                    outcome
                        .evidence
                        .push("browser:background_focus_emulation_unavailable".to_owned());
                }
                let mut history = Vec::<String>::new();
                let mut page_history = PageHistory::default();
                let mut done_recovery = DoneRecovery::Available;
                let mut ordered_unable_reconsidered = false;
                let mut ordered_unable_pending = None;
                let mut previous_url = parsed.clone();
                let mut approved_destination = (parsed.clone(), false);
                let mut after_action = false;
                let mut awaiting_route = false;
                let mut activated_link: Option<(i64, String, String)> = None;
                let mut control_offset = 0usize;
                let mut control_state = String::new();
                let mut reobserve_available = true;
                let mut action_attempt = 0u64;
                let mut snapshot_sequence = 0u64;
                let mut pending_trace: Option<ActionTrace> = None;
                let mut preparation = preparation::Preparation::new(goal, values);
                loop {
                    alive(budget.deadline)?;
                    page.clear_find_binding();
                    // History advances only after a completed action or a reconciled
                    // route. The settlement shortcut below covers only some actions.
                    if !history.is_empty()
                        && let Some(terms) = pending_find.take()
                    {
                        page.enable_find(&terms);
                    }
                    let checking_route = std::mem::take(&mut awaiting_route);
                    if checking_route && !after_action {
                        page.wait_for_route_change(&|| alive(budget.deadline))?;
                    }
                    // A speculative decision on a changing document costs a call
                    // even when discarded. Leave room for two more actions and
                    // the final DONE decision on settled observations.
                    if budget.max_calls.saturating_sub(budget.calls) <= 3 || !reobserve_available {
                        page.finish_document_wait(&|| alive(budget.deadline))?;
                    }
                    let mut snapshot = if std::mem::take(&mut after_action) {
                        page.snapshot_after_action_guarded(&|| alive(budget.deadline))?
                    } else {
                        page.snapshot_guarded(&|| alive(budget.deadline))?
                    };
                    // Bound the extra render window even for permanent overlays.
                    // Each pass revalidates the document, URL and hit targets.
                    if simple
                        && snapshot_sequence == 0
                        && page.loading_covers_links()
                        && snapshot["url"] == parsed.as_str()
                        && page.observation_context().is_some()
                    {
                        outcome.note_browser_diagnostic("first_observation", "links_covered");
                        for _ in 0..4 {
                            if !page.loading_covers_links()
                                || deadline.saturating_duration_since(Instant::now())
                                    < Duration::from_secs(2)
                            {
                                break;
                            }
                            snapshot =
                                page.reobserve_initial_screen(&snapshot, &|| alive(deadline))?;
                        }
                    }
                    // Include events drained by checks or menu construction.
                    // A pending group keeps its original marker across edits.
                    let snapshot_activity = allow_groups.then(|| page.batch_activity()).flatten();
                    snapshot_sequence += 1;
                    let oversized = snapshot["oversized"] == true;
                    if oversized && !(can_verify_large_destination && unobserved_input) {
                        if unobserved_input {
                            outcome
                                .note_browser_diagnostic("action_observation", "observation_limit");
                        } else if outcome.last_url.is_none() {
                            outcome
                                .note_browser_diagnostic("first_observation", "observation_limit");
                        }
                        return reject("observation_limit");
                    }
                    private_text(&snapshot, &blocked)?;
                    if let Some(mut trace) = pending_trace.take() {
                        trace.snapshot = snapshot_sequence;
                        trace.record(&mut outcome.evidence, "observation", "received");
                    }
                    preparation.observe(&snapshot, page.observation_context());
                    let observed =
                        validate_url(snapshot["url"].as_str().ok_or("observation_failed")?)?;
                    if snapshot_sequence == 1
                        && mode == "isolated"
                        && page.observed_initial_redirect(
                            parsed.as_str(),
                            observed.as_str(),
                            initial_redirect.as_deref(),
                            &|| alive(budget.deadline),
                        )?
                    {
                        approved_destination = (observed.clone(), false);
                    }
                    let destination = &approved_destination.0;
                    // A route check needs the live URL, even when the new page
                    // cannot fit in a snapshot for model decisions.
                    if oversized
                        && (observed == previous_url
                            || &observed != destination
                            || observed.origin() != previous_url.origin())
                    {
                        let code = if observed == previous_url {
                            "observation_limit"
                        } else {
                            "unexpected_url"
                        };
                        outcome.note_browser_diagnostic("action_observation", code);
                        return reject("observation_limit");
                    }
                    if observed != previous_url
                        && !matches_destination(&observed, &approved_destination)
                    {
                        let stage = if outcome.last_url.is_none() {
                            "first_observation"
                        } else {
                            "action_observation"
                        };
                        outcome.note_browser_diagnostic(stage, "unexpected_url");
                        return reject("action_outcome_unknown");
                    }
                    previous_url = observed;
                    outcome.last_url = snapshot["url"].as_str().map(str::to_owned);
                    // Simple snapshots already revalidate the document with
                    // the cancellation guard. They have no checks to verify.
                    let verified = !simple && checks(page, requested)?;
                    alive(budget.deadline)?;
                    if oversized && !verified {
                        outcome.note_browser_diagnostic("action_observation", "observation_limit");
                        return reject("observation_limit");
                    }
                    // A scripted route can appear and disappear while the snapshot
                    // drains CDP events. Check it only after that observation.
                    let checking_route = checking_route
                        || (simple && unobserved_input && page.saw_same_document_destination());
                    if checking_route && (&previous_url != destination || (route_only && !verified))
                    {
                        outcome.note_browser_diagnostic("action_observation", "route_unconfirmed");
                        return reject("action_outcome_unknown");
                    }
                    let expected =
                        batches.observe(page, &snapshot, verified, &|| alive(deadline))?;
                    unobserved_input = false;
                    progress.observe(&snapshot, page.observation_context())?;
                    let fail_batch = |outcome: &mut TaskOutcome| {
                        outcome.recovery = Some(ActionRecovery {
                            action_ordinal: active_action_ordinal.get(),
                            dispatch: last_dispatch.get(),
                            reconciliation: RecoveryReconciliation::Unsupported,
                            continuation_available: false,
                            next_action: RecoveryNextAction::InspectResult,
                            proof: active_recovery_proof.get(),
                        });
                        finish(outcome, true, false);
                    };
                    if !expected {
                        fail_batch(&mut outcome);
                        return Ok(());
                    }
                    // Keep the confirmed prefix as the recovery anchor until
                    // a new attempt installs its own ordinal and proof.
                    if !batches.active() {
                        active_action_ordinal.set(None);
                    }
                    if verified {
                        let report = serde_json::to_vec(&json!({"checks_passed":requested.len()}))?;
                        if report.len() > budget.max_stored {
                            return reject("storage_limit");
                        }
                        outcome
                            .artifacts
                            .push(("application/json".to_owned(), report));
                        if request["visual"] == true {
                            outcome.visual_diagnostic = "incomplete".to_owned();
                            outcome.evidence.push("visual:unsafe_capture".to_owned());
                            let defaults = json!([{"width":390,"height":844},{"width":768,"height":1024},{"width":1440,"height":900}]);
                            let viewports = request
                                .get("viewports")
                                .unwrap_or(&defaults)
                                .as_array()
                                .filter(|v| !v.is_empty() && v.len() <= 3)
                                .ok_or("invalid_request")?;
                            for viewport in viewports {
                                alive(budget.deadline)?;
                                let geometry = page.inspect_geometry(
                                    viewport["width"].as_u64().ok_or("invalid_request")?,
                                    viewport["height"].as_u64().ok_or("invalid_request")?,
                                )?;
                                let bytes = serde_json::to_vec(&geometry)?;
                                let stored = outcome
                                    .artifacts
                                    .iter()
                                    .map(|(_, b)| b.len())
                                    .sum::<usize>();
                                if stored + bytes.len() > budget.max_stored {
                                    break;
                                }
                                outcome
                                    .artifacts
                                    .push(("application/json".to_owned(), bytes));
                            }
                        }
                        alive(budget.deadline)?;
                        outcome.functional = "verified".to_owned();
                        alive(budget.deadline)?;
                        outcome
                            .evidence
                            .push("All independent completion checks passed.".to_owned());
                        if let Some(evidence) = preparation.completion_evidence() {
                            outcome.evidence.push(evidence.to_owned());
                        }
                        return Ok(());
                    }
                    if done_recovery == DoneRecovery::VerifyFinal {
                        finish(&mut outcome, true, false);
                        return Ok(());
                    }
                    if let Some(limit) = budget.decision_limit() {
                        exhausted.set(limit);
                        return reject("budget_limit");
                    }
                    let mut available = menu_actions(
                        &snapshot,
                        &request["values"],
                        session
                            .as_ref()
                            .is_some_and(|session| session.text_helper_available()),
                        if simple { menu } else { ActionMenu::All },
                        |target| !strict || page.strict_submit_available(target),
                    )?;
                    progress.omit_repeated_invalid_submits(&snapshot, &mut available)?;
                    // A confirmed SPA transition may leave other checks pending.
                    // The same destination may be rendered as a new DOM node.
                    if let Some((world, loader, href)) = &activated_link
                        && page.observation_context() == Some((*world, loader.as_str()))
                    {
                        let links: HashSet<_> = snapshot["choices"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|c| c["tag"] == "A" && c["effect"]["href"] == *href)
                            .filter_map(|c| c["id"].as_str())
                            .collect();
                        available.retain(|a| {
                            a.operation != "click" || !links.contains(a.target.as_str())
                        });
                    }
                    if strict {
                        available.retain(|a| {
                            a.operation != "enter" || page.strict_enter_available(&a.target)
                        });
                        for action in &mut available {
                            match action.operation.as_str() {
                                "enter" => action.description.push_str(" (may submit this form)"),
                                "submit" => {
                                    let label = action
                                        .description
                                        .strip_prefix("Click ")
                                        .unwrap_or(&action.description);
                                    action.description = format!("Submit {label}");
                                }
                                _ => {}
                            }
                        }
                    }
                    let prepared_selection = preparation
                        .select(&snapshot, values, &mut available)
                        .filter(|action| !strict || !requires_model_choice(&snapshot, action));
                    let state_key = crate::sha256_hex(&serde_json::to_vec(&json!([
                        snapshot["text"],
                        available
                            .iter()
                            .map(|action| action
                                .preparation_label
                                .as_ref()
                                .unwrap_or(&action.description))
                            .collect::<Vec<_>>()
                    ]))?);
                    if state_key != control_state {
                        control_offset = 0;
                        control_state = state_key;
                    }
                    let menu_len = available.len();
                    let mut offered = paginate_actions(
                        available,
                        control_offset,
                        session
                            .as_ref()
                            .map_or(255, |session| session.max_choices()),
                    );
                    let reconsidering_ordered_unable =
                        if let Some(previous) = ordered_unable_pending.take() {
                            if preparation
                                .ready_ordered_submit(&snapshot, &offered)
                                .as_ref()
                                != Some(&previous)
                            {
                                outcome.evidence.push(
                                    "ordered_submit:unable_reconsideration_cancelled".to_owned(),
                                );
                                finish(&mut outcome, true, true);
                                return Ok(());
                            }
                            outcome
                                .evidence
                                .push("ordered_submit:unable_binding_revalidated".to_owned());
                            true
                        } else {
                            false
                        };
                    let reconsidering_done = done_recovery == DoneRecovery::Pending;
                    let base_labels = base_labels(&offered, reconsidering_done);
                    private_text(&json!(base_labels), &blocked)?;
                    let source;
                    let mut selected = if batches.active() {
                        source = DecisionSource::Group;
                        let Some(action) = batches
                            .next(&snapshot, &offered)
                            .filter(|_| prepared_selection.is_none() && preparation.allows_batch())
                        else {
                            // Drain pending activity even when the menu alone
                            // already rules out the next edit.
                            batches.current(page, &|| alive(budget.deadline))?;
                            fail_batch(&mut outcome);
                            return Ok(());
                        };
                        action
                    } else if let Some(action) = prepared_selection {
                        source = DecisionSource::Local;
                        action
                    } else if let Some(session) = &session {
                        let remaining_input = budget.max_input.saturating_sub(budget.input_bytes);
                        let calls_left = (budget.max_calls - budget.calls) as usize;
                        let window = budget.decision_window(page.content_pending());
                        let can_advance = !history.is_empty()
                            && !window.loading
                            && !progress.was_loading
                            && window.remaining > 1;
                        let choices = snapshot["choices"].as_array().ok_or("observation_failed")?;
                        let mut labels =
                            decision_labels(&offered, choices, values, reconsidering_done);
                        if labels != base_labels && private_text(&json!(labels), &blocked).is_err()
                        {
                            labels.clone_from(&base_labels);
                        }
                        // Optional context shares the remaining budget with later decisions.
                        let state = page_history.decision_state(
                            &snapshot,
                            &history,
                            &blocked,
                            reconsidering_done,
                            reconsidering_ordered_unable,
                            |state| {
                                Ok(session.decision_request_bytes(goal, state, &labels)?.len()
                                    <= remaining_input / calls_left)
                            },
                        )?;
                        if labels != base_labels
                            && session.decision_request_bytes(goal, &state, &labels)?.len()
                                > remaining_input / calls_left
                        {
                            labels = base_labels;
                        }
                        let mut state = if let Some(observation) = page.find_observation() {
                            let projected = find::project(
                                state,
                                observation,
                                remaining_input,
                                calls_left,
                                &blocked,
                                |view| Ok(session.decision_request_bytes(goal, view, &labels)?),
                            )?;
                            if let Some(shown) = projected.get("find") {
                                page.bind_find(shown);
                            }
                            projected
                        } else {
                            // The initial screen and a search suppressed by opaque
                            // ancestry still use the original provider envelope.
                            if request.get("find").is_some() && !blocked.is_empty() {
                                find::check_request(
                                    &state,
                                    &session.decision_request_bytes(goal, &state, &labels)?,
                                    &blocked,
                                )?;
                            }
                            state
                        };
                        progress.guide_wait(
                            &state,
                            &offered,
                            &mut labels,
                            window,
                            choices,
                            |candidate| {
                                if !blocked.is_empty()
                                    && private_text(&json!(candidate), &blocked).is_err()
                                {
                                    return Ok(false);
                                }
                                let bytes =
                                    session.decision_request_bytes(goal, &state, candidate)?;
                                Ok(bytes.len() <= remaining_input / calls_left
                                    && find::check_request(&state, &bytes, &blocked).is_ok())
                            },
                        )?;
                        // guide_wait resets progress on loading or changed projected results.
                        // Drop only the repeated idle wait. Keep provider indices aligned, and
                        // leave paginated menus alone so their offsets remain stable.
                        if can_advance
                            && progress.unchanged_wait_streak == 1
                            && menu_len == offered.len()
                            && progress
                                .scroll_wait
                                .latest
                                .as_ref()
                                .is_some_and(|s| s.can_continue(&offered))
                            && crate::find_change_enabled("wait")
                            && let Some(index) = offered.iter().position(|a| a.operation == "wait")
                        {
                            let wait = labels.remove(index);
                            let bytes = session.decision_request_bytes(goal, &state, &labels)?;
                            if find::check_request(&state, &bytes, &blocked).is_ok() {
                                offered.remove(index);
                            } else {
                                labels.insert(index, wait);
                            }
                        }
                        // Preserve the initial request, projected evidence and recovery advice.
                        if can_advance && advise_alternatives {
                            guide_alternatives(&mut state, choices, &offered, |candidate| {
                                let bytes =
                                    session.decision_request_bytes(goal, candidate, &labels)?;
                                Ok(bytes.len() <= remaining_input / calls_left
                                    && find::check_request(candidate, &bytes, &blocked).is_ok())
                            })?;
                        }
                        if reconsidering_ordered_unable
                            && (private_text(&state, &blocked).is_err()
                                || session.decision_request_bytes(goal, &state, &labels)?.len()
                                    > remaining_input)
                        {
                            finish(&mut outcome, true, true);
                            return Ok(());
                        }
                        if done_recovery == DoneRecovery::Pending {
                            if private_text(&state, &blocked).is_err()
                                || session.decision_request_bytes(goal, &state, &labels)?.len()
                                    > remaining_input
                            {
                                alive(budget.deadline)?;
                                outcome.evidence.push("model:done".to_owned());
                                finish(&mut outcome, true, false);
                                return Ok(());
                            }
                            alive(budget.deadline)?;
                            done_recovery = DoneRecovery::Used;
                            outcome.evidence.push("model:done_reconsidered".to_owned());
                        }
                        alive(budget.deadline)?;
                        if reconsidering_ordered_unable {
                            outcome
                                .evidence
                                .push("ordered_submit:unable_reconsidered".to_owned());
                        }
                        let group = if allow_groups
                            && snapshot_activity.is_some()
                            && page.batch_activity() == snapshot_activity
                            && reobserve_available
                            && !checking_route
                            && !reconsidering_ordered_unable
                            && !ordered_unable_reconsidered
                            && done_recovery == DoneRecovery::Available
                            && preparation.allows_batch()
                            && calls_left >= 2
                            && menu_len < session.max_choices()
                            && let Some(plan) = action_batches::Batch::offer(
                                batch_mode, goal, &snapshot, values, &offered,
                            )
                            && budget.max_steps - budget.steps > plan.targets.len() as u64
                        {
                            batches.append_offer(
                                page,
                                plan,
                                &mut labels,
                                &blocked,
                                |full| {
                                    Ok(session.decision_request_bytes(goal, &state, full)?.len()
                                        <= remaining_input / calls_left)
                                },
                                &|| alive(deadline),
                            )?
                        } else {
                            None
                        };
                        let decide = |stopped: &AtomicBool| {
                            session.decide_guarded(
                                goal,
                                &state,
                                &labels,
                                remaining_input,
                                budget.max_output.saturating_sub(budget.output_bytes),
                                || {
                                    begin_decision(
                                        stopped,
                                        cancelled,
                                        budget.deadline,
                                        &mut budget.calls,
                                    )
                                },
                            )
                        };
                        let (answer, network) = decision_with_service(simple, decide, |done| {
                            page.service_during_decision(done, &|| alive(budget.deadline))
                        })?;
                        let answer = answer.inspect_err(note_provider_failure);
                        if let Ok(answer) = &answer {
                            budget.input_bytes += answer.request_bytes;
                            budget.output_bytes += answer.response_bytes;
                        }
                        alive(budget.deadline)?;
                        outcome.check_provider_network(network, !history.is_empty())?;
                        let answer = answer?;
                        if answer.choice == offered.len() {
                            source = DecisionSource::Group;
                            batches.start(group.ok_or("invalid_choice")?);
                            batches.next(&snapshot, &offered).ok_or("invalid_choice")?
                        } else {
                            source = DecisionSource::Model;
                            let mut action =
                                offered.get(answer.choice).ok_or("invalid_choice")?.clone();
                            if action.preparation_label.is_some() {
                                action.description.clone_from(&labels[answer.choice]);
                            }
                            action
                        }
                    } else {
                        source = DecisionSource::Local;
                        offered
                            .iter()
                            .find(|a| a.operation != "wait")
                            .ok_or("no_choices")?
                            .clone()
                    };
                    alive(budget.deadline)?;
                    let document_current =
                        page.confirm_document_snapshot(&snapshot, &|| alive(budget.deadline))?;
                    if !batches.current(page, &|| alive(budget.deadline))?
                        || !document_current
                        || !page.find_is_current(&|| alive(budget.deadline))?
                    {
                        if !batches.abandon_before_input() {
                            fail_batch(&mut outcome);
                            return Ok(());
                        }
                        // The call is already accounted for. No new input has
                        // been sent, so spend the existing stale-choice retry.
                        if document_current && !reobserve_available {
                            return reject("action_outcome_unknown");
                        }
                        reobserve_available = false;
                        outcome
                            .evidence
                            .push("recovery:observe_and_repropose".to_owned());
                        continue;
                    }
                    if !strict
                        && selected.operation == "done"
                        && session.is_some()
                        && !requested.is_empty()
                        && preparation.can_continue_after_done(&snapshot, &offered)
                    {
                        // The provider may have responded after completion or after
                        // the bound form changed. Reobserve before consuming the
                        // single submission opportunity.
                        let fresh = page.snapshot_guarded(&|| alive(budget.deadline))?;
                        snapshot_sequence += 1;
                        // This is a pre-input observation, so the large-route
                        // exception for an unobserved dispatched input cannot apply.
                        if fresh["oversized"] == true {
                            outcome
                                .note_browser_diagnostic("action_observation", "observation_limit");
                            return reject("observation_limit");
                        }
                        private_text(&fresh, &blocked)?;
                        let observed =
                            validate_url(fresh["url"].as_str().ok_or("observation_failed")?)?;
                        if observed != previous_url
                            && !matches_destination(&observed, &approved_destination)
                        {
                            outcome.note_browser_diagnostic("action_observation", "unexpected_url");
                            return reject("action_outcome_unknown");
                        }
                        let verified = checks(page, requested)?;
                        alive(budget.deadline)?;
                        if verified {
                            // Verify once through the normal URL/check path. A
                            // transient positive result cannot trigger another call.
                            done_recovery = DoneRecovery::VerifyFinal;
                            continue;
                        }
                        preparation.observe(&fresh, page.observation_context());
                        if let Some(completion) =
                            preparation.revalidate_after_done(&snapshot, &fresh, &offered)
                        {
                            outcome
                                .evidence
                                .push("model:done_with_ready_requested_form".to_owned());
                            snapshot = fresh;
                            selected = completion;
                        }
                    }
                    if selected.operation == "more_controls" {
                        control_offset += offered
                            .iter()
                            .filter(|action| {
                                !matches!(
                                    action.operation.as_str(),
                                    "done" | "unable" | "more_controls"
                                )
                            })
                            .count();
                        budget.steps += 1;
                        progress.more_controls += 1;
                        continue;
                    }
                    if matches!(selected.operation.as_str(), "done" | "unable") {
                        let model_with_checks = session.is_some() && !requested.is_empty();
                        if selected.operation == "unable"
                            && !ordered_unable_reconsidered
                            && done_recovery == DoneRecovery::Available
                            && model_with_checks
                            && budget.calls < budget.max_calls
                            && budget.steps < budget.max_steps
                            && budget.input_bytes < budget.max_input
                            && budget.output_bytes < budget.max_output
                            && let Some(binding) =
                                preparation.ready_ordered_submit(&snapshot, &offered)
                        {
                            ordered_unable_reconsidered = true;
                            ordered_unable_pending = Some(binding);
                            outcome.evidence.push("model:unable".to_owned());
                            outcome
                                .evidence
                                .push("ordered_submit:unable_reobserve".to_owned());
                            continue;
                        }
                        if !ordered_unable_reconsidered
                            && done_recovery.request(
                                &selected.operation,
                                model_with_checks,
                                &budget,
                            )
                        {
                            continue;
                        }
                        if model_with_checks {
                            outcome
                                .evidence
                                .push(format!("model:{}", selected.operation));
                            if selected.operation == "done" {
                                // The page may have changed while the provider was responding.
                                done_recovery = DoneRecovery::VerifyFinal;
                                continue;
                            }
                        }
                        // The page can navigate during even the first decision,
                        // without any browser input from the runner.
                        if simple {
                            let live =
                                page.revalidate_navigation_guarded(&|| alive(budget.deadline));
                            alive(budget.deadline)?;
                            if let Err(error) = live {
                                outcome.note_browser_error(error.as_ref());
                                return reject("action_outcome_unknown");
                            }
                        }
                        finish(
                            &mut outcome,
                            !requested.is_empty(),
                            selected.operation == "unable",
                        );
                        return Ok(());
                    }
                    let scope = proposal(&snapshot, &selected)?;
                    private_text(&scope, &blocked)?;
                    let mut generated_fill = None;
                    if selected.operation == "fill" && selected.value.is_none() {
                        if budget.calls >= budget.max_calls {
                            exhausted.set("provider_calls");
                            return reject("budget_limit");
                        }
                        let choice = snapshot["choices"]
                            .as_array()
                            .and_then(|choices| {
                                choices
                                    .iter()
                                    .find(|choice| choice["id"] == selected.target)
                            })
                            .ok_or("observation_failed")?;
                        let session = session.as_ref().ok_or("text_helper_unavailable")?;
                        if simple {
                            generated_fill =
                                Some(MatrixPage::generated_fill_binding(&snapshot, choice));
                        }
                        // A choice and the value generated for it are separate
                        // requests. Neither may act on stale instructions.
                        let mut still_current = |page: &mut MatrixPage| -> BrowserResult<bool> {
                            alive(deadline)?;
                            let current = match &generated_fill {
                                Some(fill) => {
                                    page.revalidate_generated_choice(fill, &|| alive(deadline))?
                                }
                                None => true,
                            } && page.find_is_current(&|| alive(deadline))?;
                            if !current && !std::mem::take(&mut reobserve_available) {
                                return reject("action_outcome_unknown");
                            }
                            Ok(current)
                        };
                        if !still_current(page)? {
                            continue;
                        }
                        let generate = |stopped: &AtomicBool| {
                            session.generate_text_guarded(
                                goal,
                                choice["label"].as_str().unwrap_or_default(),
                                snapshot["text"].as_str().unwrap_or_default(),
                                &blocked,
                                (
                                    budget.max_input.saturating_sub(budget.input_bytes),
                                    budget.max_output.saturating_sub(budget.output_bytes),
                                ),
                                || {
                                    begin_decision(
                                        stopped,
                                        cancelled,
                                        budget.deadline,
                                        &mut budget.calls,
                                    )
                                },
                            )
                        };
                        let (generated, network) =
                            decision_with_service(simple, generate, |done| {
                                page.service_during_decision(done, &|| alive(deadline))
                            })?;
                        let generated = generated.inspect_err(note_provider_failure);
                        if let Ok(generated) = &generated {
                            budget.input_bytes += generated.request_bytes;
                            budget.output_bytes += generated.response_bytes;
                        }
                        alive(budget.deadline)?;
                        outcome.check_provider_network(network, !history.is_empty())?;
                        let generated = generated?;
                        if !still_current(page)? {
                            continue;
                        }
                        selected.value = Some(generated.value);
                    }
                    action_attempt += 1;
                    let action_ordinal = action_attempt;
                    let mut action_precondition = match (
                        preparation.precondition(&snapshot, &selected),
                        generated_fill,
                    ) {
                        (None, Some(fill)) => Some(ActionPrecondition::GeneratedFill(fill)),
                        (condition, None) => condition,
                        (Some(_), Some(_)) => {
                            return reject("target semantics changed after snapshot");
                        }
                    };
                    if strict
                        && requires_model_choice(&snapshot, &selected)
                        && source != DecisionSource::Model
                    {
                        return reject("invalid_choice");
                    }
                    if source == DecisionSource::Group {
                        if action_precondition.is_some()
                            || !matches!(selected.operation.as_str(), "fill" | "select" | "click")
                        {
                            return reject("target semantics changed after snapshot");
                        }
                        action_precondition = Some(batches.condition()?);
                    } else if strict && matches!(selected.operation.as_str(), "submit" | "enter") {
                        action_precondition = Some(page.strict_submission(
                            &selected.target,
                            selected.operation == "enter",
                            action_precondition,
                            &|| alive(deadline),
                        )?);
                    }
                    let mut action_trace = None;
                    if let Some(evidence) =
                        preparation.evidence(action_ordinal, snapshot_sequence, &selected)
                    {
                        outcome.evidence.push(evidence);
                        action_trace = Some(ActionTrace::new(action_ordinal, snapshot_sequence));
                    }
                    active_action_ordinal.set(Some(action_ordinal));
                    last_dispatch.set(RecoveryDispatch::NotDispatched);
                    let mut proof = RecoveryProof::for_action(snapshot_sequence, &selected);
                    proof.driver.input_phase = "before_input";
                    proof.driver.input_completion = "not_dispatched";
                    active_recovery_proof.set(Some(proof));
                    let mut scope = proposal(&snapshot, &selected)?;
                    if source == DecisionSource::Group && scope["classification"] != "ordinary" {
                        return reject("target semantics changed after snapshot");
                    }
                    scope["action_ordinal"] = json!(action_ordinal);
                    private_text(&scope, &blocked)?;
                    #[cfg(test)]
                    let revalidating = Cell::new(false);
                    let check_action_permit = |expires: Option<Instant>| -> BrowserResult<()> {
                        alive(budget.deadline)?;
                        if expires.is_some_and(|expires| {
                            #[cfg(test)]
                            let now = control.action_permit_now(revalidating.get());
                            #[cfg(not(test))]
                            let now = Instant::now();
                            now >= expires
                        }) {
                            return reject("admission_expired");
                        }
                        Ok(())
                    };
                    let mut prepared_expires = None;
                    let prepared: BrowserResult<Option<Instant>> = (|| {
                        let approval = if scope["classification"] == "unresolved" {
                            page.capture_action_approval_with_precondition(
                                &selected.operation,
                                &selected.target,
                                selected.value.as_deref(),
                                action_precondition.as_ref(),
                                &|| alive(budget.deadline),
                            )?
                        } else {
                            None
                        };
                        if mode == "isolated" && approval.is_some() {
                            scope["action_confirmation_eligible"] = json!(true);
                        }
                        alive(budget.deadline)?;
                        let admission = control.approve_step(scope.clone());
                        proof.admitted(control, scope["classification"] == "ordinary");
                        active_recovery_proof.set(Some(proof));
                        if let Some(trace) = &mut action_trace {
                            trace.admitted(control);
                            trace.record(
                                &mut outcome.evidence,
                                "proposal",
                                if admission.is_ok() {
                                    "admitted"
                                } else {
                                    "rejected"
                                },
                            );
                        }
                        let expires = admission?;
                        prepared_expires = expires;
                        let guard = || check_action_permit(expires);
                        guard()?;
                        if let Some(approval) = &approval {
                            if let Some(trace) = &action_trace {
                                trace.record(&mut outcome.evidence, "revalidation", "started");
                            }
                            #[cfg(test)]
                            revalidating.set(true);
                            let revalidated = page.revalidate_action_approval(
                                approval,
                                action_precondition.as_ref(),
                                &guard,
                            );
                            #[cfg(test)]
                            revalidating.set(false);
                            if let Some(trace) = &action_trace {
                                trace.record(
                                    &mut outcome.evidence,
                                    "revalidation",
                                    if revalidated.is_ok() {
                                        "passed"
                                    } else {
                                        "rejected"
                                    },
                                );
                            }
                            revalidated?;
                        } else if let Some(trace) = &action_trace {
                            trace.record(
                                &mut outcome.evidence,
                                "revalidation",
                                "live_guard_required",
                            );
                        }
                        Ok(expires)
                    })();
                    let action_expires = match prepared {
                        Ok(expires) => expires,
                        Err(error) => {
                            proof.note_error(error.as_ref());
                            active_recovery_proof.set(Some(proof));
                            if let Some(trace) = &action_trace {
                                trace.record(
                                    &mut outcome.evidence,
                                    "preparation",
                                    "not_dispatched",
                                );
                            }
                            outcome.recovery = Some(ActionRecovery {
                                action_ordinal: Some(action_ordinal),
                                dispatch: RecoveryDispatch::NotDispatched,
                                reconciliation: RecoveryReconciliation::NotAttempted,
                                continuation_available: false,
                                next_action: RecoveryNextAction::Stop,
                                proof: Some(proof),
                            });
                            if mode == "isolated"
                                && reobserve_available
                                && recoverable_undispatched_target(error.as_ref())
                                && batches.abandon_before_input()
                            {
                                check_action_permit(prepared_expires)?;
                                outcome.note_browser_error(error.as_ref());
                                outcome
                                    .evidence
                                    .push("recovery:observe_and_repropose".to_owned());
                                reobserve_available = false;
                                active_action_ordinal.set(None);
                                continue;
                            }
                            return Err(error);
                        }
                    };
                    let action_guard = || check_action_permit(action_expires);
                    action_guard()?;
                    if let Some(condition) = &mut action_precondition {
                        condition.set_submit_expiry(action_expires);
                    }
                    let mut settlement_route = None;
                    let mut exact_route_click = false;
                    let mut pending_link = None;
                    if !matches!(selected.operation.as_str(), "wait" | "scroll") {
                        let choice = snapshot["choices"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|choice| choice["id"] == selected.target);
                        let query_allowed =
                            matches!(selected.operation.as_str(), "submit" | "enter")
                                && choice
                                    .and_then(|choice| choice["effect"]["destination"][1].as_str())
                                    .is_some_and(|method| method.eq_ignore_ascii_case("get"));
                        approved_destination = (
                            validate_url(
                                scope["destination_url"]
                                    .as_str()
                                    .ok_or("invalid_destination")?,
                            )?,
                            query_allowed,
                        );
                        let destination = approved_destination.0.as_str();
                        let ordinary_link = selected.operation == "click"
                            && scope["classification"] == "ordinary"
                            && approved_destination.0 != previous_url
                            && choice.is_some_and(|choice| {
                                choice["tag"] == "A" && choice["effect"]["href"] == destination
                            });
                        exact_route_click = ordinary_link
                            && requested.iter().any(|check| {
                                check["kind"] == "route" && check["expected"] == destination
                            });
                        if exact_route_click && !route_only {
                            pending_link = page.observation_context().map(|(world, loader)| {
                                (world, loader.to_owned(), destination.to_owned())
                            });
                        }
                        if mode == "isolated"
                            && can_verify_large_destination
                            && exact_route_click
                            && requested
                                .iter()
                                .all(|check| check["expected"] == destination)
                        {
                            settlement_route = Some(LinkWait::Checked(destination));
                        } else if simple && action_expires.is_none() && ordinary_link {
                            // Watch the link for settlement only. The model still
                            // needs a fresh observation and must decide to finish.
                            settlement_route = Some(LinkWait::Navigation(destination));
                        }
                    }
                    #[cfg(test)]
                    if let Some(traffic) = batch_execution::AFTER_ADMISSION_TRAFFIC.take() {
                        page.inject_batch_prefix_change(traffic)?;
                    }
                    budget.steps += 1;
                    unobserved_input = !matches!(selected.operation.as_str(), "wait" | "scroll");
                    if let Some(trace) = &action_trace {
                        trace.record(&mut outcome.evidence, "dispatch", "started");
                    }
                    if let Err(error) = page.act_guarded_with_precondition(
                        &selected.operation,
                        &selected.target,
                        selected.value.as_deref(),
                        settlement_route,
                        action_precondition.as_ref(),
                        &action_guard,
                    ) {
                        proof.driver = page.recovery_evidence();
                        proof.note_error(error.as_ref());
                        active_recovery_proof.set(Some(proof));
                        // The browser marks input before focus. Independent
                        // network activity alone is not a dispatched step.
                        let possible_effect = page.input_started();
                        let dispatch = if page.input_phase() == "completed" {
                            RecoveryDispatch::Completed
                        } else if possible_effect {
                            RecoveryDispatch::MayHaveBeenDispatched
                        } else {
                            RecoveryDispatch::NotDispatched
                        };
                        last_dispatch.set(dispatch);
                        // Reobserve a stale scroll target only before input.
                        // Never replay a wheel event or an uncertain dispatch.
                        if selected.operation == "wait"
                            || selected.operation == "scroll" && page.input_started()
                        {
                            return Err(error);
                        }
                        if let Some(trace) = &action_trace {
                            if dispatch == RecoveryDispatch::NotDispatched
                                && recoverable_undispatched_target(error.as_ref())
                            {
                                trace.record(&mut outcome.evidence, "revalidation", "stale");
                            }
                            trace.record(
                                &mut outcome.evidence,
                                "dispatch",
                                match dispatch {
                                    RecoveryDispatch::NotDispatched => "not_dispatched",
                                    RecoveryDispatch::MayHaveBeenDispatched => "outcome_unknown",
                                    RecoveryDispatch::Completed => "completed_with_error",
                                },
                            );
                        }
                        if possible_effect {
                            preparation.dispatched(
                                &snapshot,
                                &selected,
                                dispatch == RecoveryDispatch::Completed,
                            );
                            progress.start_browser_step(&selected)?;
                        } else {
                            budget.steps -= 1;
                            unobserved_input = false;
                        }
                        outcome.note_browser_error(error.as_ref());
                        outcome
                            .evidence
                            .push(format!("browser:input_phase={}", page.input_phase()));
                        outcome.evidence.push(
                            if possible_effect {
                                "browser:input_may_have_been_dispatched"
                            } else {
                                "browser:input_not_dispatched"
                            }
                            .to_owned(),
                        );
                        outcome.recovery = Some(ActionRecovery {
                            action_ordinal: Some(action_ordinal),
                            dispatch,
                            reconciliation: RecoveryReconciliation::Unsupported,
                            continuation_available: false,
                            next_action: RecoveryNextAction::InspectResult,
                            proof: Some(proof),
                        });
                        if !possible_effect {
                            if mode == "isolated"
                                && reobserve_available
                                && recoverable_undispatched_target(error.as_ref())
                            {
                                action_guard()?;
                                if !batches.abandon_before_input() {
                                    // The next attempt never dispatched, but its
                                    // guard can also signal activity after a
                                    // confirmed edit. Preserve this attempt's proof.
                                    batches.check_prefix_activity(page)?;
                                    finish(&mut outcome, true, false);
                                    return Ok(());
                                }
                                outcome
                                    .evidence
                                    .push("recovery:observe_and_repropose".to_owned());
                                reobserve_available = false;
                                active_action_ordinal.set(None);
                                continue;
                            }
                            return Err(error);
                        }
                        if dispatch == RecoveryDispatch::Completed
                            && let Some(LinkWait::Checked(expected)) = settlement_route
                            && page.can_reconcile_completed_route(error.as_ref())
                        {
                            outcome
                                .recovery
                                .as_mut()
                                .expect("action recovery")
                                .reconciliation = RecoveryReconciliation::Unresolved;
                            let reconciled = page.reconcile_completed_route(
                                error.as_ref(),
                                expected,
                                &action_guard,
                            );
                            proof.driver = page.recovery_evidence();
                            if let Err(error) = &reconciled {
                                proof.note_error(error.as_ref());
                            } else if proof.driver.effect_correlation != "exact_native_route" {
                                proof.note_error(error.as_ref());
                            }
                            active_recovery_proof.set(Some(proof));
                            outcome.recovery.as_mut().expect("action recovery").proof = Some(proof);
                            match reconciled {
                                Ok(RouteReconciliation::Confirmed) => {
                                    outcome
                                        .recovery
                                        .as_mut()
                                        .expect("action recovery")
                                        .reconciliation = RecoveryReconciliation::Confirmed;
                                    outcome
                                        .evidence
                                        .push("recovery:confirmed_exact_route".to_owned());
                                    history.push(selected.description.clone());
                                    awaiting_route = true;
                                    continue;
                                }
                                Ok(RouteReconciliation::Unconfirmed(prerequisite)) => {
                                    outcome.evidence.push(prerequisite.evidence());
                                }
                                Err(recovery_error) => {
                                    outcome.note_browser_error(recovery_error.as_ref());
                                }
                            }
                        }
                        return reject("action_outcome_unknown");
                    }
                    after_action = simple
                        && action_expires.is_none()
                        && scope["classification"] == "ordinary"
                        && (page.navigation_committed()
                            || page.saw_same_document_destination()
                            || matches!(selected.operation.as_str(), "scroll" | "wait"));
                    last_dispatch.set(RecoveryDispatch::Completed);
                    // A stale proposal can be retried only when no input was
                    // sent. Commit the original binding after dispatch succeeds.
                    if let Some(link) = pending_link {
                        activated_link = Some(link);
                    }
                    awaiting_route = exact_route_click || page.native_navigation();
                    proof.driver = page.recovery_evidence();
                    active_recovery_proof.set(Some(proof));
                    if let Some(trace) = action_trace {
                        trace.record(&mut outcome.evidence, "dispatch", "completed");
                        pending_trace = Some(trace);
                    }
                    preparation.dispatched(&snapshot, &selected, true);
                    progress.start_browser_step(&selected)?;
                    history.push(selected.description.clone());
                }
            };
            let timeout = deadline.saturating_duration_since(Instant::now());
            let guard = || alive(deadline);
            if mode == "existing_chrome" {
                run_existing_task_scenario_with_presentation(
                    url,
                    timeout,
                    &guard,
                    presentation,
                    run_page,
                )
            } else if mode == "isolated"
                && session.is_some()
                && request["require_confirmation"] != true
            {
                run_navigation_scenario(url, timeout, &guard, goal, simple, run_page)
            } else {
                run_task_scenario(url, timeout, &guard, run_page)
            }
        };
        counters = Some(budget);
        run
    })();
    if let Some(budget) = counters {
        outcome.usage = json!({"calls":budget.calls,"steps":budget.steps,"input_bytes":budget.input_bytes,"output_bytes":budget.output_bytes,"stored_bytes":outcome.artifacts.iter().map(|(_,b)|b.len()).sum::<usize>()});
    }
    match result {
        Ok(()) if outcome.functional == "verified" => outcome.terminal = "verified".to_owned(),
        Ok(()) => {}
        Err(error) => {
            if let Some(ordinal) = active_action_ordinal.get() {
                outcome
                    .evidence
                    .push(format!("browser:action_ordinal={ordinal}"));
                if outcome
                    .recovery
                    .is_none_or(|recovery| recovery.action_ordinal != Some(ordinal))
                {
                    outcome.recovery = Some(ActionRecovery {
                        action_ordinal: Some(ordinal),
                        dispatch: last_dispatch.get(),
                        reconciliation: RecoveryReconciliation::NotAttempted,
                        continuation_available: false,
                        next_action: RecoveryNextAction::InspectResult,
                        proof: active_recovery_proof.get().map(|mut proof| {
                            proof.note_error(error.as_ref());
                            proof
                        }),
                    });
                }
            }
            outcome.note_browser_error(error.as_ref());
            let text = error.to_string();
            let reason = match text.as_str() {
                "cancelled" => "cancelled",
                "budget_limit" | "provider_input_budget_exhausted" => "budget_limit",
                "privacy_blocked" => "privacy_blocked",
                "consequential_action_blocked" => "consequential_action_blocked",
                "unresolved_action_scope" => "unresolved_action_scope",
                "unsupported_operation" => "unsupported_operation",
                "observation_limit" => "observation_limit",
                "document_changed" => "document_changed",
                "unsupported_mode" => "unsupported_mode",
                "unsupported_origin" => "unsupported_origin",
                "visual_unsupported" => "visual_unsupported",
                "invalid_request" => "invalid_request",
                "invalid_destination" => "invalid_destination",
                "devtools_port_unreadable" => "devtools_port_unreadable",
                "devtools_port_malformed" => "devtools_port_malformed",
                "endpoint_rejected" => "endpoint_rejected",
                "existing_chrome_unsupported" => "existing_chrome_unsupported",
                "existing_chrome_background_unsupported" => {
                    "existing_chrome_background_unsupported"
                }
                "declined" => "declined",
                "admission_declined" => "admission_declined",
                "admission_expired" => "admission_expired",
                "no_supported_human_grant_channel" => "no_supported_human_grant_channel",
                "action_outcome_unknown" => "action_outcome_unknown",
                "output_limit" | "provider_output_budget_exhausted" => "output_limit",
                "task_scope_expansion_required" => "task_scope_expansion_required",
                "storage_limit" => "storage_limit",
                _ => "execution_failed",
            };
            let cleanup_unknown = text == "cleanup_unknown"
                || text.contains("cleanup failed")
                || text.contains("process group is still present");
            let blocked = matches!(
                reason,
                "task_scope_expansion_required"
                    | "declined"
                    | "admission_declined"
                    | "admission_expired"
                    | "no_supported_human_grant_channel"
                    | "unsupported_mode"
                    | "unsupported_origin"
                    | "privacy_blocked"
                    | "consequential_action_blocked"
                    | "unresolved_action_scope"
                    | "unsupported_operation"
                    | "invalid_destination"
                    | "devtools_port_unreadable"
                    | "devtools_port_malformed"
                    | "endpoint_rejected"
                    | "existing_chrome_unsupported"
                    | "existing_chrome_background_unsupported"
            );
            outcome.terminal =
                if cleanup_unknown || unobserved_input || reason == "action_outcome_unknown" {
                    "outcome_unknown"
                } else if blocked {
                    "blocked"
                } else if reason == "cancelled" {
                    "cancelled"
                } else if ["budget_limit", "output_limit", "storage_limit"].contains(&reason) {
                    "limit_exceeded"
                } else {
                    "failed"
                }
                .to_owned();
            if !blocked {
                outcome.functional = "failed".to_owned();
            }
            outcome.artifacts.clear();
            outcome.reason = Some(
                if cleanup_unknown {
                    "cleanup_unknown"
                } else if unobserved_input {
                    "action_outcome_unknown"
                } else {
                    reason
                }
                .to_owned(),
            );
            if matches!(
                outcome.reason.as_deref(),
                Some("budget_limit" | "output_limit")
            ) {
                let limit = match text.as_str() {
                    "provider_input_budget_exhausted" => "input_bytes",
                    "output_limit" | "provider_output_budget_exhausted" => "output_bytes",
                    _ => exhausted.get(),
                };
                outcome.evidence.extend(progress.evidence(limit));
            }
        }
    }
    if matches!(
        outcome.terminal.as_str(),
        "verified" | "completed_unverified"
    ) && let Some(recovery) = &mut outcome.recovery
    {
        recovery.next_action = RecoveryNextAction::InspectResult;
    }
    for record in [
        batches.evidence(),
        batches.stop_evidence(&outcome.terminal, outcome.reason.as_deref()),
    ]
    .into_iter()
    .flatten()
    {
        if !request["privacy"]["blocked_literals"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|literal| record.contains(literal))
            })
        {
            outcome.evidence.push(record);
        }
    }
    if progress.omitted_invalid_submits > 0 {
        outcome.evidence.push(format!(
            "guard:repeated_invalid_submit={}",
            progress.omitted_invalid_submits
        ));
    }
    outcome.timings = json!({"total":started.elapsed().as_secs_f64()});
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_prevents_send_before_browser_service_returns() -> BrowserResult<()> {
        let (release, pending) = std::sync::mpsc::channel();
        let (sent, observed) = std::sync::mpsc::channel();
        let cancelled = AtomicBool::new(false);
        let mut calls = 0;
        let timeout = Duration::from_secs(3);
        let flag = &cancelled;
        let count = &mut calls;
        let (permit, network) = decision_with_service(
            true,
            move |stopped| {
                pending.recv_timeout(timeout).unwrap();
                assert!(!stopped.load(Ordering::Acquire));
                let permit = begin_decision(stopped, Some(flag), Instant::now() + timeout, count);
                sent.send(()).unwrap();
                permit
            },
            |_| {
                cancelled.store(true, Ordering::Release);
                release.send(())?;
                observed.recv_timeout(timeout)?;
                reject("cancelled")
            },
        )?;
        assert_eq!(network.unwrap_err().to_string(), "cancelled");
        assert_eq!(permit, None);
        assert_eq!(calls, 0);
        Ok(())
    }

    #[test]
    fn decision_service_stops_unsent_work_and_joins_started_work() -> BrowserResult<()> {
        for started in [false, true] {
            let (signal, ready) = std::sync::mpsc::channel();
            let mut calls = 0;
            let (answer, network) = decision_with_service(
                true,
                |stopped| {
                    let deadline = Instant::now() + Duration::from_secs(3);
                    if started {
                        assert!(begin_decision(stopped, None, deadline, &mut calls).is_some());
                    }
                    signal.send(()).unwrap();
                    while !stopped.load(Ordering::Acquire) {
                        assert!(Instant::now() < deadline);
                        std::thread::yield_now();
                    }
                    if !started {
                        assert!(begin_decision(stopped, None, deadline, &mut calls).is_none());
                    }
                    started.then_some("response")
                },
                |done| {
                    ready.recv_timeout(Duration::from_secs(3))?;
                    assert!(!done());
                    reject("cancelled")
                },
            )?;
            assert_eq!(network.unwrap_err().to_string(), "cancelled");
            assert_eq!(answer, started.then_some("response"));
            assert_eq!(calls, u64::from(started));
        }
        Ok(())
    }

    #[test]
    fn t15_trace_accepts_only_safe_correlation() {
        struct TraceControl(&'static str);
        impl RunControl for TraceControl {
            fn cancelled(&self) -> bool {
                false
            }
            fn approve(&self, _: Value) -> Result<(), &'static str> {
                Ok(())
            }
            fn proposal_correlation(&self) -> Option<String> {
                Some(self.0.to_owned())
            }
        }
        let mut trace = ActionTrace::new(4, 2);
        trace.admitted(&TraceControl("private field text"));
        assert_eq!(trace.proposal, "local-4");
        let safe = "a".repeat(64);
        let mut evidence = Vec::new();
        trace.proposal = safe.clone();
        trace.record(&mut evidence, "proposal", "admitted");
        trace.record(&mut evidence, "revalidation", "passed");
        trace.record(&mut evidence, "dispatch", "completed");
        trace.snapshot = 3;
        trace.record(&mut evidence, "observation", "received");
        assert!(
            evidence
                .iter()
                .all(|line| line.contains("decision=4") && line.contains(&safe))
        );
        assert!(evidence[0].contains("snapshot=2"));
        assert!(evidence[3].contains("snapshot=3"));
        assert!(
            !evidence
                .iter()
                .any(|line| line.contains("private field text"))
        );
    }
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Control {
        cancelled: bool,
        calls: AtomicUsize,
    }
    impl RunControl for Control {
        fn cancelled(&self) -> bool {
            self.cancelled
        }
        fn approve(&self, _: Value) -> Result<(), &'static str> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err("declined")
        }
    }
    fn request() -> Value {
        json!({"goal":"Increment counter","start_url":"http://127.0.0.1:1/","mode":"isolated","checks":[],"values":{},"privacy":{},"limits":{}})
    }
    #[test]
    fn find_checks_raw_and_collapsed_terms_before_admission() {
        let c = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let mut req = request();
        req["find"] = json!("cost  of shipping | total");
        for literal in ["cost  of", "cost of"] {
            req["privacy"]["blocked_literals"] = json!([literal]);
            let result = execute(&req, Provider::Fixture, &c);
            assert_eq!(result.reason.as_deref(), Some("privacy_blocked"));
            assert_eq!(result.usage["calls"], 0);
        }
        req["find"] = json!("| shipping");
        assert_eq!(
            execute(&req, Provider::Fixture, &c).reason.as_deref(),
            Some("invalid_request")
        );
        assert_eq!(c.calls.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn cancellation_prevents_approval_and_browser() {
        let c = Control {
            cancelled: true,
            calls: AtomicUsize::new(0),
        };
        assert_eq!(
            execute(&request(), Provider::Fixture, &c).terminal,
            "cancelled"
        );
        assert_eq!(c.calls.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn declined_scope_prevents_browser() {
        let c = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let outcome = execute(&request(), Provider::Fixture, &c);
        assert_eq!(outcome.reason.as_deref(), Some("declined"));
        assert!(
            !outcome
                .evidence
                .iter()
                .any(|entry| entry.starts_with("browser:action_ordinal="))
        );
        assert_eq!(c.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn network_guard_evidence_preserves_command_through_cleanup_without_raw_details() {
        use crate::browser::{OwnedChromeCleanupError, OwnedChromeCleanupFailure};

        let control = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let mut outcome = execute(&request(), Provider::Fixture, &control);
        outcome.evidence.clear();
        for command in ["Fetch.continueRequest", "Fetch.failRequest"] {
            let error = OwnedChromeCleanupFailure {
                during_run: Some(Box::new(NetworkGuardCommandError {
                    command,
                    code: "invalid_interception_id",
                    request: crate::browser::NetworkGuardRequest::from_paused(
                        &json!({"params":{"resourceType":"Fetch", "request":{"method":"GET"}}}),
                        command == "Fetch.continueRequest",
                    ),
                })),
                cleanup: OwnedChromeCleanupError::ProfileRemoveFailed,
            };
            outcome.note_browser_error(&error);
        }
        assert_eq!(
            outcome.evidence,
            vec![
                "browser:stage=cleanup_profile code=remove_failed",
                "browser:network_guard command=Fetch.continueRequest code=invalid_interception_id",
                "browser:network_guard_request command=Fetch.continueRequest code=invalid_interception_id phase=request resource=fetch method=GET decision=allow redirected=false network_cancellation_observed=false",
                "browser:stage=cleanup_profile code=remove_failed",
                "browser:network_guard command=Fetch.failRequest code=invalid_interception_id",
                "browser:network_guard_request command=Fetch.failRequest code=invalid_interception_id phase=request resource=fetch method=GET decision=block redirected=false network_cancellation_observed=false",
            ]
        );
    }

    #[test]
    fn network_guard_request_evidence_excludes_raw_request_context() {
        let control = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let mut outcome = execute(&request(), Provider::Fixture, &control);
        outcome.evidence.clear();
        let error = NetworkGuardCommandError {
            command: "Fetch.continueRequest",
            code: "invalid_interception_id",
            request: crate::browser::NetworkGuardRequest::from_paused(
                &json!({"params":{
                    "requestId":"private-request", "networkId":"private-network",
                    "resourceType":"private-resource", "responseErrorReason":"private-error",
                    "redirectedRequestId":"private-redirect",
                    "request":{"url":"https://private.test/private-path?token=private-query",
                        "method":"private-method", "headers":{"Authorization":"private-credential"}}
                }}),
                false,
            ),
        };
        outcome.note_browser_error(&error);
        assert_eq!(
            outcome.evidence,
            [
                "browser:network_guard command=Fetch.continueRequest code=invalid_interception_id",
                "browser:network_guard_request command=Fetch.continueRequest code=invalid_interception_id phase=response_error resource=other method=other decision=block redirected=true network_cancellation_observed=false",
            ]
        );
        assert!(!outcome.evidence.join("\n").contains("private"));
    }

    #[test]
    fn undispatched_recovery_excludes_cancellation_expiry_and_network_failures() {
        for reason in [
            "document changed before input",
            "target was not offered in the snapshot",
            "target became stale, obscured or offscreen",
            "target semantics changed after snapshot",
        ] {
            let error: Box<dyn std::error::Error + Send + Sync> = reason.into();
            assert!(recoverable_undispatched_target(error.as_ref()));
        }
        for reason in [
            "cancelled",
            "admission_expired",
            "budget_limit",
            "target changed after hover",
            "network guard command failed",
            "CDP command timed out: Input.dispatchMouseEvent",
        ] {
            let error: Box<dyn std::error::Error + Send + Sync> = reason.into();
            assert!(!recoverable_undispatched_target(error.as_ref()));
        }
        assert!(!recoverable_undispatched_target(
            &NetworkGuardCommandError {
                command: "Fetch.continueRequest",
                code: "invalid_interception_id",
                request: crate::browser::NetworkGuardRequest::from_paused(&Value::Null, true),
            }
        ));
    }

    #[test]
    fn action_recovery_uses_fixed_fields_without_page_content() {
        let recovery = ActionRecovery {
            action_ordinal: Some(2),
            dispatch: RecoveryDispatch::MayHaveBeenDispatched,
            reconciliation: RecoveryReconciliation::Unsupported,
            continuation_available: false,
            next_action: RecoveryNextAction::InspectResult,
            proof: None,
        };
        assert_eq!(
            recovery.to_value(),
            json!({
                "version":1,"action_ordinal":2,"dispatch":"may_have_been_dispatched",
                "reconciliation":"unsupported","continuation_available":false,
                "next_action":"inspect_result"
            })
        );
    }

    #[test]
    fn recovery_proof_binds_each_action_and_keeps_missing_observations_unknown() {
        struct Correlation(Option<String>);
        impl RunControl for Correlation {
            fn cancelled(&self) -> bool {
                false
            }
            fn approve(&self, _: Value) -> Result<(), &'static str> {
                Ok(())
            }
            fn proposal_correlation(&self) -> Option<String> {
                self.0.clone()
            }
        }
        let action = Action {
            operation: "click".to_owned(),
            target: "private-target-canary".to_owned(),
            value: Some("private-value-canary".to_owned()),
            description: "private-description-canary".to_owned(),
            preparation_label: None,
        };
        let mut proof = RecoveryProof::for_action(3, &action);
        assert_eq!(proof.to_value()["proposal_binding"], "unknown");
        proof.admitted(&Correlation(Some("a".repeat(64))), false);
        let approved = proof.to_value();
        assert_eq!(approved["snapshot"], 3);
        assert_eq!(approved["proposal_binding"], "sha256");
        assert_eq!(approved["proposal_correlation"], "a".repeat(64));
        assert_eq!(approved["target_fingerprint"].as_str().unwrap().len(), 64);
        assert_eq!(approved["input_completion"], "unknown");
        assert_eq!(approved["released_controls"], "unknown");
        assert_eq!(approved["cdp"], "unknown");
        assert_eq!(approved["origin_guard"], "unknown");
        assert_eq!(approved["effect_correlation"], "unknown");
        for canary in [
            "private-target-canary",
            "private-value-canary",
            "private-description-canary",
        ] {
            assert!(!approved.to_string().contains(canary));
        }
        let mut next = RecoveryProof::for_action(4, &action);
        next.admitted(&Correlation(None), false);
        assert_eq!(next.to_value()["proposal_binding"], "unknown");
        assert!(next.to_value()["proposal_correlation"].is_null());
        next.admitted(&Correlation(Some("private-digest-canary".to_owned())), true);
        assert_eq!(next.to_value()["proposal_binding"], "not_applicable");
        assert!(next.to_value()["proposal_correlation"].is_null());
    }
    #[test]
    fn omitted_request_defaults_are_applied_before_admission() {
        let c = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let result = execute(
            &json!({"goal":" Read a page ","start_url":"https://example.org/"}),
            Provider::Fixture,
            &c,
        );
        assert_eq!(result.reason.as_deref(), Some("declined"));
        assert_eq!(c.calls.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn unsupported_attachment_and_privacy_fail_before_approval() {
        let c = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let mut r = request();
        r["mode"] = json!("unsupported");
        assert_eq!(
            execute(&r, Provider::Fixture, &c).reason.as_deref(),
            Some("unsupported_mode")
        );
        r["mode"] = json!("isolated");
        r["start_url"] = json!("https://example.org/checkout");
        assert_eq!(
            execute(&r, Provider::Fixture, &c).reason.as_deref(),
            Some("consequential_action_blocked")
        );
        r["start_url"] = request()["start_url"].clone();
        r["privacy"] = json!({"blocked_literals":["Increment"]});
        assert_eq!(
            execute(&r, Provider::Fixture, &c).reason.as_deref(),
            Some("privacy_blocked")
        );
        assert_eq!(c.calls.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn blocked_literals_match_unescaped_strings_and_keys() {
        let blocked = vec!["a\"b".to_owned()];
        assert!(private_text(&json!({"text":"a\"b"}), &blocked).is_err());
        assert!(private_text(&json!({"a\"b":"value"}), &blocked).is_err());
        assert!(private_text(&json!(["ordinary"]), &blocked).is_ok());
    }

    fn progress_snapshot() -> Value {
        json!({"url":"https://example.test/private-route","text":"private page text",
               "choices":[{"id":"e1","current":"private value"}], "textTruncated":false,
               "depthTruncated":false, "oversized":false, "scroll":{"x":0,"y":0}})
    }

    fn progress_action(operation: &str, target: &str, value: Option<&str>) -> Action {
        Action {
            operation: operation.into(),
            target: target.into(),
            value: value.map(str::to_owned),
            preparation_label: None,
            description: "private description".into(),
        }
    }

    #[test]
    fn budget_progress_counts_only_reobserved_unchanged_actions_and_exports_only_totals() {
        let mut progress = BudgetProgress::default();
        let page = progress_snapshot();
        assert_eq!(progress.evidence("steps").len(), 3);
        progress.observe(&page, Some((1, "first-loader"))).unwrap();
        for step in [
            progress_action("wait", "", None),
            progress_action("scroll", "", Some("down")),
            progress_action("wait", "", None),
            progress_action("scroll", "", Some("up")),
            progress_action("scroll", "", Some("down")),
            progress_action("select", "e1", Some("private option")),
            progress_action("select", "e2", Some("private option")),
            progress_action("select", "e1", Some("different option")),
            progress_action("select", "e1", Some("private option")),
        ] {
            progress.start_browser_step(&step).unwrap();
            progress.observe(&page, Some((1, "first-loader"))).unwrap();
        }
        for (operation, dispatches) in [("submit", 2), ("enter", 3), ("click", 4), ("fill", 5)] {
            let step = progress_action(
                operation,
                "private target",
                (operation == "fill").then_some("private value"),
            );
            for _ in 0..dispatches {
                progress.start_browser_step(&step).unwrap();
                progress.observe(&page, Some((1, "first-loader"))).unwrap();
            }
        }
        // An input with no post-action observation counts toward steps only.
        progress
            .start_browser_step(&progress_action("click", "e1", None))
            .unwrap();
        progress.more_controls += 2;
        assert_eq!(
            progress.evidence("steps+provider_calls"),
            [
                "budget:exhausted=steps+provider_calls",
                "budget:steps wait=2 scroll=3 more_controls=2 browser_input=19",
                "budget:progress unchanged=23 repeated_wait=1 repeated_scroll=1 repeated_browser_input=11 longest_unchanged=23",
                "budget:repeated_input submit=1 enter=2 click=3 fill=4 select=1",
            ]
        );
    }

    fn invalid_form_snapshot() -> Value {
        let mut page = progress_snapshot();
        page["choices"] = json!([
            {"id":"s","operation":"click","tag":"BUTTON","inputType":"submit","label":"Apply",
             "formOwner":1,"validatingSubmit":true,"effect":{"destination":[]}},
            {"id":"another","operation":"click","tag":"BUTTON","inputType":"submit","label":"Apply",
             "formOwner":1,"validatingSubmit":true,"effect":{"destination":[]}},
            {"id":"plain","operation":"click","tag":"BUTTON","inputType":"button","label":"Other",
             "formOwner":1},
            {"id":"field","operation":"select","label":"Seat","tag":"SELECT","current":"",
             "formOwner":1,"nativeInvalid":true,"options":[{"value":"","label":"Pick"},{"value":"window","label":"Window","disabled":false}]}
        ]);
        page
    }

    fn form_menu(progress: &mut BudgetProgress, snapshot: &Value) -> Vec<Action> {
        let mut menu = actions(snapshot, &json!({}), true).unwrap();
        progress
            .omit_repeated_invalid_submits(snapshot, &mut menu)
            .unwrap();
        menu
    }

    #[test]
    fn validating_submit_offers_one_supplied_fill_on_its_own_form() {
        let mut page = progress_snapshot();
        page["choices"] = json!([
            {"id":"first","operation":"fill","tag":"INPUT","formOwner":1,"label":"First",
             "current":"","missingRequiredValue":true,"effect":{"destination":[]}},
            {"id":"second","operation":"fill","tag":"INPUT","formOwner":1,"label":"Second",
             "aliases":["second-code"],"current":"","missingRequiredValue":true,"effect":{"destination":[]}},
            {"id":"save","operation":"click","tag":"BUTTON","inputType":"submit","label":"Save",
             "formOwner":1,"validatingSubmit":true,"effect":{"destination":[]}},
            {"id":"preview","operation":"click","tag":"BUTTON","inputType":"submit","label":"Preview",
             "formOwner":1,"effect":{"destination":[]}},
            {"id":"other","operation":"click","tag":"BUTTON","inputType":"submit","label":"Save",
             "formOwner":2,"validatingSubmit":true,"effect":{"destination":[]}}
        ]);
        let supplied = json!({"First":"alpha", "second-code":"bravo"});
        let menu = |page: &Value, values: &Value| actions(page, values, true).unwrap();
        let has = |menu: &[Action], target: &str| menu.iter().any(|a| a.target == target);
        let first = menu(&page, &supplied);
        for target in ["first", "second", "preview", "other"] {
            assert!(has(&first, target));
        }
        assert!(!has(&first, "save"));
        let prepared = &first[2];
        assert_eq!(prepared.operation, "fill");
        assert_eq!(prepared.target, "first");
        assert_eq!(prepared.value.as_deref(), Some("alpha"));
        let labels = decision_labels(
            &first,
            page["choices"].as_array().unwrap(),
            supplied.as_object().unwrap(),
            false,
        );
        assert_eq!(
            labels[2],
            r#"Prepare "Save" — fill "First" with its supplied value (this step fills one field)"#
        );
        assert!(private_text(&json!(labels), &["this step".into()]).is_err());
        assert_eq!(
            base_labels(&first, false)[2],
            r#"Fill "First" with its provided value"#
        );
        let granted = proposal(&page, prepared).unwrap();
        assert_eq!(granted["operation"], "fill");
        assert_eq!(granted["target"], "first");
        assert_eq!(
            granted["semantic_fingerprint"],
            proposal(&page, &first[0]).unwrap()["semantic_fingerprint"]
        );
        assert!(
            first
                .iter()
                .all(|a| !a.description.contains("alpha") && !a.description.contains("bravo"))
        );
        assert!(has(&menu(&page, &json!({})), "save")); // Only generated fills are available.
        assert!(has(&menu(&page, &json!({"First":""})), "save"));
        page["choices"][0]["current"] = json!("alpha");
        page["choices"][0]["missingRequiredValue"] = json!(false);
        let next = menu(&page, &supplied);
        assert!(!has(&next, "save"));
        assert_eq!(
            next.iter()
                .find(|a| a.preparation_label.is_some())
                .unwrap()
                .target,
            "second"
        );
        page["choices"][1]["current"] = json!("bravo");
        page["choices"][1]["missingRequiredValue"] = json!(false);
        assert!(has(&menu(&page, &supplied), "save"));
        page["choices"][0]["current"] = json!("");
        page["choices"][0]["nativeInvalid"] = json!(true);
        assert!(has(&menu(&page, &supplied), "save")); // Another validity error, not valueMissing.
        page["choices"][0]["missingRequiredValue"] = json!(true);
        page["choices"][2]["effect"]["destination"] =
            json!(["https://another.test/search", "post", ""]);
        assert!(has(&menu(&page, &supplied), "save")); // The submit must retain its scope rejection.
        page["choices"][2]["effect"]["destination"] = json!([]);
        page["choices"][2]["label"] = json!("Delete account");
        assert!(has(&menu(&page, &supplied), "save"));
    }

    #[test]
    fn repeated_invalid_submit_leaves_repairs_other_buttons_and_wait_reachable() {
        let mut page = invalid_form_snapshot();
        let mut progress = BudgetProgress::default();
        progress.observe(&page, Some((1, "first-loader"))).unwrap();
        for _ in 0..2 {
            let menu = form_menu(&mut progress, &page);
            let submit = menu.iter().find(|a| a.target == "s").unwrap();
            progress.start_browser_step(submit).unwrap();
            progress.observe(&page, Some((1, "first-loader"))).unwrap();
        }
        let menu = form_menu(&mut progress, &page);
        assert_eq!(progress.omitted_invalid_submits, 1);
        assert!(!menu.iter().any(|a| a.target == "s"));
        assert!(menu.iter().any(|a| a.target == "another"));
        assert!(menu.iter().any(|a| a.target == "plain"));
        assert!(menu.iter().any(|a| a.operation == "wait"));
        let paged: Vec<_> = (0..menu.len())
            .flat_map(|offset| paginate_actions(menu.clone(), offset, 4))
            .collect();
        assert!(paged.iter().any(|a| a.operation == "more_controls"));
        assert!(
            paged
                .iter()
                .any(|a| a.target == "field" && a.value.as_deref() == Some("window"))
        );

        page["choices"][3]["current"] = json!("window");
        page["choices"][3]["nativeInvalid"] = json!(false);
        progress.observe(&page, Some((1, "first-loader"))).unwrap();
        assert!(
            form_menu(&mut progress, &page)
                .iter()
                .any(|a| a.target == "s")
        );
        assert_eq!(progress.omitted_invalid_submits, 1);
    }

    #[test]
    fn repeated_invalid_submit_requires_validation_and_concrete_repair_on_its_own_form() {
        for (pointer, value) in [
            ("/choices/0/validatingSubmit", json!(false)),
            ("/choices/3/nativeInvalid", json!(false)),
            ("/choices/3/formOwner", json!(2)),
            ("/choices/3/formOwner", Value::Null),
            ("/choices/3/options/1/disabled", json!(true)),
            ("/choices/3/operation", json!("fill")), // Only a generated value is on offer.
            ("/textTruncated", json!(true)),
        ] {
            let mut page = invalid_form_snapshot();
            *page.pointer_mut(pointer).unwrap() = value;
            let mut progress = BudgetProgress::default();
            progress.observe(&page, Some((1, "first-loader"))).unwrap();
            for _ in 0..2 {
                progress
                    .start_browser_step(&progress_action("submit", "s", None))
                    .unwrap();
                progress.observe(&page, Some((1, "first-loader"))).unwrap();
            }
            assert!(
                form_menu(&mut progress, &page)
                    .iter()
                    .any(|a| a.target == "s"),
                "{pointer}"
            );
            assert_eq!(progress.omitted_invalid_submits, 0, "{pointer}");
        }
    }

    fn idle_window() -> DecisionWindow {
        DecisionWindow {
            loading: false,
            remaining: 8,
        }
    }

    #[test]
    fn decision_labels_explain_failed_done_and_repeated_wait_without_removing_choices() {
        let page = invalid_form_snapshot();
        let choices = page["choices"].as_array().unwrap();
        let menu = actions(&page, &json!({}), false).unwrap();
        let label = |labels: &[String], op: &str| {
            labels[menu.iter().position(|a| a.operation == op).unwrap()].clone()
        };
        let ordinary = decision_labels(&menu, choices, &Default::default(), false);
        assert_eq!(
            label(&ordinary, "select"),
            r#"Select "Window" for "Seat"; selected "Pick""#
        );
        assert_eq!(label(&ordinary, "wait"), "Wait for a changing page");
        assert_eq!(
            label(&ordinary, "done"),
            "DONE — the requested goal is complete"
        );
        let mut guidance = decision_labels(&menu, choices, &Default::default(), true);
        let mut progress = BudgetProgress {
            unchanged_wait_streak: 2,
            ..Default::default()
        };
        progress
            .guide_wait(
                &json!({}),
                &menu,
                &mut guidance,
                idle_window(),
                choices,
                |_| Ok(true),
            )
            .unwrap();
        assert_eq!(guidance.len(), ordinary.len());
        assert_eq!(
            label(&guidance, "done"),
            "DONE — stop now even though the latest completion checks failed"
        );
        assert!(
            label(&guidance, "wait")
                .contains(r#"Field "Seat" is invalid; an offered select action"#)
        );
        assert_eq!(label(&guidance, "unable"), label(&ordinary, "unable"));
        let base = base_labels(&menu, true);
        assert_eq!(label(&base, "done"), "DONE");
        assert_eq!(label(&base, "wait"), label(&ordinary, "wait"));
        let blocked = ["two waits".to_owned()];
        assert!(private_text(&json!(guidance), &blocked).is_err());
        assert!(private_text(&json!(base), &blocked).is_ok());
        let mut valid = page.clone();
        valid["choices"][3]["nativeInvalid"] = json!(false);
        assert!(wait_repair(&menu, valid["choices"].as_array().unwrap()).is_none());
        let paged: Vec<_> = menu
            .iter()
            .filter(|a| a.operation != "select")
            .cloned()
            .collect();
        assert!(wait_repair(&paged, choices).is_none());

        // The viewport still shows an invalid field, but offscreen evidence changed.
        let mut changed = ordinary.clone();
        progress
            .guide_wait(
                &json!({"find":{"matches":[{"text":"new delivery price"}]}}),
                &menu,
                &mut changed,
                idle_window(),
                choices,
                |_| Ok(true),
            )
            .unwrap();
        assert_eq!(changed, ordinary);
        assert_eq!(progress.unchanged_wait_streak, 0);
    }

    #[test]
    fn conditional_guidance_requires_explicit_branches() {
        for goal in [
            "IF ready, choose A. Otherwise B.",
            "Если есть, выбери А, иначе Б.",
            "Choose X unless sold out, else Y",
        ] {
            assert!(conditional_goal(goal));
        }
        for goal in [
            "Choose the first plan",
            "Choose Gift, otherwise Cash",
            "If ready, proceed",
            "Choose if_available or else_default",
        ] {
            assert!(!conditional_goal(goal));
        }
    }

    #[test]
    fn radio_guidance_preserves_evidence_and_ignores_order() {
        let mut choices = vec![
            json!({"id":"a","inputType":"radio"}),
            json!({"id":"b","role":"radio"}),
        ];
        let menu = [
            progress_action("click", "a", None),
            progress_action("click", "b", None),
            progress_action("scroll", "", Some("down")),
        ];
        let base = json!({"find":{"matches":[{"text":"Arrival Saturday"}]}});
        let mut state = base.clone();
        guide_alternatives(&mut state, &choices, &menu[1..], |_| panic!()).unwrap();
        guide_alternatives(&mut state, &choices, &menu[..2], |_| panic!()).unwrap();
        guide_alternatives(&mut state, &choices, &menu, |_| Ok(false)).unwrap();
        assert_eq!(state, base);
        guide_alternatives(&mut state, &choices, &menu, |_| Ok(true)).unwrap();
        assert!(
            state["choice_guidance"]
                .as_str()
                .unwrap()
                .contains("missing details")
        );
        assert_eq!(state["find"], base["find"]);
        choices.reverse();
        let mut reversed = base;
        guide_alternatives(&mut reversed, &choices, &menu, |_| Ok(true)).unwrap();
        assert_eq!(state, reversed);
    }

    #[test]
    fn scroll_wait_reserves_a_decision_under_both_limits() {
        let mut budget = Budget {
            deadline: Instant::now() + Duration::from_secs(1),
            steps: 4,
            calls: 5,
            input_bytes: 0,
            output_bytes: 0,
            max_steps: 6,
            max_calls: 12,
            max_input: 4096,
            max_output: 4096,
            max_stored: 1,
        };
        assert_eq!(budget.decision_window(false).remaining, 2);
        budget.max_calls = 6;
        let last = budget.decision_window(false);
        assert_eq!(last.remaining, 1);
        let mut page = progress_snapshot();
        page["scroll"]["down"] = json!(true);
        let menu = actions(&page, &json!({}), false).unwrap();
        let mut progress = BudgetProgress::default();
        let context = Some((1, "doc"));
        progress.observe(&page, context).unwrap();
        for op in ["wait", "wait", "scroll", "wait", "wait"] {
            let action = menu.iter().find(|a| a.operation == op).unwrap();
            progress.start_browser_step(action).unwrap();
            if op == "scroll" {
                page["scroll"]["y"] = json!(500);
            }
            progress.observe(&page, context).unwrap();
        }
        let mut labels = base_labels(&menu, false);
        progress
            .guide_wait(&json!({}), &menu, &mut labels, last, &[], |_| Ok(true))
            .unwrap();
        assert!(labels.iter().any(|l| l == "Scroll down"));
        let wait = labels.iter().find(|l| l.starts_with("Wait")).unwrap();
        assert!(wait.contains("unchanged") && !wait.contains("scroll"));
    }

    #[test]
    fn scroll_wait_checks_direction_bounds_budget_and_document() {
        let mut progress = BudgetProgress::default();
        let mut page = progress_snapshot();
        let mut step = |direction: &str, y: i32, loader: &str, offer_up: bool, fits: bool| {
            if !direction.is_empty() {
                progress
                    .start_browser_step(&progress_action("scroll", "", Some(direction)))
                    .unwrap();
            }
            page["scroll"]["y"] = json!(y);
            progress.observe(&page, Some((1, loader))).unwrap();
            let mut menu = vec![
                progress_action("wait", "", None),
                progress_action("scroll", "", Some("down")),
            ];
            if offer_up {
                menu.push(progress_action("scroll", "", Some("up")));
            }
            let mut labels = base_labels(&menu, false);
            let base = labels.clone();
            progress
                .guide_wait(&json!({}), &menu, &mut labels, idle_window(), &[], |_| {
                    Ok(fits)
                })
                .unwrap();
            assert_eq!(labels[0], base[0]);
            labels.iter().position(|label| label.contains("continue"))
        };
        assert_eq!(step("", 500, "a", true, true), None);
        assert_eq!(step("up", 400, "a", true, true), Some(2));
        assert_eq!(step("up", 0, "a", false, true), None);
        assert_eq!(step("down", 0, "a", true, true), None);
        assert_eq!(step("down", 200, "a", true, false), None);
        assert_eq!(step("down", 400, "b", true, true), None);
        assert_eq!(step("reveal", 600, "b", true, true), None);
        assert_eq!(step("down", 500, "b", true, true), None);
        assert_eq!(step("down", 600, "b", true, true), Some(1));
    }

    #[test]
    fn scroll_wait_keeps_original_wait_first_and_resets_on_loading_or_new_results() {
        let mut page = progress_snapshot();
        page["scroll"]["down"] = json!(true);
        let mut menu = actions(&page, &json!({}), false).unwrap();
        let up = menu.len();
        menu.push(progress_action("scroll", "", Some("up")));
        let base = base_labels(&menu, false);
        let wait = menu.iter().position(|a| a.operation == "wait").unwrap();
        let down = menu.iter().position(|a| a.operation == "scroll").unwrap();
        let mut progress = BudgetProgress::default();
        let mut step = |action: Option<usize>, y, busy, state: &Value, allow_scroll| {
            if let Some(i) = action {
                progress.start_browser_step(&menu[i]).unwrap();
            }
            page["scroll"]["y"] = json!(y);
            progress.observe(&page, Some((1, "doc"))).unwrap();
            let mut labels = base.clone();
            progress
                .guide_wait(
                    state,
                    &menu,
                    &mut labels,
                    DecisionWindow {
                        loading: busy,
                        ..idle_window()
                    },
                    &[],
                    |proposed| Ok(allow_scroll || proposed[down] == base[down]),
                )
                .unwrap();
            labels
        };
        let empty = json!({});
        let hit = json!({"find":{"matches":[{"text":"new result"}]}});
        let w = Some(wait);
        let s = Some(down);
        assert_eq!(step(None, 0, false, &empty, true), base);
        assert_eq!(step(w, 0, false, &empty, true), base);
        let original = step(w, 0, false, &empty, true);
        assert_eq!(
            original[wait],
            "Wait again only for pending changes. Two waits left the observation unchanged. If details are missing, scroll. Otherwise use an appropriate control."
        );
        let moved = step(s, 100, false, &empty, true);
        assert_eq!(moved[wait], base[wait]);
        assert!(moved[down].starts_with("Scroll down") && moved[down].contains("continue"));
        assert!(!moved[down].contains("cycle"));
        assert!(moved[down].contains("continue now") && moved[down].contains("Two waits"));
        assert!(moved[down].contains("8 decisions"));
        assert_eq!(step(w, 100, false, &empty, true), moved);
        assert_eq!(step(w, 100, false, &empty, false), original);
        let cycle = step(s, 200, false, &empty, true);
        assert!(cycle[down].contains("cycle"));
        assert_eq!(cycle[wait], base[wait]);
        assert_eq!(step(w, 200, true, &empty, true), base);
        assert_eq!(step(w, 200, true, &empty, true), base);
        // Finishing a request can leave the viewport byte-for-byte unchanged.
        assert_eq!(step(w, 200, false, &empty, true), base);
        assert_eq!(step(w, 200, false, &empty, true), base);
        assert_eq!(step(w, 200, false, &empty, true), original);
        assert_eq!(step(s, 300, false, &empty, true), moved);
        assert_eq!(step(w, 300, false, &hit, true), base);
        assert_eq!(step(w, 300, false, &hit, true), base);
        assert!(step(w, 300, false, &hit, true)[wait].contains("find matches"));
        // A stable match can be a distractor. Leave relevance to the model.
        let matched = step(s, 400, false, &hit, true);
        assert!(matched[down].contains("continue now"));
        assert!(matched[down].contains("find matches"));
        assert!(!matched[down].contains("new result"));
        for y in [500, 600, 700] {
            let continued = step(s, y, false, &hit, true);
            assert!(continued[down].contains("continue now"));
            assert!(continued[down].contains("find matches"));
            assert!(!continued[down].contains("Two waits"));
        }
        assert_eq!(step(Some(up), 600, false, &hit, true), base);
        assert_eq!(step(s, 800, false, &empty, true), base);
        assert!(!step(s, 900, false, &empty, true)[down].contains("continue now"));
        step(w, 900, false, &empty, true);
        step(w, 900, false, &empty, true);
        assert!(step(s, 1000, false, &empty, true)[down].contains("continue now"));
        assert_eq!(step(s, 1100, true, &empty, true), base);
        assert_eq!(step(s, 1200, false, &empty, true), base);
        assert!(!step(s, 1300, false, &empty, true)[down].contains("continue now"));
    }

    #[test]
    fn wait_guidance_uses_only_stable_shown_evidence_and_offered_actions() {
        let mut page = progress_snapshot();
        page["choices"] = json!([{"id":"sections","operation":"click","label":"Sections","tag":"BUTTON","effect":{}}]);
        page["scroll"]["down"] = json!(true);
        let menu = actions(&page, &json!({}), false).unwrap();
        let base = base_labels(&menu, false);
        let wait = menu.iter().position(|a| a.operation == "wait").unwrap();
        let click = menu.iter().position(|a| a.operation == "click").unwrap();
        let context = Some((1, "first-loader"));
        let mut progress = BudgetProgress::default();
        let mut observe =
            |action: Option<&Action>, state: Value, offered: &[Action], fits: bool| {
                if let Some(a) = action {
                    progress.start_browser_step(a).unwrap();
                }
                progress.observe(&page, context).unwrap();
                let mut labels = base_labels(offered, false);
                progress
                    .guide_wait(&state, offered, &mut labels, idle_window(), &[], |_| {
                        Ok(fits)
                    })
                    .unwrap();
                labels
            };
        let waited = Some(&menu[wait]);
        assert_eq!(observe(None, json!({}), &menu, true), base);
        assert_eq!(observe(waited, json!({}), &menu, true), base);
        let mut labels = observe(waited, json!({}), &menu, true);
        assert!(labels[wait].contains("scroll"));
        assert!(labels[wait].contains("pending"));
        assert!(!labels[wait].contains("find"));
        labels[wait].clone_from(&base[wait]);
        assert_eq!(labels, base);
        assert_eq!(observe(waited, json!({}), &menu, false), base);
        // A click may start a delayed change before it affects the screen.
        assert_eq!(observe(Some(&menu[click]), json!({}), &menu, true), base);
        assert_eq!(observe(waited, json!({}), &menu, true), base);
        let hit = json!({"find":{"matches":[{"text":"private example"}]}});
        assert_eq!(observe(waited, hit.clone(), &menu, true), base);
        assert_eq!(observe(waited, hit.clone(), &menu, true), base);
        let labels = observe(waited, hit.clone(), &menu, true);
        assert!(labels[wait].contains("find matches"));
        assert!(!labels[wait].contains("private example"));
        let only_wait = std::slice::from_ref(&menu[wait]);
        let labels = observe(waited, hit, only_wait, true);
        assert!(labels[0].contains("find matches"));
        assert!(!labels[0].contains("scroll"));
        let empty = json!({"find":{"matches":[],"coverage":"partial"}});
        assert_eq!(observe(waited, empty.clone(), &menu, true), base);
        observe(waited, empty.clone(), &menu, true);
        let labels = observe(waited, empty, only_wait, true);
        assert!(labels[0].contains("unchanged"));
        assert!(!labels[0].contains("find"));
        assert!(!labels[0].contains("scroll"));
    }

    #[test]
    fn closed_combobox_fill_with_a_provided_value_explains_suggestions() {
        let snapshot = json!({"choices":[{
            "id":"origin", "label":"Origin", "tag":"INPUT", "inputType":"text",
            "role":"combobox", "operation":"fill", "current":"",
            "effect":{"ariaState":{"expanded":"false"}}
        }]});
        let supplied = json!({"Origin":"Zurich"});
        let menu = actions(&snapshot, &supplied, true).unwrap();
        let base = base_labels(&menu, false);
        let labels = |page: &Value, menu: &[Action], values: &Value| {
            decision_labels(
                menu,
                page["choices"].as_array().unwrap(),
                values.as_object().unwrap(),
                false,
            )
        };
        let suggested = labels(&snapshot, &menu, &supplied);
        assert_eq!(
            suggested[0],
            r#"Fill "Origin" with its provided value to request suggestions. Inspect the matching option after suggestions appear."#
        );
        assert_eq!(suggested[1..], base[1..]);
        assert_eq!(menu[0].value.as_deref(), Some("Zurich"));

        for (field, replacement) in [
            ("/tag", json!("TEXTAREA")),
            ("/role", json!("textbox")),
            ("/current", json!("London")),
            ("/effect/ariaState/expanded", json!("true")),
            ("/effect/ariaState/expanded", Value::Null),
        ] {
            let mut other = snapshot.clone();
            *other.pointer_mut(&format!("/choices/0{field}")).unwrap() = replacement;
            assert_eq!(labels(&other, &menu, &supplied), base, "{field}");
        }
        let missing = json!({});
        let generated = actions(&snapshot, &missing, true).unwrap();
        assert_eq!(
            labels(&snapshot, &generated, &missing),
            base_labels(&generated, false)
        );
    }

    #[test]
    fn budget_progress_breaks_streaks_on_change_or_incomplete_observations() {
        let page = progress_snapshot();
        let wait = progress_action("wait", "", None);
        for (pointer, value, context) in [
            (
                "/url",
                json!("https://example.test/new"),
                Some((1, "first-loader")),
            ),
            ("/text", json!("loaded"), Some((1, "first-loader"))),
            (
                "/choices/0/current",
                json!("changed"),
                Some((1, "first-loader")),
            ),
            ("/scroll/y", json!(120), Some((1, "first-loader"))),
            ("/textTruncated", json!(true), Some((1, "first-loader"))),
            ("/depthTruncated", json!(true), Some((1, "first-loader"))),
            ("/scroll/x", Value::Null, Some((1, "first-loader"))),
            ("/oversized", json!(true), Some((1, "first-loader"))),
            ("/scroll/x", json!(0), Some((2, "first-loader"))),
            ("/scroll/x", json!(0), Some((1, "replacement-loader"))),
            ("/scroll/x", json!(0), None),
        ] {
            let mut progress = BudgetProgress::default();
            progress.observe(&page, Some((1, "first-loader"))).unwrap();
            progress.start_browser_step(&wait).unwrap();
            progress.observe(&page, Some((1, "first-loader"))).unwrap();
            progress.start_browser_step(&wait).unwrap();
            let mut changed = page.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            progress.observe(&changed, context).unwrap();
            assert_eq!(progress.unchanged, 1, "{pointer}");
            assert_eq!(progress.streak, 0, "{pointer}");
            assert!(progress.unchanged_actions.is_empty(), "{pointer}");
            assert_eq!(progress.repeated.wait, 0, "{pointer}");
        }
    }

    #[test]
    fn budget_deadline_before_admission_reports_zero_steps() {
        let c = Control {
            cancelled: false,
            calls: AtomicUsize::new(0),
        };
        let mut r = request();
        r["limits"]["max_seconds"] = json!(1e-12);
        let outcome = execute(&r, Provider::Fixture, &c);
        assert_eq!(outcome.reason.as_deref(), Some("budget_limit"));
        assert_eq!(
            outcome.evidence,
            BudgetProgress::default().evidence("deadline")
        );
        assert_eq!(c.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn decision_retains_prior_page_facts_and_replaces_revisited_pages() {
        let mut history = PageHistory::default();
        let mut visit = |path: &str, text: &str| {
            let page = json!({"url":format!("https://example.test/{path}"),"text":text});
            history
                .decision_state(&page, &[], &[], false, false, |_| Ok(true))
                .unwrap()
        };
        assert!(
            visit("train", "Express departs from platform 4")
                .get("earlier_page_observations")
                .is_none()
        );
        let select = visit("platform", "Choose a platform");
        assert_eq!(select["page"]["text"], "Choose a platform");
        assert_eq!(
            select["earlier_page_observations"],
            json!(["Express departs from platform 4"])
        );
        visit("train", "Express departs from platform 7");
        let select = visit("platform", "Choose a platform");
        assert_eq!(
            select["earlier_page_observations"],
            json!(["Express departs from platform 7"])
        );
        assert!(
            visit("copy", "Express departs from platform 7")["earlier_page_observations"]
                .as_array()
                .unwrap()
                .iter()
                .all(|text| text != "Express departs from platform 7")
        );
    }

    #[test]
    fn done_recovery_needs_a_model_stop_checks_and_remaining_budget() {
        let budget = Budget {
            deadline: Instant::now() + Duration::from_secs(1),
            steps: 1,
            calls: 2,
            input_bytes: 30,
            output_bytes: 40,
            max_steps: 2,
            max_calls: 3,
            max_input: 31,
            max_output: 41,
            max_stored: 1,
        };
        let mut recovery = DoneRecovery::Available;
        assert!(!recovery.request("done", false, &budget));
        assert!(!recovery.request("unable", true, &budget));
        assert!(!recovery.request("wait", true, &budget));
        for exhausted in [
            Budget { steps: 2, ..budget },
            Budget { calls: 3, ..budget },
            Budget {
                input_bytes: 31,
                ..budget
            },
            Budget {
                output_bytes: 41,
                ..budget
            },
        ] {
            assert!(!recovery.request("done", true, &exhausted));
        }
        assert!(recovery.request("done", true, &budget));
        assert!(!recovery.request("done", true, &budget));
        recovery = DoneRecovery::Used;
        assert!(!recovery.request("done", true, &budget));
    }

    #[test]
    fn blank_viewport_scroll_context_is_observed_bounded_and_optional() {
        let mut page = json!({"url":"https://example.org/report","text":"",
            "scroll":{"x":0,"y":500,"up":true,"down":true,"untrusted":"private-canary"}});
        let state = |snapshot: &Value, blocked: &[String], fits| {
            PageHistory::default()
                .decision_state(snapshot, &[], blocked, false, false, |_| Ok(fits))
                .unwrap()
        };
        let context = state(&page, &[], true);
        assert_eq!(
            context["viewport_scroll"],
            json!({"x":0,"y":500,"up":true,"down":true})
        );
        assert!(
            context["viewport_instruction"]
                .as_str()
                .unwrap()
                .contains("No visible text was captured")
        );
        assert_eq!(context["page"]["text"], "");
        assert!(!context.to_string().contains("private-canary"));
        let minimal =
            json!({"page":{"url":"https://example.org/report","text":""},"recent_actions":[]});
        assert_eq!(state(&page, &[], false), minimal);
        for blocked in ["viewport_scroll", "No visible text was captured"] {
            assert_eq!(state(&page, &[blocked.into()], true), minimal);
        }
        for scroll in [
            json!({"x":0,"y":500,"up":false,"down":false}),
            json!({"x":0,"y":500,"up":true,"down":"true"}),
            json!({"x":"0","y":500,"up":true,"down":true}),
            json!({"x":0,"y":null,"up":true,"down":true}),
            Value::Null,
        ] {
            page["scroll"] = scroll;
            assert_eq!(state(&page, &[], true), minimal);
        }
        page["scroll"] = json!({"x":0,"y":0,"up":false,"down":true});
        assert_eq!(state(&page, &[], true)["viewport_scroll"]["down"], true);
        page["text"] = json!("Visible controls");
        assert!(state(&page, &[], true).get("viewport_scroll").is_none());
    }

    #[test]
    fn viewport_scroll_excludes_blocked_scalar_literals() {
        let page = json!({"url":"https://example.org/report","text":"",
            "scroll":{"x":12345,"y":500,"up":true,"down":false}});
        for blocked in ["12345", "500", "true", "false"] {
            let state = PageHistory::default()
                .decision_state(&page, &[], &[blocked.into()], false, false, |_| Ok(true))
                .unwrap();
            assert!(state.get("viewport_scroll").is_none(), "{blocked}");
            assert!(state.get("viewport_instruction").is_none(), "{blocked}");
            assert!(!serde_json::to_string(&state).unwrap().contains(blocked));
        }
    }

    #[test]
    fn empty_text_guidance_preserves_offered_controls_and_truncation_uncertainty() {
        for extra in [
            json!({"choices":[{"tag":"BUTTON","operation":"click","label":"Next"}]}),
            json!({"textTruncated":true}),
            json!({"depthTruncated":true}),
        ] {
            let mut page = json!({"url":"https://example.org/report","text":"",
                "scroll":{"x":0,"y":500,"up":true,"down":true}});
            page.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let state = PageHistory::default()
                .decision_state(&page, &[], &[], false, false, |_| Ok(true))
                .unwrap();
            let instruction = state["viewport_instruction"].as_str().unwrap();
            assert!(instruction.contains("No visible text was captured"));
            assert!(instruction.contains("offered controls"));
            assert!(!instruction.contains("viewport is blank"));
            assert_eq!(state["page"]["text"], "");
        }
    }

    #[test]
    fn ordered_submit_feedback_takes_priority_over_optional_context() {
        let mut history = PageHistory::default();
        let previous = json!({"url":"https://example.test/before","text":"Earlier page"});
        history
            .decision_state(&previous, &[], &[], false, false, |_| Ok(true))
            .unwrap();
        let page = json!({"url":"https://example.test/sort","text":"",
            "choices":[{"tag":"SELECT","operation":"select","formOwner":1},
                       {"tag":"INPUT","inputType":"submit","operation":"click","formOwner":1}],
            "scroll":{"x":0,"y":500,"up":true,"down":true}});
        let required = PageHistory::default()
            .decision_state(&page, &[], &[], false, true, |_| Ok(false))
            .unwrap();
        let bytes = |state: &Value| {
            serde_json::to_vec(&json!({"goal":"Apply descending order", "state":state}))
                .unwrap()
                .len()
        };
        let budget = bytes(&required);
        assert!(
            required["ordered_submit_feedback"]
                .as_str()
                .unwrap()
                .contains("previous UNABLE")
        );
        let state = history
            .decision_state(&page, &[], &[], false, true, |candidate| {
                assert_eq!(
                    candidate["ordered_submit_feedback"],
                    required["ordered_submit_feedback"]
                );
                Ok(bytes(candidate) <= budget)
            })
            .unwrap();
        assert_eq!(state, required);
        assert_eq!(bytes(&state), budget);
        assert!(state.get("viewport_scroll").is_none());
        assert!(state.get("viewport_instruction").is_none());
        assert!(state.get("earlier_page_observations").is_none());
        for blocked in ["ordered_submit_feedback", "previous UNABLE"] {
            assert!(private_text(&required, &[blocked.into()]).is_err());
        }
        let ordinary = PageHistory::default()
            .decision_state(&page, &[], &[], false, false, |_| Ok(true))
            .unwrap();
        assert!(ordinary.get("ordered_submit_feedback").is_none());
        assert!(ordinary.get("viewport_scroll").is_some());
    }

    #[test]
    fn done_recovery_feedback_takes_priority_over_optional_context() {
        let mut history = PageHistory::default();
        let first = json!({"url":"https://example.test/train","text":"Platform 4"});
        let current = json!({"url":"https://example.test/seat","text":"Choose a seat"});
        let ordinary = history
            .decision_state(&first, &[], &[], false, false, |_| Ok(true))
            .unwrap();
        assert!(ordinary.get("completion_feedback").is_none());
        let retry = history
            .decision_state(&current, &[], &[], true, false, |state| {
                assert!(state["completion_feedback"].is_string());
                Ok(false)
            })
            .unwrap();
        assert!(
            retry["completion_feedback"]
                .as_str()
                .unwrap()
                .contains("did not pass")
        );
        assert!(retry.get("earlier_page_observations").is_none());
        assert!(private_text(&retry, &["completion_feedback".into()]).is_err());
        assert!(private_text(&retry, &["independent completion".into()]).is_err());
    }

    #[test]
    fn optional_context_excludes_blocked_text_and_fits_only_available_space() {
        let mut history = PageHistory::default();
        let blocked = vec!["private-token".to_owned()];
        let secret =
            json!({"url":"https://example.test/secret","text":"x".repeat(900)+"private-token"});
        assert_eq!(
            history
                .decision_state(&secret, &[], &blocked, false, false, |_| Ok(true))
                .unwrap_err()
                .to_string(),
            "privacy_blocked"
        );
        for i in 0..6 {
            let page = json!({"url":format!("https://example.test/{i}"),"text":format!("{i}{}", "船".repeat(400))});
            history
                .decision_state(&page, &[], &blocked, false, false, |_| Ok(true))
                .unwrap();
        }
        let current = json!({"url":"https://example.test/select","text":"Choose a platform"});
        let state = history
            .decision_state(&current, &[], &blocked, false, false, |candidate| {
                let excerpts = candidate["earlier_page_observations"].as_array().unwrap();
                assert!(excerpts.len() <= 4);
                assert!(excerpts.iter().all(|x| x.as_str().unwrap().len() <= 800));
                Ok(excerpts.len() <= 1)
            })
            .unwrap();
        let excerpts = state["earlier_page_observations"].as_array().unwrap();
        assert_eq!(excerpts.len(), 1);
        assert!(excerpts[0].as_str().unwrap().starts_with('5'));
        let minimal = history
            .decision_state(&current, &[], &blocked, false, false, |_| Ok(false))
            .unwrap();
        assert_eq!(minimal, json!({"page":current,"recent_actions":[]}));
    }
    #[test]
    fn finishing_without_checks_never_claims_verified() {
        let c = Control {
            cancelled: true,
            calls: AtomicUsize::new(0),
        };
        let mut result = execute(&request(), Provider::Fixture, &c);
        finish(&mut result, false, false);
        assert_eq!(result.terminal, "completed_unverified");
        assert_eq!(result.functional, "unverified");
        finish(&mut result, false, true);
        assert_eq!(result.terminal, "blocked");
        assert_eq!(result.reason.as_deref(), Some("model_unable"));
        finish(&mut result, true, false);
        assert_eq!(result.terminal, "verification_failed");
        assert_eq!(result.functional, "failed");
    }
    #[test]
    fn ordinary_public_and_existing_modes_reach_explicit_admission() {
        for mode in ["isolated", "existing_chrome"] {
            let c = Control {
                cancelled: false,
                calls: AtomicUsize::new(0),
            };
            let mut r = request();
            r["mode"] = json!(mode);
            r["start_url"] = json!("https://example.org/search");
            let result = execute(&r, Provider::Fixture, &c);
            assert_eq!(result.reason.as_deref(), Some("declined"));
            assert_eq!(c.calls.load(Ordering::SeqCst), 1);
            assert!(result.artifacts.is_empty());
        }
    }
    fn choice_snapshot(effect: Value) -> Value {
        json!({"url":"https://example.org/form","choices":[{"id":"e1","operation":"fill","tag":"INPUT","inputType":"text","label":"Search","current":"orbital","effect":effect}]})
    }
    #[test]
    fn enter_and_submission_scope_binds_destination_and_provided_value() {
        let effect =
            json!({"destination":["https://example.org/find","get",""],"signals":["Search"]});
        let snapshot = choice_snapshot(effect);
        let offered = actions(&snapshot, &json!({"Search":"orbital"}), false).unwrap();
        let enter = offered
            .iter()
            .find(|action| action.operation == "enter")
            .unwrap();
        let first = proposal(&snapshot, enter).unwrap();
        assert_eq!(first["destination_url"], "https://example.org/find");
        let mut different = enter.clone();
        different.value = Some("changed".to_owned());
        let different_scope = proposal(&snapshot, &different).unwrap();
        assert_eq!(different_scope["input_value"], "changed");
        assert_ne!(
            different_scope["semantic_fingerprint"],
            first["semantic_fingerprint"]
        );
        assert_eq!(
            private_text(&different_scope, &["changed".to_owned()])
                .unwrap_err()
                .to_string(),
            "privacy_blocked"
        );
        let changed = choice_snapshot(
            json!({"destination":["https://example.org/publish","post",""],"signals":["Search"]}),
        );
        assert_eq!(
            proposal(&changed, enter).unwrap_err().to_string(),
            "consequential_action_blocked"
        );
        let changed = choice_snapshot(
            json!({"destination":["https://other.example.org/find","get",""],"signals":["Search"]}),
        );
        assert_eq!(
            proposal(&changed, enter).unwrap_err().to_string(),
            "task_scope_expansion_required"
        );
    }
    #[test]
    fn an_empty_unbound_field_requires_an_available_text_helper() {
        let mut snapshot =
            choice_snapshot(json!({"destination":["https://example.org/find","get",""]}));
        snapshot["choices"][0]["current"] = json!("");
        let unavailable = actions(&snapshot, &json!({}), false).unwrap();
        assert!(!unavailable.iter().any(|action| action.operation == "fill"));
        let available = actions(&snapshot, &json!({}), true).unwrap();
        let fill = available
            .iter()
            .find(|action| action.operation == "fill")
            .unwrap();
        assert!(fill.value.is_none());
        assert_eq!(
            fill.description,
            "Fill \"Search\" with a value generated for the task"
        );
    }
    #[test]
    fn large_pages_offer_bounded_groups_and_keep_every_control_reachable() {
        let all = (0..500)
            .map(|index| Action {
                operation: "click".to_owned(),
                target: format!("e{index}"),
                value: None,
                preparation_label: None,
                description: format!("Open article {index}"),
            })
            .collect::<Vec<_>>();
        for limit in [2, 26, 255] {
            let mut offset = 0;
            let mut seen = std::collections::BTreeSet::new();
            while seen.len() < all.len() {
                let offered = paginate_actions(all.clone(), offset, limit);
                assert!(offered.len() <= limit);
                let count = offered
                    .iter()
                    .filter(|action| action.operation == "click")
                    .count();
                for action in offered.iter().filter(|action| action.operation == "click") {
                    seen.insert(action.target.clone());
                }
                assert!(count > 0);
                offset += count;
            }
            assert_eq!(seen.len(), 500);
        }
    }
    #[test]
    fn navigation_proposals_keep_reveal_and_activation_separate() {
        let mut page = json!({"url":"https://example.org/", "choices":[
            {"id":"scroll-e1","operation":"scroll","label":"Delete account"},
            {"id":"e2","operation":"click","tag":"LABEL","label":"Toggle contents",
                "effect":{"navigationToggle":{"checkbox":"box","panel":"index","checked":false},
                    "ariaState":{"expanded":"false"}}}
        ]});
        let offered = actions(&page, &json!({}), false).unwrap();
        let reveal = proposal(&page, &offered[0]).unwrap();
        assert_eq!(reveal["operation"], "scroll");
        assert_eq!(reveal["input_value"], "reveal");
        assert_eq!(reveal["destination_url"], page["url"]);
        assert_eq!(reveal["classification"], "ordinary");
        let visible = json!({"url": page["url"], "choices":[
            {"id":"e1","operation":"click","tag":"A","label":"Delete account",
              "effect":{"href":"https://example.org/guide"}}
        ]});
        let clicks = actions(&visible, &json!({}), false).unwrap();
        assert_eq!(
            proposal(&visible, &clicks[0]).unwrap_err().to_string(),
            "consequential_action_blocked"
        );
        let toggle = &offered[1];
        assert!(toggle.description.starts_with("Open navigation"));
        assert_eq!(
            proposal(&page, toggle).unwrap()["classification"],
            "unresolved"
        );
        page["choices"][1]["effect"]["signals"] = json!(["Delete account"]);
        assert_eq!(
            proposal(&page, toggle).unwrap_err().to_string(),
            "consequential_action_blocked"
        );
        page["choices"][1]["effect"] = json!({});
        assert_eq!(
            proposal(&page, toggle).unwrap()["classification"],
            "unresolved"
        );
    }

    #[test]
    fn section_links_are_distinct_from_sibling_pages_without_exposing_fragments() {
        let snapshot = json!({"url":"https://example.org/guide?q=one#intro","choices":[
            {"id":"section","operation":"click","label":"Usage","tag":"A","effect":{"href":"https://example.org/guide?q=one#secret"}},
            {"id":"other","operation":"click","label":"Usage","tag":"A","effect":{"href":"https://example.org/other#secret"}},
            {"id":"query","operation":"click","label":"Usage","tag":"A","effect":{"href":"https://example.org/guide?q=two#secret"}},
            {"id":"origin","operation":"click","label":"Usage","tag":"A","effect":{"href":"https://other.org/guide?q=one#secret"}},
            {"id":"self","operation":"click","label":"Usage","tag":"A","effect":{"href":"https://example.org/guide?q=one#intro"}}
        ]});
        let menu = actions(&snapshot, &json!({}), false).unwrap();
        assert_eq!(
            menu[0].description,
            r#"Click "Usage" on this page (fragment link)"#
        );
        assert_eq!(menu[0].target, "section");
        assert_eq!(
            proposal(&snapshot, &menu[0]).unwrap()["destination_url"],
            "https://example.org/guide?q=one#secret"
        );
        assert_eq!(menu[1].description, r#"Click "Usage"; path "/other""#);
        assert!(
            menu[1..5]
                .iter()
                .all(|a| !a.description.contains("on this page"))
        );
        assert!(
            menu.iter()
                .all(|a| !a.description.contains("secret") && !a.description.contains("?q="))
        );
    }

    #[test]
    fn no_form_menu_omits_opaque_choices_without_changing_their_admission() {
        let page = json!({"url":"https://example.org/guide","scroll":{"down":true},"choices":[
            {"id":"theme","operation":"click","tag":"BUTTON","label":"Theme","effect":{"href":null}},
            {"id":"editor","operation":"fill","editable":true,"label":"Editor"},
            {"id":"section","operation":"click","tag":"A","label":"Usage","effect":{"href":"https://example.org/guide#usage"}},
            {"id":"box","operation":"click","tag":"INPUT","inputType":"checkbox","label":"Filter"},
            {"id":"radio","operation":"click","tag":"INPUT","inputType":"radio","label":"Order"},
            {"id":"reveal","operation":"scroll","label":"Details"},
            {"id":"submit","operation":"click","tag":"BUTTON","inputType":"submit",
             "effect":{"destination":["https://example.org/search","get",""]}}
        ]});
        let full = actions(&page, &json!({}), true).unwrap();
        for item in &full[..2] {
            assert_eq!(
                proposal(&page, item).unwrap()["classification"],
                "unresolved"
            );
        }
        let restricted =
            menu_actions(&page, &json!({}), true, ActionMenu::WithoutOpaque, |_| true).unwrap();
        assert_eq!(
            restricted
                .iter()
                .map(|a| (a.operation.as_str(), a.target.as_str()))
                .collect::<Vec<_>>(),
            [
                ("click", "section"),
                ("click", "box"),
                ("click", "radio"),
                ("scroll", "reveal"),
                ("submit", "submit"),
                ("scroll", ""),
                ("wait", ""),
                ("done", ""),
                ("unable", "")
            ]
        );
        assert_eq!(
            proposal(&page, &restricted[0]).unwrap(),
            proposal(&page, &full[2]).unwrap()
        );
    }

    #[test]
    fn opaque_clicks_are_explicitly_unresolved_and_link_paths_disambiguate_labels() {
        let snapshot = json!({"url":"https://example.org/", "choices":[
            {"id":"e1","operation":"click","label":"Open","tag":"BUTTON","inputType":"button","effect":{}},
            {"id":"e2","operation":"click","label":"Open","tag":"A","inputType":"","effect":{"href":"https://example.org/details"}}
        ]});
        let offered = actions(&snapshot, &json!({}), false).unwrap();
        let opaque = proposal(&snapshot, &offered[0]).unwrap();
        assert_eq!(opaque["classification"], "unresolved");
        assert!(
            opaque["residual_risk"]
                .as_str()
                .unwrap()
                .contains("unknown")
        );
        assert!(offered[1].description.contains("/details"));
        assert_eq!(
            proposal(&snapshot, &offered[1]).unwrap()["classification"],
            "ordinary"
        );
    }
    #[test]
    fn optional_supplied_field_keeps_fill_and_submit_as_independent_choices() {
        let page = json!({"choices":[
            {"id":"query","operation":"fill","tag":"INPUT","inputType":"text",
             "formOwner":1,"label":"Search query","aliases":["search-term"],"current":""},
            {"id":"search","operation":"click","tag":"BUTTON","inputType":"submit",
             "formOwner":1,"label":"Search","effect":{"destination":["https://example.org/search","get",""]}}
        ]});
        for key in ["Search query", "search-term"] {
            let supplied = json!({(key):"private query value"});
            let menu = actions(&page, &supplied, false).unwrap();
            let fill_index = menu
                .iter()
                .position(|action| action.target == "query")
                .unwrap();
            let submit_index = menu
                .iter()
                .position(|action| action.target == "search")
                .unwrap();
            assert_eq!(menu[fill_index].operation, "fill");
            assert_eq!(
                menu[fill_index].value.as_deref(),
                Some("private query value")
            );
            assert_eq!(menu[submit_index].operation, "submit");
            assert!(menu[submit_index].value.is_none());
            assert!(menu.iter().all(|action| action.preparation_label.is_none()));
            let labels = decision_labels(
                &menu,
                page["choices"].as_array().unwrap(),
                supplied.as_object().unwrap(),
                false,
            );
            assert_eq!(
                labels[fill_index],
                r#"Fill "Search query" with its provided value"#
            );
            assert_eq!(
                labels[submit_index],
                r#"Submit "Search" with "Search query" still empty"#
            );
            assert_eq!(base_labels(&menu, false)[submit_index], r#"Click "Search""#);
            assert!(
                labels
                    .iter()
                    .all(|label| !label.contains("private query value"))
            );
        }
    }

    #[test]
    fn empty_supplied_field_caption_requires_a_native_field_on_the_same_form() {
        let original = json!({"choices":[
            {"id":"query","operation":"fill","tag":"INPUT","inputType":"text",
             "formOwner":1,"label":"Search query","aliases":["search-term"],"current":""},
            {"id":"search","operation":"click","tag":"BUTTON","inputType":"submit",
             "formOwner":1,"label":"Search","effect":{"destination":["https://example.org/search","get",""]}}
        ]});
        for (pointer, value) in [
            ("/choices/0/formOwner", json!(2)),
            ("/choices/0/formOwner", Value::Null),
            ("/choices/0/current", json!("already entered")),
            ("/choices/0/label", json!("")),
            ("/choices/0/inputType", json!("hidden")),
            ("/choices/0/tag", json!("DIV")),
            ("/choices/1/formOwner", Value::Null),
        ] {
            let mut page = original.clone();
            *page.pointer_mut(pointer).unwrap() = value;
            let supplied =
                json!({"Search query":"private query value", "search-term":"private query value"});
            let menu = actions(&page, &supplied, false).unwrap();
            let labels = decision_labels(
                &menu,
                page["choices"].as_array().unwrap(),
                supplied.as_object().unwrap(),
                false,
            );
            let index = menu
                .iter()
                .position(|action| action.target == "search")
                .unwrap();
            assert_eq!(menu[index].operation, "submit", "{pointer}");
            assert_eq!(labels[index], r#"Click "Search""#, "{pointer}");
        }
        for supplied in [
            json!({}),
            json!({"Search query":""}),
            json!({"Search query":5}),
        ] {
            let menu = actions(&original, &supplied, false).unwrap();
            let labels = decision_labels(
                &menu,
                original["choices"].as_array().unwrap(),
                supplied.as_object().unwrap(),
                false,
            );
            let index = menu
                .iter()
                .position(|action| action.target == "search")
                .unwrap();
            assert_eq!(menu[index].operation, "submit");
            assert_eq!(labels[index], r#"Click "Search""#);
        }
    }

    #[test]
    fn submit_and_enter_show_empty_supplied_fields_with_current_form_settings() {
        let page = json!({"choices":[
            {"id":"query","operation":"fill","tag":"TEXTAREA","formOwner":1,
             "label":"Search query","current":""},
            {"id":"ticket","operation":"fill","tag":"INPUT","inputType":"text",
             "formOwner":1,"label":"Ticket number","current":"R-214",
             "effect":{"destination":["https://example.org/search","post",""]}},
            {"id":"queue","operation":"select","tag":"SELECT","formOwner":1,
             "label":"Queue","current":"q2","options":[{"value":"q2","label":"Network"}]},
            {"id":"other","operation":"fill","tag":"INPUT","inputType":"text",
             "formOwner":2,"label":"Other form field","current":""},
            {"id":"search","operation":"click","tag":"BUTTON","inputType":"submit",
             "formOwner":1,"label":"Search","effect":{"destination":["https://example.org/search","post",""]}}
        ]});
        let supplied =
            json!({"Search query":"private query value", "Other form field":"other private value"});
        let menu = actions(&page, &supplied, false).unwrap();
        let labels = decision_labels(
            &menu,
            page["choices"].as_array().unwrap(),
            supplied.as_object().unwrap(),
            false,
        );
        for (target, operation, base) in [
            ("ticket", "enter", r#"Press Enter in "Ticket number""#),
            ("search", "submit", r#"Click "Search""#),
        ] {
            let index = menu
                .iter()
                .position(|action| action.target == target)
                .unwrap();
            assert_eq!(menu[index].operation, operation);
            assert_eq!(base_labels(&menu, false)[index], base);
            assert!(labels[index].contains(r#""Search query" still empty"#));
            assert!(labels[index].contains(r#""Queue" selected "Network""#));
            assert!(!labels[index].contains("Other form field"));
            assert!(!labels[index].contains("private"));
            assert!(!labels[index].contains("q2"));
        }
    }

    #[test]
    fn submit_captions_use_selected_public_labels_from_the_same_form() {
        let select = json!({"id":"t","operation":"select","tag":"SELECT","formOwner":1,
            "label":"Visit time","current":"slot-b","options":[
                {"value":"slot-c","label":"13:00"},{"value":"slot-b","label":"12:30"}]});
        let checkbox = json!({"id":"c","operation":"click","tag":"INPUT","inputType":"checkbox",
            "formOwner":1,"label":"Step-free access","current":"true"});
        let mut other = select.clone();
        other["formOwner"] = json!(2);
        other["label"] = json!("Other entry");
        let submit = json!({"id":"s","operation":"click","tag":"BUTTON","inputType":"submit",
            "formOwner":1,"label":"Save","effect":{"destination":[]}});
        let page = json!({"choices":[select,checkbox,other,submit]});
        let menu = actions(&page, &json!({}), false).unwrap();
        let index = menu.iter().position(|action| action.target == "s").unwrap();
        let labels = decision_labels(
            &menu,
            page["choices"].as_array().unwrap(),
            &Default::default(),
            false,
        );
        assert_eq!(
            labels[index],
            r#"Submit "Save" to apply these settings and continue: "Visit time" selected "12:30", "Step-free access" checked"#
        );
        assert_eq!(base_labels(&menu, false)[index], r#"Click "Save""#);
        assert_eq!(menu[index].operation, "submit");
        assert!(labels.iter().all(|label| !label.contains("slot-")));
    }

    #[test]
    fn filled_search_form_shows_the_current_queue_on_both_submission_actions() {
        let mut page = json!({"choices":[
            {"id":"queue","operation":"select","tag":"SELECT","formOwner":1,"label":"Queue",
             "options":[{"value":"q1","label":"Access"},{"value":"q2","label":"Network"}]},
            {"id":"ticket","operation":"fill","tag":"INPUT","inputType":"text","formOwner":1,
             "label":"Ticket number","current":"R-214","effect":{"destination":["https://example.org/search","post",""]}},
            {"id":"search","operation":"click","tag":"BUTTON","inputType":"submit","formOwner":1,
             "label":"Search tickets","effect":{"destination":["https://example.org/search","post",""]}}
        ]});
        for (current, selected, alternative) in [("q2", "Network", "q1"), ("q1", "Access", "q2")] {
            page["choices"][0]["current"] = json!(current);
            let menu = actions(&page, &json!({"Ticket number":"R-214"}), false).unwrap();
            let labels = decision_labels(
                &menu,
                page["choices"].as_array().unwrap(),
                &Default::default(),
                false,
            );
            for (operation, caption) in [
                (
                    "enter",
                    r#"Press Enter in "Ticket number" with current form settings"#,
                ),
                (
                    "submit",
                    r#"Submit "Search tickets" to apply these settings and continue"#,
                ),
            ] {
                let index = menu
                    .iter()
                    .position(|action| action.operation == operation)
                    .unwrap();
                assert_eq!(
                    labels[index],
                    format!(r#"{caption}: "Queue" selected "{selected}""#)
                );
            }
            assert!(menu.iter().any(|action| {
                action.operation == "select" && action.value.as_deref() == Some(alternative)
            }));
        }
    }

    #[test]
    fn submit_caption_skips_unknown_or_ambiguous_selected_labels() {
        let choice = json!({"operation":"select","tag":"SELECT","formOwner":1,"label":"Session",
            "current":"a","options":[{"value":"a","label":"Morning"}]});
        let control = json!({"formOwner":1});
        for (pointer, replacement) in [
            ("/current", json!("")),
            ("/current", json!("absent")),
            ("/label", json!("")),
            ("/options/0/label", json!(" ")),
            (
                "/options",
                json!([
                {"value":"a","label":"Morning"}, {"value":"a","label":"Afternoon"}]),
            ),
        ] {
            let mut changed = choice.clone();
            *changed.pointer_mut(pointer).unwrap() = replacement;
            assert_eq!(
                submit_caption("Save", &control, &[changed], &Default::default()),
                "Save"
            );
        }
        let mut disabled = choice.clone();
        disabled["options"][0]["disabled"] = json!(true);
        let mut multi = choice;
        multi["multiple"] = json!(true);
        assert_eq!(
            submit_caption("Save", &control, &[disabled, multi], &Default::default()),
            "Save"
        );
    }

    #[test]
    fn checkbox_actions_and_submission_describe_only_their_own_form() {
        let checkbox = |id, label, current, owner| {
            json!({"id":id, "label":label, "current":current, "formOwner":owner,
                "tag":"INPUT", "inputType":"checkbox", "operation":"click", "effect":{}})
        };
        let submit = |id, owner| {
            json!({"id":id, "label":"Apply preferences", "formOwner":owner,
                "operation":"click", "tag":"BUTTON", "inputType":"submit",
                "effect":{"destination":["https://example.org/form","post",""]}})
        };
        let snapshot = json!({"url":"https://example.org/form","choices":[
            checkbox("a", "Keep cold", "false", 1),
            checkbox("b", "Include lid", "true", 1),
            checkbox("c", "Labels", "true", 2),
            checkbox("d", "Unknown", "mixed", 1),
            {"id":"r", "label":"Bus", "current":"true", "formOwner":1, "operation":"click",
                "tag":"INPUT", "inputType":"radio", "effect":{}},
            {"id":"aria", "label":"Colors", "role":"checkbox", "formOwner":1, "operation":"click",
                "tag":"DIV", "effect":{"ariaState":{"checked":"mixed"}}},
            {"id":"name", "label":"Name", "current":"Ada", "formOwner":1, "operation":"fill",
                "tag":"INPUT", "inputType":"text",
                "effect":{"destination":["https://example.org/form","post",""]}},
            submit("first", 1), submit("second", 2)
        ]});
        let offered = actions(&snapshot, &json!({}), false).unwrap();
        let action = |target| {
            offered
                .iter()
                .find(|action| action.target == target)
                .unwrap()
        };
        assert_eq!(
            action("a").description,
            r#"Check "Keep cold" (currently unchecked)"#
        );
        assert_eq!(
            action("b").description,
            r#"Uncheck "Include lid" (currently checked)"#
        );
        assert_eq!(action("d").description, r#"Click "Unknown""#);
        assert!(action("r").description.starts_with(r#"Click "Bus""#));
        assert!(action("aria").description.ends_with("checked mixed"));
        assert_eq!(
            proposal(&snapshot, action("a")).unwrap()["classification"],
            "ordinary"
        );
        assert_eq!(
            proposal(&snapshot, action("aria")).unwrap()["classification"],
            "unresolved"
        );
        let labels = decision_labels(
            &offered,
            snapshot["choices"].as_array().unwrap(),
            &Default::default(),
            false,
        );
        let provider_caption = |id| {
            let index = offered
                .iter()
                .position(|action| action.target == id)
                .unwrap();
            &labels[index]
        };
        for id in ["first", "name"] {
            assert!(!action(id).description.contains("checkbox settings"));
            let caption = provider_caption(id);
            assert!(
                caption.contains(r#""Keep cold" unchecked"#)
                    && caption.contains(r#""Include lid" checked"#)
            );
            for other in ["Labels", "Unknown", "Bus", "Colors"] {
                assert!(!caption.contains(other), "{caption}");
            }
        }
        assert!(provider_caption("second").contains(r#""Labels" checked"#));
        assert!(!provider_caption("second").contains("Keep cold"));
        assert!(!provider_caption("second").contains("Include lid"));
    }

    #[test]
    fn checkbox_guidance_is_optional_and_requires_an_observed_native_state() {
        let mut snapshot = json!({"url":"https://example.org/form","text":"Preferences",
            "choices":[{"tag":"INPUT","inputType":"checkbox","operation":"click","current":"false","formOwner":1}]});
        let state = |page: &Value, fits| {
            PageHistory::default()
                .decision_state(page, &[], &[], false, false, |_| Ok(fits))
                .unwrap()
        };
        assert!(
            state(&snapshot, true)["form_instruction"]
                .as_str()
                .unwrap()
                .contains("before submitting")
        );
        assert!(state(&snapshot, false).get("form_instruction").is_none());
        for literal in ["form_instruction", "unrelated"] {
            let blocked = vec![literal.to_owned()];
            let state = PageHistory::default()
                .decision_state(&snapshot, &[], &blocked, false, false, |_| Ok(true))
                .unwrap();
            assert!(state.get("form_instruction").is_none());
            private_text(&state, &blocked).unwrap();
        }
        snapshot["choices"][0]["current"] = json!("mixed");
        assert!(state(&snapshot, true).get("form_instruction").is_none());
        snapshot["choices"][0]["current"] = json!("false");
        snapshot["choices"][0]
            .as_object_mut()
            .unwrap()
            .remove("formOwner");
        assert!(state(&snapshot, true).get("form_instruction").is_none());
    }

    #[test]
    fn mixed_form_guidance_compares_options_and_falls_back_to_checkbox_guidance() {
        let mut page = json!({"url":"https://example.org/form","text":"Preferences","choices":[
            {"operation":"click","tag":"INPUT","inputType":"checkbox","current":"true","formOwner":7},
            {"operation":"select","tag":"SELECT","formOwner":7,"multiple":false,
             "current":"w","options":[{"label":"Window","value":"w"},{"label":"Aisle","value":"a"}]}
        ]});
        let instruction = |page: &Value, blocked: &[String], limit: usize| {
            PageHistory::default()
                .decision_state(page, &[], blocked, false, false, |state| {
                    Ok(state["form_instruction"]
                        .as_str()
                        .is_none_or(|text| text.len() <= limit))
                })
                .unwrap()["form_instruction"]
                .clone()
        };
        let rich = instruction(&page, &[], usize::MAX);
        assert!(rich.as_str().unwrap().contains("each requested field"));
        assert!(rich.as_str().unwrap().contains("unrelated settings"));
        let brief = instruction(&page, &["conditions and ordering".to_owned()], usize::MAX);
        assert!(
            brief
                .as_str()
                .unwrap()
                .starts_with("Match the requested checkbox settings")
        );
        assert_eq!(
            instruction(&page, &[], brief.as_str().unwrap().len()),
            brief
        );
        assert!(instruction(&page, &[], 0).is_null());
        page["choices"][1]["multiple"] = json!(true);
        assert_eq!(instruction(&page, &[], usize::MAX), brief);
        page["choices"][1]["multiple"] = json!(false);
        page["choices"][1]["formOwner"] = json!(8);
        assert_eq!(instruction(&page, &[], usize::MAX), brief);
    }

    #[test]
    fn native_toggle_and_custom_control_effects_keep_their_admission_classes() {
        let snapshot = json!({"url":"https://example.org/","choices":[
            {"id":"e1","operation":"click","label":"Native toggle","tag":"INPUT",
                "inputType":"checkbox","effect":{}},
            {"id":"e2","operation":"click","label":"Scripted toggle","tag":"DIV",
                "role":"checkbox","inputType":"checkbox","effect":{"ariaState":{"checked":"mixed"}}},
            {"id":"e3","operation":"fill","label":"Note","tag":"DIV",
                "editable":true,"current":"","effect":{}}
        ]});
        let choices = actions(&snapshot, &json!({"Note":"Draft note"}), false).unwrap();
        for (target, expected) in [
            ("e1", "ordinary"),
            ("e2", "unresolved"),
            ("e3", "unresolved"),
        ] {
            let offered = choices
                .iter()
                .find(|action| action.target == target)
                .unwrap();
            assert_eq!(
                proposal(&snapshot, offered).unwrap()["classification"],
                expected
            );
            if target == "e2" {
                assert!(offered.description.ends_with("checked mixed"));
            }
        }
    }

    #[test]
    fn native_sort_selection_and_scripted_apply_button_have_distinct_effects() {
        let snapshot = json!({"url":"https://example.org/select/","choices":[
            {"id":"e1","operation":"select","label":"Sort order","tag":"SELECT","current":"oldest",
                "options":[{"value":"oldest","label":"Oldest first"},{"value":"newest","label":"Newest first"}],"effect":{}},
            {"id":"e2","operation":"click","label":"Apply order","tag":"BUTTON","inputType":"button","effect":{}}
        ]});
        let offered = actions(&snapshot, &json!({}), false).unwrap();
        for (target, expected) in [("e1", "ordinary"), ("e2", "unresolved")] {
            let action = offered
                .iter()
                .find(|action| action.target == target)
                .unwrap();
            assert_eq!(
                proposal(&snapshot, action).unwrap()["classification"],
                expected
            );
        }
    }

    #[test]
    fn private_forms_and_downloads_fail_before_action_admission() {
        let action = Action {
            operation: "submit".to_owned(),
            target: "e1".to_owned(),
            value: None,
            preparation_label: None,
            description: "Search".to_owned(),
        };
        let snapshot = choice_snapshot(json!({"sensitiveForm":true}));
        assert_eq!(
            proposal(&snapshot, &action).unwrap_err().to_string(),
            "privacy_blocked"
        );
        let snapshot = choice_snapshot(json!({"download":true}));
        assert_eq!(
            proposal(&snapshot, &action).unwrap_err().to_string(),
            "unsupported_operation"
        );
    }
    struct Admitted {
        allow_actions: bool,
        proposals: AtomicUsize,
    }
    impl RunControl for Admitted {
        fn cancelled(&self) -> bool {
            false
        }
        fn approve(&self, proposal: Value) -> Result<(), &'static str> {
            self.proposals.fetch_add(1, Ordering::SeqCst);
            if proposal["kind"] == "alpha" || self.allow_actions {
                Ok(())
            } else {
                Err("declined")
            }
        }
    }
    fn fixture_request(fixture: &crate::matrix_fixtures::Fixture) -> Value {
        let checks = fixture.checks.as_array().unwrap().iter().map(|check| {
            let kind=match check["type"].as_str().unwrap() { "url_equals"=>"route", "text_equals"=>"text", "value_equals"=>"value", _=>panic!("unexpected fixture check") };
            json!({"kind":kind,"target":check["target"].as_str().unwrap_or(""),"expected":check["value"]})
        }).collect::<Vec<_>>();
        json!({"goal":fixture.goal,"start_url":fixture.url,"mode":"isolated","values":fixture.values,"checks":checks,"privacy":{},"limits":{"max_steps":8,"max_provider_calls":8,"max_seconds":30.0}})
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn native_task_checks_approval_and_independent_result() {
        let fixture = crate::matrix_fixtures::start("click").unwrap();
        let control = Admitted {
            allow_actions: true,
            proposals: AtomicUsize::new(0),
        };
        let request = fixture_request(&fixture);
        let result = execute(&request, Provider::Fixture, &control);
        assert_eq!(result.terminal, "verified", "{:?}", result.reason);
        assert!(fixture.verify().unwrap());
        assert!(control.proposals.load(Ordering::SeqCst) >= 2);
        assert_eq!(result.artifacts.len(), 1);
        assert_eq!(result.artifacts[0].0, "application/json");
        assert_eq!(
            serde_json::from_slice::<Value>(&result.artifacts[0].1).unwrap(),
            json!({"checks_passed":request["checks"].as_array().unwrap().len()})
        );
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn scripted_click_proposal_has_a_live_action_confirmation_binding() {
        struct StepConfirmation {
            confirmations: AtomicUsize,
        }
        impl RunControl for StepConfirmation {
            fn cancelled(&self) -> bool {
                false
            }

            fn approve(&self, scope: Value) -> Result<(), &'static str> {
                if scope["kind"] == "alpha" {
                    assert!(scope["action_confirmation_eligible"].is_null());
                    return Ok(());
                }
                assert_eq!(scope["classification"], "unresolved");
                assert_eq!(scope["action_confirmation_eligible"], true);
                self.confirmations.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let fixture = crate::matrix_fixtures::start("click").unwrap();
        let control = StepConfirmation {
            confirmations: AtomicUsize::new(0),
        };
        let outcome = execute(&fixture_request(&fixture), Provider::Fixture, &control);
        assert_eq!(
            outcome.terminal,
            "verified",
            "reason={:?}, evidence={:?}, usage={}, timings={}, confirmations={}",
            outcome.reason,
            outcome.evidence,
            outcome.usage,
            outcome.timings,
            control.confirmations.load(Ordering::SeqCst),
        );
        assert_eq!(outcome.usage["steps"], 1);
        assert!(
            !outcome
                .evidence
                .iter()
                .any(|entry| entry.starts_with("browser:action_ordinal="))
        );
        assert_eq!(control.confirmations.load(Ordering::SeqCst), 1);
        assert_eq!(
            fixture.oracle().unwrap()["observed"],
            json!([{"name":"activate","query":null,"order":null}])
        );
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn cancellation_after_action_approval_prevents_dispatch() {
        use std::sync::atomic::AtomicBool;

        struct CancelAfterApproval(AtomicBool);
        impl RunControl for CancelAfterApproval {
            fn cancelled(&self) -> bool {
                self.0.load(Ordering::SeqCst)
            }

            fn approve(&self, scope: Value) -> Result<(), &'static str> {
                if scope["kind"] == "beta" {
                    assert_eq!(scope["action_confirmation_eligible"], true);
                    self.0.store(true, Ordering::SeqCst);
                }
                Ok(())
            }
        }

        let fixture = crate::matrix_fixtures::start("click").unwrap();
        let control = CancelAfterApproval(AtomicBool::new(false));
        let outcome = execute(&fixture_request(&fixture), Provider::Fixture, &control);
        assert_eq!(outcome.terminal, "cancelled", "{:?}", outcome.reason);
        assert_eq!(outcome.reason.as_deref(), Some("cancelled"));
        assert_eq!(outcome.usage["steps"], 0);
        assert_eq!(
            outcome
                .evidence
                .iter()
                .filter(|entry| entry.starts_with("browser:action_ordinal="))
                .collect::<Vec<_>>(),
            vec!["browser:action_ordinal=1"]
        );
        assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));
        assert!(outcome.artifacts.is_empty());
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn undispatched_action_gets_one_fresh_proposal_with_a_new_ordinal() {
        use std::sync::Mutex;

        struct StaleApproval {
            repeat: bool,
            ordinals: Mutex<Vec<u64>>,
        }
        impl RunControl for StaleApproval {
            fn cancelled(&self) -> bool {
                false
            }

            fn approve(&self, scope: Value) -> Result<(), &'static str> {
                if scope["kind"] != "beta" {
                    return Ok(());
                }
                let mut ordinals = self.ordinals.lock().unwrap();
                ordinals.push(scope["action_ordinal"].as_u64().unwrap());
                if self.repeat || ordinals.len() == 1 {
                    Err("target semantics changed after snapshot")
                } else {
                    Ok(())
                }
            }
        }

        for repeat in [false, true] {
            let fixture = crate::matrix_fixtures::start("click").unwrap();
            let control = StaleApproval {
                repeat,
                ordinals: Mutex::new(Vec::new()),
            };
            let result = execute(&fixture_request(&fixture), Provider::Fixture, &control);
            assert_eq!(*control.ordinals.lock().unwrap(), [1, 2]);
            assert_eq!(result.usage["steps"], u64::from(!repeat));
            let recovery = result.recovery.unwrap();
            assert_eq!(recovery.dispatch, RecoveryDispatch::NotDispatched);
            assert!(!recovery.continuation_available);
            assert_eq!(
                result
                    .evidence
                    .iter()
                    .filter(|entry| { entry.as_str() == "recovery:observe_and_repropose" })
                    .count(),
                1
            );
            if repeat {
                assert_eq!(result.terminal, "failed");
                assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));
                assert!(result.artifacts.is_empty());
            } else {
                assert_eq!(result.terminal, "verified", "{:?}", result.reason);
                assert_eq!(recovery.next_action, RecoveryNextAction::InspectResult);
                assert_eq!(
                    fixture.oracle().unwrap()["observed"]
                        .as_array()
                        .unwrap()
                        .len(),
                    1
                );
            }
        }
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn declined_action_leaves_fixture_untouched() {
        let fixture = crate::matrix_fixtures::start("click").unwrap();
        let control = Admitted {
            allow_actions: false,
            proposals: AtomicUsize::new(0),
        };
        let result = execute(&fixture_request(&fixture), Provider::Fixture, &control);
        assert_ne!(result.terminal, "verified");
        assert!(!fixture.verify().unwrap());
        assert!(result.artifacts.is_empty());
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn ordinary_native_search_fills_and_submits_through_enter() {
        let fixture = crate::matrix_fixtures::start("search").unwrap();
        let control = Admitted {
            allow_actions: true,
            proposals: AtomicUsize::new(0),
        };
        let result = execute(&fixture_request(&fixture), Provider::Fixture, &control);
        assert_eq!(result.terminal, "verified", "{:?}", result.reason);
        assert!(fixture.verify().unwrap());
        assert_eq!(result.usage["steps"], 2);
        assert_eq!(control.proposals.load(Ordering::SeqCst), 3);
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn oversized_approved_destination_can_only_complete_through_route_checks() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::mpsc::{TryRecvError, channel};
        use std::thread;

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let (stop, stopped) = channel::<()>();
        let destination_requests = Arc::new(AtomicUsize::new(0));
        let requests = Arc::clone(&destination_requests);
        let redirect_requests = Arc::new(AtomicUsize::new(0));
        let redirects = Arc::clone(&redirect_requests);
        let spa_activations = Arc::new(AtomicUsize::new(0));
        let activations = Arc::clone(&spa_activations);
        let server = thread::spawn(move || {
            let page = format!("<p id=status>Opened</p>{}", "<p></p>".repeat(10_001));
            let serve = |mut stream: std::net::TcpStream| {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut lines = BufReader::new(&stream).lines();
                let Some(Ok(request_line)) = lines.next() else {
                    return;
                };
                if !lines
                    .map_while(Result::ok)
                    .take(128)
                    .any(|line| line.is_empty())
                {
                    return;
                }
                let (status, headers, body) = match request_line.split_whitespace().nth(1) {
                    Some("/") => ("200 OK", "", "<a href=/products/>Products</a>"),
                    Some("/redirect") => ("200 OK", "", "<a href=/redirect-me>Products</a>"),
                    Some("/redirect-me") => {
                        redirects.fetch_add(1, Ordering::SeqCst);
                        ("302 Found", "Location: /products/\r\n", "")
                    }
                    Some("/spa-exact") => (
                        "200 OK",
                        "",
                        r#"<a href="/products/" onclick="event.preventDefault();fetch('/spa-click',{method:'POST'}).then(response => {if (response.ok) history.pushState({},'','/products/');})">Products</a>"#,
                    ),
                    Some("/spa-followup" | "/spa-replaced") => (
                        "200 OK",
                        "",
                        r#"<a href="/products/" onclick="event.preventDefault();activate(this)">Products</a>
                        <button onclick="this.textContent='Opened'">Details</button>
                        <script>
                        async function activate(link) {
                          const replace = location.pathname === '/spa-replaced';
                          await fetch('/spa-click', {method:'POST'});
                          history.pushState({}, '', '/products/');
                          if (replace) link.replaceWith(link.cloneNode(true));
                        }
                        </script>"#,
                    ),
                    Some("/spa-delayed") => (
                        "200 OK",
                        "",
                        r#"<a href="/products/" onclick="event.preventDefault();fetch('/spa-click',{method:'POST'}).then(response => {if (response.ok) setTimeout(() => history.pushState({},'','/products/'),1000);})">Products</a>"#,
                    ),
                    Some("/spa-unchanged") => (
                        "200 OK",
                        "",
                        r#"<a href="/products/" onclick="event.preventDefault();fetch('/spa-click',{method:'POST'})">Products</a>"#,
                    ),
                    Some("/spa-other") => (
                        "200 OK",
                        "",
                        r#"<a href="/products/" onclick="event.preventDefault();fetch('/spa-click',{method:'POST'}).then(response => {if (response.ok) history.pushState({},'','/other/');})">Products</a>"#,
                    ),
                    Some("/spa-click") => {
                        activations.fetch_add(1, Ordering::SeqCst);
                        ("200 OK", "", "")
                    }
                    Some("/slow") => ("200 OK", "", "<a href=/slow-products/>Products</a>"),
                    Some("/recover") => ("200 OK", "", "<a href=/recover-products/>Products</a>"),
                    Some("/recover-products/") => {
                        requests.fetch_add(1, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(6200));
                        ("200 OK", "", "<p id=status>Opened</p>")
                    }
                    Some("/slow-products/") => {
                        requests.fetch_add(1, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(3500));
                        ("200 OK", "", "<p id=status>Opened</p>")
                    }
                    Some("/products/") => {
                        requests.fetch_add(1, Ordering::SeqCst);
                        ("200 OK", "", page.as_str())
                    }
                    _ => ("404 Not Found", "", ""),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{headers}Content-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            };
            // An idle speculative connection must not stall the POST or a new
            // browser's initial navigation. Join every handler on shutdown.
            thread::scope(|scope| {
                while matches!(stopped.try_recv(), Err(TryRecvError::Empty)) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            scope.spawn(move || serve(stream));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("test HTTP accept failed: {error}"),
                    }
                }
            });
        });

        let destination = format!("{origin}/products/");
        let slow_destination = format!("{origin}/slow-products/");
        let recovered_destination = format!("{origin}/recover-products/");
        let exact_route = json!({"kind":"route","expected":destination});
        let exact_slow_route = json!({"kind":"route","expected":slow_destination});
        for (start_path, checks, privacy, expected) in [
            ("/", json!([exact_route]), json!({}), "verified"),
            ("/spa-exact", json!([exact_route]), json!({}), "verified"),
            (
                "/spa-replaced",
                json!([exact_route, {"kind":"text","target":"button","expected":"Opened"}]),
                json!({}),
                "verified",
            ),
            (
                "/spa-followup",
                json!([exact_route, {"kind":"text","target":"button","expected":"Opened"}]),
                json!({}),
                "verified",
            ),
            ("/spa-delayed", json!([exact_route]), json!({}), "verified"),
            (
                "/spa-delayed",
                json!([exact_route, {"kind":"text","target":"a","expected":"Products"}]),
                json!({}),
                "verified",
            ),
            (
                "/spa-unchanged",
                json!([exact_route, {"kind":"text","target":"a","expected":"Products"}]),
                json!({}),
                "outcome_unknown",
            ),
            (
                "/spa-unchanged",
                json!([exact_route]),
                json!({}),
                "outcome_unknown",
            ),
            (
                "/spa-other",
                json!([exact_route]),
                json!({}),
                "outcome_unknown",
            ),
            (
                "/",
                json!([{"kind":"route","expected":format!("{origin}/other/")}]),
                json!({}),
                "outcome_unknown",
            ),
            (
                "/",
                json!([exact_route, {"kind":"text","target":"#status","expected":"Opened"}]),
                json!({}),
                "outcome_unknown",
            ),
            (
                "/",
                json!([exact_route]),
                json!({"blocked_literals":["reserved text absent from page"]}),
                "outcome_unknown",
            ),
            (
                "/redirect",
                json!([exact_route]),
                json!({}),
                "outcome_unknown",
            ),
            ("/slow", json!([exact_slow_route]), json!({}), "verified"),
            (
                "/recover",
                json!([{"kind":"route","expected":recovered_destination}]),
                json!({}),
                "verified",
            ),
            (
                "/slow",
                json!([exact_slow_route, { "kind":"text", "target":"#status", "expected":"Opened" }]),
                json!({}),
                "outcome_unknown",
            ),
        ] {
            let control = Admitted {
                allow_actions: true,
                proposals: AtomicUsize::new(0),
            };
            let before = destination_requests.load(Ordering::SeqCst);
            let redirects_before = redirect_requests.load(Ordering::SeqCst);
            let activations_before = spa_activations.load(Ordering::SeqCst);
            let result = execute(
                &json!({
                    "goal":"Open Products",
                    "start_url":format!("{origin}{start_path}"),
                    "checks":checks,
                    "privacy":privacy,
                    "limits":{"max_seconds":20}
                }),
                Provider::Fixture,
                &control,
            );
            let observed_requests = destination_requests.load(Ordering::SeqCst);
            let observed_redirects = redirect_requests.load(Ordering::SeqCst);
            let proposals = control.proposals.load(Ordering::SeqCst);
            let activations = spa_activations.load(Ordering::SeqCst) - activations_before;
            let diagnostic = format!(
                "start_path={start_path} checks={checks} steps={} proposals={proposals} spa_activations={activations} reason={:?} evidence={:?}",
                result.usage["steps"], result.reason, result.evidence
            );
            assert_eq!(result.terminal, expected, "{diagnostic}");
            let steps = 1 + usize::from(matches!(start_path, "/spa-followup" | "/spa-replaced"));
            assert_eq!(result.usage["steps"], steps, "{diagnostic}");
            assert_eq!(proposals, steps + 1, "{diagnostic}");
            let spa = start_path.starts_with("/spa-");
            assert_eq!(
                observed_redirects,
                redirects_before + usize::from(start_path == "/redirect"),
                "{diagnostic}"
            );
            if start_path == "/redirect" {
                // Fail-closed shutdown may happen before Chrome follows the redirect.
                assert!(observed_requests <= before + 1, "{diagnostic}");
            } else {
                assert_eq!(
                    observed_requests,
                    before + usize::from(!spa),
                    "{diagnostic}"
                );
            }
            assert_eq!(activations, usize::from(spa), "{diagnostic}");
            if start_path == "/spa-unchanged" {
                assert_eq!(result.reason.as_deref(), Some("action_outcome_unknown"));
                let recovery = result.recovery.as_ref().expect("pending route proof");
                assert_eq!(recovery.dispatch, RecoveryDispatch::Completed);
                assert!(!recovery.continuation_available);
            }
            assert_eq!(result.artifacts.len(), usize::from(expected == "verified"));
            if expected == "verified" {
                let expected_url = if start_path == "/slow" {
                    &slow_destination
                } else if start_path == "/recover" {
                    &recovered_destination
                } else {
                    &destination
                };
                assert_eq!(result.last_url.as_deref(), Some(expected_url.as_str()));
                if start_path == "/recover" {
                    let recovery = result.recovery.expect("completed click recovery");
                    assert_eq!(recovery.dispatch, RecoveryDispatch::Completed);
                    assert_eq!(recovery.reconciliation, RecoveryReconciliation::Confirmed);
                    assert!(!recovery.continuation_available);
                    assert_eq!(recovery.next_action, RecoveryNextAction::InspectResult);
                    let proof = recovery.to_value()["proof"].clone();
                    assert_eq!(proof["operation"], "click");
                    assert_eq!(proof["proposal_binding"], "not_applicable");
                    assert_eq!(proof["input_phase"], "completed");
                    assert_eq!(proof["input_completion"], "acknowledged");
                    assert_eq!(proof["released_controls"], "acknowledged");
                    assert_eq!(proof["cdp"], "responsive_at_reconciliation");
                    assert_eq!(proof["origin_guard"], "verified_at_reconciliation");
                    assert_eq!(proof["effect_correlation"], "exact_native_route");
                    assert_eq!(proof["route_basis"], "pending_document_commit");
                    assert_eq!(proof["failure_code"], "network_settlement_timeout");
                    assert!(
                        result
                            .evidence
                            .iter()
                            .any(|entry| { entry == "recovery:confirmed_exact_route" })
                    );
                }
            } else if start_path == "/slow" {
                assert!(result.evidence.iter().any(|entry| {
                    entry == "browser:stage=action_settlement code=network_settlement_timeout"
                }));
            }
            if matches!(start_path, "/redirect" | "/spa-other") {
                assert_eq!(
                    result.reason.as_deref(),
                    Some("action_outcome_unknown"),
                    "{diagnostic}"
                );
                assert!(
                    result.evidence.iter().any(|entry| {
                        entry == "browser:stage=action_observation code=unexpected_url"
                    }),
                    "{diagnostic}"
                );
                let proof =
                    result.recovery.expect("unknown route proof").to_value()["proof"].clone();
                assert_eq!(proof["input_phase"], "completed");
                assert_eq!(proof["effect_correlation"], "unknown");
                assert_eq!(proof["cdp"], "unknown");
                assert_eq!(proof["origin_guard"], "configured");
            }
        }
        drop(stop);
        server.join().unwrap();
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn product_click_uses_one_ordinary_submit_and_keeps_scripted_click_blocked() {
        struct OrdinaryOnly {
            submissions: AtomicUsize,
            denials: AtomicUsize,
        }
        impl RunControl for OrdinaryOnly {
            fn cancelled(&self) -> bool {
                false
            }

            fn approve(&self, scope: Value) -> Result<(), &'static str> {
                if scope["kind"] == "alpha" {
                    return Ok(());
                }
                if scope["operation"] == "submit" && scope["classification"] == "ordinary" {
                    self.submissions.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                } else {
                    assert_eq!(scope["operation"], "click");
                    assert_eq!(scope["classification"], "unresolved");
                    self.denials.fetch_add(1, Ordering::SeqCst);
                    Err("task_scope_expansion_required")
                }
            }
        }

        for native in [true, false] {
            let fixture = if native {
                crate::matrix_fixtures::start_product("click").unwrap()
            } else {
                crate::matrix_fixtures::start("click").unwrap()
            };
            let control = OrdinaryOnly {
                submissions: AtomicUsize::new(0),
                denials: AtomicUsize::new(0),
            };
            let result = execute(&fixture_request(&fixture), Provider::Fixture, &control);
            let observed = fixture.oracle().unwrap();
            if native {
                assert_eq!(result.terminal, "verified", "{:?}", result.reason);
                assert_eq!(result.usage["steps"], 1);
                assert_eq!(control.submissions.load(Ordering::SeqCst), 1);
                assert_eq!(control.denials.load(Ordering::SeqCst), 0);
                assert_eq!(result.artifacts.len(), 1);
                assert_eq!(observed["success"], true);
                assert_eq!(
                    observed["observed"],
                    json!([{"name":"activate","query":null,"order":null}])
                );
            } else {
                assert_eq!(result.terminal, "blocked");
                assert_eq!(
                    result.reason.as_deref(),
                    Some("task_scope_expansion_required")
                );
                assert_eq!(result.usage["steps"], 0);
                assert_eq!(control.submissions.load(Ordering::SeqCst), 0);
                assert_eq!(control.denials.load(Ordering::SeqCst), 1);
                assert!(result.artifacts.is_empty());
                assert_eq!(observed["success"], false);
                assert_eq!(observed["observed"], json!([]));
            }
        }
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn native_counter_form_produces_three_ordinary_submits() {
        struct OrdinaryOnly(AtomicUsize);
        impl RunControl for OrdinaryOnly {
            fn cancelled(&self) -> bool {
                false
            }

            fn approve(&self, scope: Value) -> Result<(), &'static str> {
                if scope["kind"] == "alpha" {
                    return Ok(());
                }
                if scope["operation"] == "submit" && scope["classification"] == "ordinary" {
                    self.0.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                } else {
                    Err("unexpected_counter_action")
                }
            }
        }

        let fixture = crate::matrix_fixtures::start("counter").unwrap();
        let mut request = fixture_request(&fixture);
        let url = json!(format!("{}?control=native", fixture.url));
        request["start_url"] = url.clone();
        request["checks"][1]["expected"] = url;
        request["limits"]["max_steps"] = json!(3);
        let control = OrdinaryOnly(AtomicUsize::new(0));
        let result = execute(&request, Provider::Fixture, &control);
        assert_eq!(result.terminal, "verified", "{:?}", result.reason);
        assert_eq!(control.0.load(Ordering::SeqCst), 3);
        assert_eq!(result.usage["steps"], 3);
        let observed = fixture.oracle().unwrap();
        assert_eq!(observed["counter"], 3);
        assert_eq!(observed["observed"].as_array().unwrap().len(), 3);
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn budget_limit_reports_browser_steps_for_partial_native_counter() {
        let fixture = crate::matrix_fixtures::start("counter").unwrap();
        let mut request = fixture_request(&fixture);
        request["start_url"] = json!(format!("{}?control=native", fixture.url));
        request["checks"][1]["expected"] = request["start_url"].clone();
        request["limits"]["max_steps"] = json!(1);
        let control = Admitted {
            allow_actions: true,
            proposals: AtomicUsize::new(0),
        };
        let outcome = execute(&request, Provider::Fixture, &control);
        assert_eq!(outcome.terminal, "limit_exceeded", "{:?}", outcome.reason);
        assert_eq!(outcome.reason.as_deref(), Some("budget_limit"));
        assert_eq!(outcome.usage["steps"], 1);
        assert!(
            outcome
                .evidence
                .iter()
                .any(|e| e == "budget:exhausted=steps")
        );
        assert!(
            outcome
                .evidence
                .iter()
                .any(|e| e == "budget:steps wait=0 scroll=0 more_controls=0 browser_input=1")
        );
        assert!(outcome.evidence.iter().any(|e| e == "budget:progress unchanged=0 repeated_wait=0 repeated_scroll=0 repeated_browser_input=0 longest_unchanged=0"));
        assert_eq!(fixture.oracle().unwrap()["counter"], 1);
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn a_check_free_native_task_can_finish_without_verification() {
        let fixture = crate::matrix_fixtures::start("navigate").unwrap();
        let url = format!("{}details", fixture.url);
        let control = Admitted {
            allow_actions: true,
            proposals: AtomicUsize::new(0),
        };
        let request = json!({"goal":"Read the heading", "start_url":url});
        let result = execute(&request, Provider::Fixture, &control);
        assert!(fixture.verify().unwrap());
        assert_eq!(
            result.terminal, "completed_unverified",
            "{:?}",
            result.reason
        );
        assert_eq!(result.functional, "unverified");
        assert_eq!(result.usage["steps"], 0);
        assert_eq!(control.proposals.load(Ordering::SeqCst), 1);
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn requested_visual_diagnostics_remain_local_and_incomplete() {
        let fixture = crate::matrix_fixtures::start("click").unwrap();
        let control = Admitted {
            allow_actions: true,
            proposals: AtomicUsize::new(0),
        };
        let mut request = fixture_request(&fixture);
        request["visual"] = json!(true);
        request["viewports"] = json!([{"width":390,"height":844}]);
        let result = execute(&request, Provider::Fixture, &control);
        assert_eq!(result.terminal, "verified", "{:?}", result.reason);
        assert_eq!(result.visual_diagnostic, "incomplete");
        assert_eq!(result.artifacts.len(), 2);
        assert_eq!(result.artifacts[1].0, "application/json");
        let geometry: Value = serde_json::from_slice(&result.artifacts[1].1).unwrap();
        assert_eq!(geometry["viewport"], json!({"width":390,"height":844}));
        assert!(
            result
                .evidence
                .iter()
                .any(|item| item == "visual:unsafe_capture")
        );
    }
}
