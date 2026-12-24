//! A host-owned, single-write contract. No request, page or provider supplies
//! a verifier, a command, an endpoint, or an assertion of success.
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Bind only a known request (including URL, operation and page checks) to
/// an exclusively owned resource. Never issue the same operation twice.
pub trait VerificationHost {
    fn begin(&mut self, run_id: &str, request: &Value) -> Option<BusinessPlan>;
}

#[derive(Clone, PartialEq, Debug)]
pub struct Snapshot {
    pub rows: BTreeMap<String, Value>,
    /// Complete ordered journal, including rejected calls and no-ops.
    pub history: Vec<Value>,
}

pub struct PlannedAction {
    pub operation: String,
    pub name: String,
    pub value: Option<String>,
}

/// The last action is the only write. Earlier actions must be known by the
/// host to be non-persistent. This adapter supports isolated status records.
pub struct BusinessPlan {
    pub steps: Vec<PlannedAction>,
    pub before: Snapshot,
    pub target: String,
    pub field: String,
    pub value: Value,
    /// Check ownership and revision again before each proposal and input.
    pub unchanged: Box<dyn Fn() -> bool + Send>,
    /// Close the observation window and drain pending work. Return None for
    /// incomplete snapshots, concurrent writers or uncertain attribution.
    pub finish: Box<dyn FnOnce() -> Option<Snapshot> + Send>,
}

pub(crate) struct Operation {
    plan: BusinessPlan,
    next: usize,
}

impl Operation {
    pub(crate) fn new(plan: BusinessPlan) -> Option<Self> {
        let old = plan.before.rows.get(&plan.target)?.get(&plan.field)?;
        if old == &plan.value
            || plan.steps.is_empty()
            || plan.steps.iter().any(|s| {
                s.name.is_empty()
                    || !matches!(
                        (s.operation.as_str(), s.value.as_deref()),
                        ("click", None) | ("select", Some(_))
                    )
            })
        {
            return None;
        }
        Some(Self { plan, next: 0 })
    }

    pub(crate) fn spent(&self) -> bool {
        self.next == self.plan.steps.len()
    }

    // A label is not an authority. The host binds the exact resource and
    // revision; the browser revalidates the complete control snapshot at input.
    pub(crate) fn matches(
        &self,
        snapshot: &Value,
        op: &str,
        target: &str,
        value: Option<&str>,
    ) -> bool {
        let Some(step) = self.plan.steps.get(self.next) else {
            return false;
        };
        if step.operation != op || step.value.as_deref() != value {
            return false;
        }
        let choices = snapshot["choices"].as_array().into_iter().flatten();
        let mut found = choices
            .clone()
            .filter(|c| c["operation"] == op && c["label"] == step.name);
        if !found.next().is_some_and(|c| c["id"] == target) || found.next().is_some() {
            return false;
        }
        // A re-render may silently reset the draft before the save click.
        self.plan.steps[..self.next]
            .iter()
            .filter(|s| s.operation == "select")
            .all(|s| {
                let mut matches = choices
                    .clone()
                    .filter(|c| c["operation"] == "select" && c["label"] == s.name);
                matches
                    .next()
                    .is_some_and(|c| c["current"].as_str() == s.value.as_deref())
                    && matches.next().is_none()
            })
    }

    pub(crate) fn current(&self) -> bool {
        !self.spent() && (self.plan.unchanged)()
    }

    /// Only the task worker owns this cursor. Exclusive borrow consumes a
    /// permit before the browser call, even on lost replies or a panic.
    pub(crate) fn reserve(
        &mut self,
        snapshot: &Value,
        op: &str,
        target: &str,
        value: Option<&str>,
    ) -> bool {
        if !self.matches(snapshot, op, target, value) || !self.current() {
            return false;
        }
        self.next += 1;
        true
    }

