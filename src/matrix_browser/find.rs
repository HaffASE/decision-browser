//! A decision may depend on text outside the control snapshot. Keep the
//! matching records separate from progress, generated fills and action IDs.
use super::{BrowserResult, MatrixPage, Value, destroyed_context, failure, json};

const COLLECT: &str = include_str!("../../assets/find_observation.js");

#[derive(Default)]
pub(super) struct Find {
    collect: Option<String>,
    observation: Option<Value>,
    binding: Option<Binding>,
}

// Approval can refresh the observation without changing which facts the model
// actually saw. Retain the original projection until the runner starts a decision.
struct Binding {
    world: Option<i64>,
    loader: Option<String>,
    url: String,
    condition: String,
}

impl MatrixPage {
    pub(crate) fn find_viewport_only() -> bool {
        #[cfg(feature = "find-benchmark")]
        {
            std::env::var("DECISION_BROWSER_FIND_ARM").as_deref() == Ok("B")
        }
        #[cfg(not(feature = "find-benchmark"))]
        false
    }

    pub(crate) fn enable_find(&mut self, terms: &[String]) {
        if !terms.is_empty() {
            self.find.collect.get_or_insert_with(|| {
                format!(
                    "{COLLECT}({}, {})",
                    json!(terms),
                    Self::find_viewport_only()
                )
            });
        }
    }

    pub(super) fn observe_with_find(
        &mut self,
        base: &str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        self.find.observation = None;
        let Some(collect) = &self.find.collect else {
            return self.eval_until(base, self.cdp.deadline, guard);
        };
        // Both expressions run synchronously in the same isolated world.
        let expression = format!("({{snapshot:{base},find:{collect}}})");
        let mut pair = self.eval_until(&expression, self.cdp.deadline, guard)?;
        self.find.observation = Some(pair.get_mut("find").ok_or("observation_failed")?.take());
        Ok(pair.get_mut("snapshot").ok_or("observation_failed")?.take())
    }

    pub(crate) fn find_observation(&self) -> Option<&Value> {
        self.find.observation.as_ref()
    }

    pub(crate) fn clear_find_binding(&mut self) {
        self.find.binding = None;
    }

    pub(crate) fn bind_find(&mut self, shown: &Value) {
        let Some(collect) = self.find.collect.as_deref() else {
            return;
        };
        // Compare the exact prefix that fit the original request, even after
        // the provider has consumed part of the remaining budget. Neither
        // dropped records nor the local privacy margins are model evidence.
        let url = json!(self.observed_url);
        let condition = format!(
            r#"(() => {{
                if (location.href !== {url}) return false;
                const shown = {shown};
                const current = {collect};
                const count = shown.matches.length;
                return current.coverage === shown.coverage
                    && (current.truncated || current.matches.length > count) === shown.truncated
                    && shown.matches.every((item, i) => current.matches[i]?.kind === item.kind
                        && current.matches[i].text === item.text);
            }})()"#
        );
        self.find.binding = Some(Binding {
            world: self.world,
            loader: self.world_loader.clone(),
            url: self.observed_url.clone(),
            condition,
        });
    }

    // The renderer can reuse an execution context ID across navigations.
    // Reject a changed document before sending the comparison into that world.
    pub(super) fn find_condition(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<String>> {
        let Some(binding) = &self.find.binding else {
            return Ok(None);
        };
        guard()?;
        if self.world != binding.world
            || self.world_loader != binding.loader
            || self.observed_url != binding.url
            || !self.navigation_frame_matches(self.cdp.deadline, guard)?
        {
            return Err(failure("document changed before input"));
        }
        Ok(self.find.binding.as_ref().map(|b| b.condition.clone()))
    }

    pub(crate) fn find_is_current(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let Some(condition) = self.find_condition(guard)? else {
            return Ok(true);
        };
        match self.eval_until(&condition, self.cdp.deadline, guard) {
            Err(error) if destroyed_context(error.as_ref()) => Ok(false),
            result => Ok(result? == true),
        }
    }

    pub(super) fn check_find_binding(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        if !self.find_is_current(guard)? {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(())
    }
}
