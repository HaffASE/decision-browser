//! A group is an extra index in one provider request. It grants no permissions.
//! The runner consumes one ordinary action per snapshot, including the first.
use super::action_batches::Batch;
use super::{Action, ActionPrecondition, BrowserResult, MatrixPage, private_text, reject};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchMode {
    Off,
    Strict,
    Fields,
    Mixed,
}

impl BatchMode {
    pub(crate) fn parse(mode: &str) -> Option<Self> {
        match mode {
            "" | "off" => Some(Self::Off),
            "strict" => Some(Self::Strict),
            "fields" => Some(Self::Fields),
            "mixed" => Some(Self::Mixed),
            _ => None,
        }
    }

    pub(super) fn offers_groups(self) -> bool {
        matches!(self, Self::Fields | Self::Mixed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DecisionSource {
    Model,
    Local,
    Group,
}

struct Pending {
    plan: Batch,
    activity: u64,
    confirmed: usize,
}

#[derive(Default)]
pub(super) struct BatchRun {
    active: Option<Pending>,
    offered: usize,
    selected: usize,
    planned: usize,
    confirmed: usize,
    stopped: usize,
    stop: Option<&'static str>,
}

impl BatchRun {
    pub(super) fn active(&self) -> bool {
        self.active.is_some()
    }

    // Call only after all ordinary labels and the optional decision context
    // have settled. Dropping the group must leave the original request intact.
    pub(super) fn append_offer(
        &mut self,
        page: &mut MatrixPage,
        plan: Batch,
        labels: &mut Vec<String>,
        blocked: &[String],
        fits: impl FnOnce(&[String]) -> BrowserResult<bool>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<(Batch, u64)>> {
        let Some(activity) = page.batch_activity() else {
            return Ok(None);
        };
        labels.push(plan.label.clone());
        if private_text(&json!(labels), blocked).is_err()
            || !fits(labels)?
            || !page.capture_batch(&plan.targets, &plan.submit, &plan.values(), guard)?
            || page.batch_activity() != Some(activity)
        {
            labels.pop();
            return Ok(None);
        }
        self.offered += 1;
        Ok(Some((plan, activity)))
    }

    pub(super) fn start(&mut self, (plan, activity): (Batch, u64)) {
        self.selected += 1;
        self.planned += plan.targets.len();
        self.active = Some(Pending {
            plan,
            activity,
            confirmed: 0,
        });
    }

    pub(super) fn next(&self, snapshot: &Value, offered: &[Action]) -> Option<Action> {
        let group = self.active.as_ref()?;
        group.plan.next(snapshot, offered, group.confirmed)
    }

    pub(super) fn condition(&self) -> BrowserResult<ActionPrecondition> {
        let group = self.active.as_ref().ok_or("invalid_choice")?;
        Ok(ActionPrecondition::Batch {
            index: group.confirmed,
            activity: group.activity,
        })
    }

    pub(super) fn current(
        &self,
        page: &mut MatrixPage,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let Some(group) = &self.active else {
            return Ok(true);
        };
        let live = page.batch_is_current(group.confirmed, guard);
        // The probe can drain a navigation or lose the observer even if
        // evaluating in the original document subsequently fails.
        self.check_prefix_activity(page)?;
        Ok(live? && page.batch_activity() == Some(group.activity))
    }

    pub(super) fn check_prefix_activity(&self, page: &MatrixPage) -> BrowserResult<()> {
        if let Some(group) = &self.active
            && group.confirmed > 0
            && page.batch_activity() != Some(group.activity)
        {
            return reject("action_outcome_unknown");
        }
        Ok(())
    }

    // An input is still unobserved until BOTH the live projection and the
    // independent network barrier have completed, even for the final edit.
    pub(super) fn observe(
        &mut self,
        page: &mut MatrixPage,
        snapshot: &Value,
        verified: bool,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let Some(group) = self.active.as_mut() else {
            return Ok(true);
        };
        let completed = group.confirmed + 1;
        let live = page.verify_batch(completed, guard)?;
        if page.batch_activity() != Some(group.activity) {
            return reject("action_outcome_unknown");
        }
        if !live || !group.plan.matches(snapshot, completed) {
            return Ok(false);
        }
        group.confirmed = completed;
        self.confirmed += 1;
        #[cfg(test)]
        tests::inject_after_prefix(page, group)?;
        if completed == group.plan.targets.len() {
            self.active = None;
        } else if verified {
            self.stopped += 1;
            self.stop = Some("checks_passed");
            self.active = None;
        }
        Ok(true)
    }

    // A stale first target can consume the runner's existing one-shot retry.
    // No recovery path can reissue a confirmed prefix or resume the tail.
    pub(super) fn abandon_before_input(&mut self) -> bool {
        let Some(group) = &self.active else {
            return true;
        };
        if group.confirmed > 0 {
            return false;
        }
        self.active = None;
        self.stopped += 1;
        self.stop = Some("stale_before_input");
        true
    }

    // Never forward arbitrary diagnostics, target identifiers or page text.
    pub(super) fn stop_evidence(&self, terminal: &str, reason: Option<&str>) -> Option<String> {
        let code = if self.active() {
            match (terminal, reason) {
                ("outcome_unknown", _) => "outcome_unknown",
                ("cancelled", _) => "cancelled",
                ("limit_exceeded", _) => "limit_exceeded",
                ("verification_failed", _) => "postcondition_failed",
                (_, Some("admission_declined" | "declined")) => "declined",
                (_, Some("admission_expired")) => "expired",
                ("blocked", _) => "blocked",
                _ => "failed",
            }
        } else {
            self.stop?
        };
        Some(format!("batch_stop:reason={code}"))
    }

    pub(super) fn evidence(&self) -> Option<String> {
        (self.offered > 0).then(|| {
            format!(
                "batches:offered={} selected={} planned={} confirmed={} stopped={}",
                self.offered,
                self.selected,
                self.planned,
                self.confirmed,
                self.stopped + usize::from(self.active())
            )
        })
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static AFTER_ADMISSION_TRAFFIC: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests;