    pub(crate) fn close(self) -> Findings {
        let dispatched = self.spent();
        let BusinessPlan {
            before,
            target,
            field,
            value,
            unchanged,
            finish,
            ..
        } = self.plan;
        drop(unchanged);
        let Some(after) = finish() else {
            return Findings::unavailable();
        };
        let mut expected = before.rows;
        let row = expected.get_mut(&target).expect("validated row");
        let old = row[&field].take();
        row[&field] = value.clone();
        let log = after.history.strip_prefix(before.history.as_slice());
        let event = json!({"seq":before.history.len()+1,"id":target,"status":value,
            "result":"ok","operations":[{"id":target,"before":old,"after":value,
            "source":"direct","result":"changed"}]});
        let data = after.rows == expected;
        let history = dispatched && log == Some([event].as_slice());
        let mut reasons = Vec::new();
        if !data {
            reasons.push("unexpected_row_change")
        }
        if !history {
            reasons.push(match log {
                None => "journal_rewritten",
                Some([]) => "missing_write",
                Some([entry])
                    if entry["id"] != target || entry["operations"][0]["id"] != target =>
                {
                    "wrong_destination"
                }
                Some([entry])
                    if entry["operations"]
                        .as_array()
                        .is_some_and(|ops| ops.len() > 1) =>
                {
                    "extra_operation"
                }
                Some([_]) => "unexpected_operation",
                _ => "duplicate_write",
            });
        }
        Findings {
            data: Some(data),
            history: Some(history),
            reasons,
        }
    }
}

#[derive(Default)]
pub(crate) struct Findings {
    data: Option<bool>,
    history: Option<bool>,
    reasons: Vec<&'static str>,
}

impl Findings {
    pub(crate) fn unavailable() -> Self {
        Self {
            reasons: vec!["observer_unavailable"],
            ..Self::default()
        }
    }
}

pub(crate) fn pending(goal: &str) -> Value {
    let status = if goal == "page" {
        "not_applicable"
    } else {
        "unknown"
    };
    json!({"version":2,"goal":goal,"page_checks":"not_run","data":status,
        "history":status,"external_effect":"unknown","reasons":[]})
}

fn status(check: Option<bool>) -> &'static str {
    match check {
        Some(true) => "verified",
        Some(false) => "failed",
        None => "unknown",
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) enum PageEvidence {
    #[default]
    NotRun,
    Mismatch,
    Passed(usize),
}

/// Final publication, after worker cleanup, admission, and the artifact gate.
/// Technical failures take precedence over a positive observation.
pub(crate) fn publish(
    result: &mut Value,
    observation: PageEvidence,
    published: bool,
    mut findings: Findings,
) {
    let complete = matches!(
        result["terminal"].as_str(),
        Some("verified" | "verification_failed" | "completed_unverified")
    );
    let page = match observation {
        PageEvidence::Passed(n) if n > 0 && published => Some(true),
        PageEvidence::Mismatch => Some(false),
        _ => None,
    };
    let v = &mut result["verification"];
    v["page_checks"] = json!(match observation {
        PageEvidence::NotRun => "not_run",
        _ if page == Some(true) => "verified",
        _ => "not_established",
    });
    let effect = match (findings.data, findings.history) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    };
    let required = match v["goal"].as_str() {
        Some("business") => {
            v["data"] = json!(status(findings.data));
            v["history"] = json!(status(findings.history));
            v["external_effect"] = json!(status(effect));
            effect
        }
        Some("page") => Some(true),
        _ => None,
    };
    if page == Some(false) {
        findings.reasons.push("page_mismatch")
    }
    if required.is_none() || page.is_none() {
        findings.reasons.push("missing_evidence")
    }
    v["reasons"] = json!(findings.reasons);
    if !complete {
        return;
    }
    let (terminal, functional) = match (page, required) {
        (Some(false), _) | (_, Some(false)) => ("verification_failed", "failed"),
        (Some(true), Some(true)) => ("verified", "verified"),
        _ => ("completed_unverified", "unverified"),
    };
    result["terminal"] = json!(terminal);
    result["functional"] = json!(functional);
    result["reason"] = if terminal == "verified" {
        Value::Null
    } else {
        json!(terminal)
    };
}

#[cfg(test)]
mod tests;
