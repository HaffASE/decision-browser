//! A group only names edits already offered as individual actions. Its binding
//! is checked alongside the driver's private form and document projection.
use super::preparation::{choice_names, ordinary, positive, trusted_body};
use super::{Action, BatchMode, native_checkbox_state};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

const MAX_EDITS: usize = 5;

pub(super) struct Batch {
    pub(super) targets: Vec<String>,
    pub(super) submit: String,
    pub(super) label: String,
    edits: Vec<Edit>,
    url: String,
    form: u64,
    controls: Vec<Value>,
}

struct Edit {
    operation: &'static str,
    value: Option<String>,
    expected: String,
    label: String,
}

impl Edit {
    fn action(&self, id: &str, available: &[Action]) -> Option<Action> {
        only(available.iter().filter(|action| {
            action.target == id
                && action.operation == self.operation
                && action.value == self.value
                && action.preparation_label.is_none()
        }))
        .cloned()
    }
}

fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn safe_label(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 100
        && text.trim() == text
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || " _-./()".contains(c))
}

fn filters(text: &str) -> Option<HashMap<&str, &str>> {
    let mut result = HashMap::new();
    for clause in text.split(", ") {
        let (name, value) = clause.split_once('=')?;
        if !safe_label(name)
            || !safe_label(value)
            || !positive(clause)
            || result.insert(name, value).is_some()
        {
            return None;
        }
    }
    Some(result)
}

fn filter_edit(choice: &Value, name: &str, value: &str) -> Option<Option<Edit>> {
    if choice["disabled"] == true || choice["readonly"] == true || choice["editable"] == true {
        return None;
    }
    if let Some(checked) = native_checkbox_state(choice) {
        let desired = match value {
            "on" => true,
            "off" => false,
            _ => return None,
        };
        let verb = if desired { "Check" } else { "Uncheck" };
        return Some((checked != desired).then(|| Edit {
            operation: "click",
            value: None,
            expected: desired.to_string(),
            label: format!("{verb} {name:?}"),
        }));
    }
    if choice["tag"] != "SELECT"
        || choice["operation"] != "select"
        || choice["multiple"] == true
        || matches!(value, "on" | "off")
    {
        return None;
    }
    let options = choice["options"].as_array()?;
    let desired = only(options.iter().filter(|o| o["label"] == value))?;
    let key = desired["value"].as_str()?;
    if key.is_empty()
        || desired["disabled"] != false
        || options.iter().filter(|o| o["value"] == key).count() != 1
    {
        return None;
    }
    Some((choice["current"].as_str()? != key).then(|| Edit {
        operation: "select",
        value: Some(key.to_owned()),
        expected: key.to_owned(),
        label: format!("Select {value:?} for {name:?}"),
    }))
}

fn supplied_edit(
    choice: &Value,
    name: &str,
    values: &Map<String, Value>,
    names: &HashMap<&str, usize>,
) -> Option<Option<Edit>> {
    if choice["operation"] != "fill"
        || choice["missingRequiredValue"] != true
        || choice["current"] != ""
    {
        return Some(None);
    }
    let keys = choice_names(choice)
        .into_iter()
        .filter(|key| values.contains_key(*key))
        .collect::<HashSet<_>>();
    if keys.is_empty() {
        return Some(None);
    }
    let key = only(keys.into_iter())?;
    let value = values[key].as_str()?;
    let textarea = choice["tag"] == "TEXTAREA";
    if names.get(key) != Some(&1)
        || value.is_empty()
        || value.encode_utf16().count() > 4000
        || value.contains(['\0', '\r'])
        || (!textarea && value.contains('\n'))
        || !(textarea
            || choice["tag"] == "INPUT"
                && matches!(
                    choice["inputType"].as_str()?,
                    "text" | "email" | "tel" | "search" | "url"
                ))
    {
        return None;
    }
    Some(Some(Edit {
        operation: "fill",
        value: Some(value.to_owned()),
        expected: value.to_owned(),
        label: format!("Fill {name:?}"),
    }))
}

fn complete(snapshot: &Value) -> bool {
    snapshot["oversized"] == false
        && snapshot["depthTruncated"] == false
        && snapshot["textTruncated"] == false
}

// formOwner is local to one snapshot. The driver independently binds every
// formState row by DOM identity and checks the exact expected prefix, including
// hidden controls. Compare all remaining visible semantics, even of neighbours.
fn controls(snapshot: &Value, form: u64) -> Option<Vec<Value>> {
    let mut result = snapshot["choices"].as_array()?.clone();
    let mut ids = HashSet::new();
    let mut owner = None;
    let mut state = None;
    for (choice, original) in result.iter_mut().zip(snapshot["choices"].as_array()?) {
        if !ids.insert(original["id"].as_str()?) {
            return None;
        }
        let number = choice.as_object_mut()?.remove("formOwner");
        if choice["nativeFormId"] == form {
            let number = number?.as_u64()?;
            let rows = original["effect"]["formState"].as_array()?;
            if owner.replace(number).is_some_and(|old| old != number)
                || state.replace(rows).is_some_and(|old| old != rows)
                || original["effect"]["sensitiveForm"] != false
                || original["effect"]["oversized"] != false
            {
                return None;
            }
            choice["effect"].as_object_mut()?.remove("formState");
        }
    }
    Some(result)
}

impl Batch {
    pub(super) fn values(&self) -> Vec<Option<&str>> {
        self.edits
            .iter()
            .map(|edit| edit.value.as_deref())
            .collect()
    }

