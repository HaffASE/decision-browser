//! A decision may depend on text outside the control snapshot. Keep the
//! matching records separate from progress, generated fills and action IDs.
use super::{BrowserResult, MatrixPage, Value, destroyed_context, failure, json};

const COLLECT: &str = include_str!("../../assets/find_observation.js");

#[derive(Default)]
pub(super) struct Find {
    collect: Option<String>,
    observation: Option<Value>,
    binding: Option<Binding>,
    #[cfg(all(test, feature = "find-benchmark"))]
    pub(super) search_reads: usize,
    #[cfg(all(test, feature = "find-benchmark"))]
    pub(super) search_time: std::time::Duration,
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
                    "{COLLECT}({}, {}, hosts, {})",
                    json!(terms),
                    Self::find_viewport_only(),
                    crate::find_change_enabled("tables")
                )
            });
        }
    }

    // A closed shadow root is invisible to page JavaScript. CDP can distinguish
    // it from an ordinary parent without traversing or reading the closed tree.
    // Serialize only the bounded host set alongside the original JSON result.
    fn inspect_find_hosts(
        &mut self,
        expression: &str,
        deadline: std::time::Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<(Value, bool)> {
        #[cfg(all(test, feature = "find-benchmark"))]
        let started = std::time::Instant::now();
        let context = self.world.ok_or("snapshot required")?;
        let expression = format!(
            "(() => {{const hosts = new Set(); const value = {expression}; return [JSON.stringify(value), ...hosts]}})()"
        );
        let deadline = self.cdp.deadline.min(deadline);
        let response = self.cdp.call_until(
            "Runtime.evaluate",
            json!({"expression":expression, "contextId":context,
                "serializationOptions":{"serialization":"deep","maxDepth":2,
                    "additionalParameters":{"maxNodeDepth":0,"includeShadowTree":"none"}}}),
            Some(&self.session),
            deadline,
            guard,
        )?;
        if let Some(object) = response.pointer("/result/objectId").and_then(Value::as_str) {
            self.cdp.call_until(
                "Runtime.releaseObject",
                json!({"objectId":object}),
                Some(&self.session),
                deadline,
                guard,
            )?;
        }
        let (value, hosts) = response
            .pointer("/result/deepSerializedValue/value")
            .and_then(Value::as_array)
            .and_then(|items| items.split_first())
            .ok_or("observation_failed")?;
        let json = value["value"].as_str().ok_or("observation_failed")?;
        // Refuse even a structurally valid projection if this Chrome version's
        // shallow descriptors exceed the collector's shared metadata budget.
        let verified = hosts.iter().all(|host| {
            host["type"] == "node"
                && host["value"]["nodeType"] == 1
                && host.pointer("/value/shadowRoot") == Some(&Value::Null)
        }) && serde_json::to_vec(hosts)?.len() <= 32 * 1024;
        let value = serde_json::from_str(json)?;
        #[cfg(all(test, feature = "find-benchmark"))]
        {
            self.find.search_time += started.elapsed();
            self.find.search_reads += 1;
        }
        Ok((value, verified))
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
        let (mut pair, verified) =
            self.inspect_find_hosts(&expression, self.cdp.deadline, guard)?;
        let result = pair.get_mut("find").ok_or("observation_failed")?.take();
        // When ancestry is opaque, keep the ordinary screen. Never report a
        // complete miss or let an unverified caption into the model request.
        if verified && !result.is_null() {
            self.find.observation = Some(result);
        }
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
        // Collection may also truncate (for example an oversized record).
        // Only a prefix explicitly shortened by the provider budget can have
        // extra records on recheck without changing what the model would see.
        let trimmed = self.find.observation.as_ref().is_some_and(|original| {
            original["matches"].as_array().map(Vec::len) > shown["matches"].as_array().map(Vec::len)
        });
        let condition = format!(
            r#"(() => {{
                if (location.href !== {url}) return false;
                const shown = {shown};
                const current = {collect};
                const count = shown.matches.length;
                return current !== null && current.coverage === shown.coverage
                    && ({trimmed} || current.matches.length === count)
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
        #[cfg(all(test, feature = "find-benchmark"))]
        let started = std::time::Instant::now();
        if self.world != binding.world
            || self.world_loader != binding.loader
            || self.observed_url != binding.url
            || !self.navigation_frame_matches(self.cdp.deadline, guard)?
        {
            return Err(failure("document changed before input"));
        }
        #[cfg(all(test, feature = "find-benchmark"))]
        {
            // Count the find-only frame check as well as the JS scans.
            self.find.search_time += started.elapsed();
        }
        Ok(self.find.binding.as_ref().map(|b| b.condition.clone()))
    }

    pub(super) fn input_condition_holds(
        &mut self,
        condition: &str,
        deadline: std::time::Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        if self.find.binding.is_none() {
            return Ok(self.eval_until(condition, deadline, guard)? == true);
        }
        let (current, verified) = self.inspect_find_hosts(condition, deadline, guard)?;
        Ok(verified && current == true)
    }

    pub(crate) fn find_is_current(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let Some(condition) = self.find_condition(guard)? else {
            return Ok(true);
        };
        match self.input_condition_holds(&condition, self.cdp.deadline, guard) {
            Err(error) if destroyed_context(error.as_ref()) => Ok(false),
            result => result,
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