    pub(super) fn offer(
        mode: BatchMode,
        goal: &str,
        snapshot: &Value,
        values: &Map<String, Value>,
        available: &[Action],
    ) -> Option<Self> {
        if !mode.offers_groups()
            || !complete(snapshot)
            || available.iter().any(|a| a.operation == "more_controls")
        {
            return None;
        }
        let body = trusted_body(goal, values)?;

        let mut wanted = if body
            .get(.."Set filters".len())
            .is_some_and(|p| p.eq_ignore_ascii_case("Set filters"))
        {
            if mode != BatchMode::Mixed {
                return None;
            }
            Some(filters(
                body.get("Set filters".len()..)?.strip_prefix(": ")?,
            )?)
        } else {
            None
        };
        let choices = snapshot["choices"].as_array()?;
        let button = only(choices.iter().filter(|c| {
            matches!(c["inputType"].as_str(), Some("submit" | "image"))
                && c["effect"]["destination"].is_array()
        }))?;
        if button["validatingSubmit"] != true
            || button["operation"] != "click"
            || !matches!(button["tag"].as_str(), Some("BUTTON" | "INPUT"))
        {
            return None;
        }
        let form = button["nativeFormId"].as_u64()?;
        let submit = button["id"].as_str()?.to_owned();
        let controls = controls(snapshot, form)?;
        let mut names = HashMap::new();
        for choice in choices {
            for name in choice_names(choice).into_iter().collect::<HashSet<_>>() {
                *names.entry(name).or_default() += 1;
            }
        }
        let mut edits = Vec::new();
        let mut targets = Vec::new();
        for choice in choices {
            let name = choice["label"].as_str()?;
            let edit = if let Some(wanted) = &mut wanted {
                let Some(value) = wanted.remove(name) else {
                    continue;
                };
                if choice["nativeFormId"] != form || names.get(name) != Some(&1) {
                    return None;
                }
                filter_edit(choice, name, value)?
            } else {
                supplied_edit(choice, name, values, &names)?
            };
            let Some(edit) = edit else {
                continue;
            };
            if choice["nativeFormId"] != form
                || !safe_label(name)
                || names.get(name) != Some(&1)
                || choice["editable"] == true
                || choice["disabled"] == true
                || choice["readonly"] == true
            {
                return None;
            }
            let id = choice["id"].as_str()?;
            // A select is eligible only when its one available nonempty
            // alternative is precisely the setting named by the request.
            if edit.operation == "select"
                && available
                    .iter()
                    .filter(|a| a.operation == "select" && a.target == id)
                    .count()
                    != 1
            {
                return None;
            }
            if !ordinary(snapshot, &edit.action(id, available)?) {
                return None;
            }
            if edits.len() < MAX_EDITS {
                targets.push(id.to_owned());
                edits.push(edit);
            }
        }
        if edits.len() < 2 || wanted.is_some_and(|left| !left.is_empty()) {
            return None;
        }
        let label = format!(
            "Batch {} without submitting: {}",
            edits.len(),
            edits
                .iter()
                .map(|edit| edit.label.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        );
        let group = Self {
            targets,
            submit,
            label,
            edits,
            form,
            controls,
            url: snapshot["url"].as_str()?.to_owned(),
        };
        group.button_offered(snapshot, available).then_some(group)
    }

    fn button_offered(&self, snapshot: &Value, available: &[Action]) -> bool {
        // A Prepare alias exists only for an ordinary validating button. It
        // proves presence of that button, never permission to activate it.
        let Some(action) = only(available.iter().filter(|a| {
            a.preparation_label.is_some() || a.operation == "submit" && a.target == self.submit
        })) else {
            return false;
        };
        if action.preparation_label.is_none() {
            return ordinary(snapshot, action);
        }
        let Some(choices) = snapshot["choices"].as_array() else {
            return false;
        };
        let first = choices.iter().find(|control| {
            control["nativeFormId"] == self.form
                && control["missingRequiredValue"] == true
                && available.iter().any(|a| {
                    a.operation == "fill"
                        && a.preparation_label.is_none()
                        && a.target == control["id"]
                        && a.value.as_deref().is_some_and(|v| !v.is_empty())
                })
        });
        first.is_some_and(|c| c["id"] == action.target)
            && action.operation == "fill"
            && available.iter().any(|a| {
                a.operation == "fill"
                    && a.target == action.target
                    && a.preparation_label.is_none()
                    && a.value == action.value
            })
            && ordinary(snapshot, action)
    }

    pub(super) fn next(
        &self,
        snapshot: &Value,
        available: &[Action],
        index: usize,
    ) -> Option<Action> {
        if !self.matches(snapshot, index) || !self.button_offered(snapshot, available) {
            return None;
        }
        let action = self
            .edits
            .get(index)?
            .action(&self.targets[index], available)?;
        ordinary(snapshot, &action).then_some(action)
    }

    pub(super) fn matches(&self, snapshot: &Value, completed: usize) -> bool {
        if !complete(snapshot) || snapshot["url"] != self.url || completed > self.edits.len() {
            return false;
        }
        let Some(mut observed) = controls(snapshot, self.form) else {
            return false;
        };
        if self.controls.len() != observed.len() {
            return false;
        }
        for (original, current) in self.controls.iter().zip(&mut observed) {
            if let Some(i) = self.targets[..completed]
                .iter()
                .position(|id| original["id"] == *id)
            {
                if current["current"] != self.edits[i].expected
                    || current["nativeInvalid"] == true
                    || current["missingRequiredValue"] == true
                {
                    return false;
                }
                current["current"] = original["current"].clone();
                for key in ["nativeInvalid", "missingRequiredValue"] {
                    if let Some(old) = original.get(key) {
                        current[key] = old.clone();
                    }
                }
            }
            if original != current {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests;
