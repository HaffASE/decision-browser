//! Opt-in experiment, downstream of all ordinary menu and history decisions.
use super::{Action, Classification, LinkWait, classify, link_caption, private_text, validate_url};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    A,
    Shadow,
    B1,
}

pub(crate) struct Measurement {
    pub(crate) baseline: Vec<u8>,
    pub(crate) candidate: Option<Vec<u8>>,
    pub(crate) reason: &'static str,
    pub(crate) mode: Mode,
}

impl Measurement {
    pub(crate) fn eligible(&self) -> bool {
        self.reason == "eligible"
    }

    pub(crate) fn selected(&self) -> &[u8] {
        if self.mode == Mode::B1 && self.eligible() {
            self.candidate.as_deref().expect("eligible candidate")
        } else {
            &self.baseline
        }
    }
}

// Keep only fixed-size fingerprints in memory between two decisions. The source
// observation can never supply a missing line or action to the current request.
type Fingerprint = [u8; 32];

pub(super) struct Basis {
    block: Fingerprint,
    url: Fingerprint,
    document: Option<Fingerprint>,
}

impl Basis {
    pub(super) fn dispatched(
        mut self,
        operation: &str,
        link: Option<LinkWait<'_>>,
    ) -> Option<Self> {
        match (operation, link) {
            ("wait" | "scroll", None) => {}
            ("click", Some(LinkWait::Navigation(destination))) => {
                self.url = Sha256::digest(destination).into();
                self.document = None;
            }
            _ => return None,
        }
        Some(self)
    }

    fn matches(&self, current: &Self) -> bool {
        self.block == current.block
            && self.url == current.url
            && (self.document.is_none() || self.document == current.document)
    }
}

pub(super) struct Observation<'a> {
    pub snapshot: &'a Value,
    pub context: Option<(i64, &'a str)>,
    pub offered: &'a [Action],
    pub labels: &'a [String],
    pub blocked: &'a [String],
}

struct Prefix {
    block: Fingerprint,
    replacement: String,
}

fn ordinary_link(choice: &Value, document: &reqwest::Url) -> bool {
    let effect = &choice["effect"];
    let Some(href) = effect["href"].as_str() else {
        return false;
    };
    let Some(signals) = effect["signals"].as_array() else {
        return false;
    };
    let Some(mut signals) = signals
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    // Match proposal's observable effect even when signals omit the label.
    let Some(label) = choice["label"].as_str() else {
        return false;
    };
    signals.push(label.to_owned());
    choice["tag"] == "A"
        && choice["operation"] == "click"
        && choice["role"] == ""
        && choice["editable"] == false
        && choice["formOwner"].is_null()
        && choice["href"] == href
        && matches!(effect["linkTarget"].as_str(), Some("" | "_self"))
        && effect["download"] == false
        && effect["sensitiveForm"] == false
        && effect["oversized"] == false
        && effect["navigationToggle"].is_null()
        && effect["formState"].as_array().is_some_and(Vec::is_empty)
        && effect["formContext"] == ""
        && effect["destination"].is_null()
        && effect["submitter"].is_null()
        && [
            "checked", "selected", "expanded", "pressed", "disabled", "readonly",
        ]
        .iter()
        .all(|key| effect["ariaState"][key].is_null())
        && validate_url(href).is_ok_and(|target| target.origin() == document.origin())
        && classify(href, &signals, false) == Classification::Ordinary
}

fn prefix(snapshot: &Value, offered: &[Action], labels: &[String]) -> Option<Prefix> {
    let text = snapshot["text"].as_str()?;
    let choices = snapshot["choices"].as_array()?;
    let document = validate_url(snapshot["url"].as_str()?).ok()?;
    if !["oversized", "textTruncated", "depthTruncated"]
        .iter()
        .all(|field| snapshot[field] == false)
        || !snapshot["scroll"]["x"].is_number()
        || !snapshot["scroll"]["y"].is_number()
        || text.contains("[First ")
        || labels.iter().any(|label| label.contains("[First "))
        || offered.len() != labels.len()
        || choices.len() > offered.len()
        || !offered[choices.len()..]
            .iter()
            .all(|a| matches!(a.operation.as_str(), "wait" | "scroll" | "done" | "unable"))
    {
        return None;
    }
    let mut ids = HashSet::new();
    let mut unique = HashSet::new();
    let mut lines = text.split('\n');
    let mut count = 0;
    let mut bytes = 0;
    let mut block = Sha256::new();
    // In the navigation-only menu each raw choice maps to one offered action,
    // in order. Reject omitted targets or paginated controls.
    for (i, choice) in choices.iter().enumerate() {
        let action = &offered[i];
        let label = choice["label"].as_str()?;
        if action.target.is_empty()
            || choice["id"] != action.target
            || !ids.insert(&action.target)
            || !unique.insert(label)
            || action.description != labels[i]
            || action.preparation_label.is_some()
        {
            return None;
        }
        if action.is_reveal() && choice["operation"] == "scroll" {
            // The isolated observer emits only id, operation and label for
            // distant links. Never treat a hidden control as a plain scroll.
            if choice.as_object()?.len() != 3
                || action
                    .target
                    .strip_prefix("scroll-e")?
                    .parse::<u64>()
                    .ok()?
                    == 0
                || label.is_empty()
            {
                return None;
            }
            continue;
        }
        if action.operation != "click" || !ordinary_link(choice, &document) {
            return None;
        }
        if count != i || lines.next() != Some(label) {
            continue;
        }
        // Only verbatim quoted text is invertible without an escape parser.
        if label.trim().is_empty()
            || format!("{label:?}") != format!("\"{label}\"")
            || labels[i] != format!("Click \"{label}\"{}", link_caption(choice, Some(&document)))
        {
            return None;
        }
        count += 1;
        bytes += label.len();
        if count > 32 || bytes > 4096 {
            return None;
        }
        block.update(label.as_bytes());
        block.update([0]);
        block.update(choice["effect"]["href"].as_str()?.as_bytes());
        block.update([0]);
    }
    if count < 5 || bytes < 250 {
        return None;
    }
    let suffix = text.get(bytes + count..)?;
    if suffix.trim().is_empty() {
        return None;
    }
    let prefix_labels: HashSet<_> = text.split('\n').take(count).collect();
    if suffix.split('\n').any(|line| prefix_labels.contains(line)) {
        return None;
    }
    Some(Prefix {
        block: block.finalize().into(),
        replacement: format!(
            "[First {count} lines match the labels of the first {count} actions, in order]\n{suffix}"
        ),
    })
}

fn worthwhile(a: usize, b: usize) -> bool {
    let saved = a.saturating_sub(b);
    saved >= 128 && saved >= a.saturating_mul(3).div_ceil(100)
}

pub(super) struct Prepared {
    pub state: Value,
    pub measurement: Option<Measurement>,
    pub basis: Option<Basis>,
}

pub(super) fn prepare(
    mode: Mode,
    observation: Option<Observation<'_>>,
    previous: Option<Basis>,
    state: Value,
    remaining_input: usize,
    encode: impl Fn(&Value) -> Option<Vec<u8>>,
) -> Prepared {
    let mut output = Prepared {
        state,
        measurement: None,
        basis: None,
    };
    if mode == Mode::A {
        return output;
    }
    let Some(baseline) = encode(&output.state) else {
        return output;
    };
    let measurement = output.measurement.insert(Measurement {
        baseline,
        candidate: None,
        mode,
        reason: "ineligible",
    });
    if measurement.baseline.len() > remaining_input {
        return output;
    }
    let Some(obs) = observation else {
        return output;
    };
    let Some((world, loader)) = obs.context.filter(|(_, loader)| !loader.is_empty()) else {
        return output;
    };
    if output.state["page"]["text"] != obs.snapshot["text"]
        || output.state["page"]["url"] != obs.snapshot["url"]
    {
        return output;
    }
    let Some(prefix) = prefix(obs.snapshot, obs.offered, obs.labels) else {
        return output;
    };
    let current = Basis {
        block: prefix.block,
        url: Sha256::digest(obs.snapshot["url"].as_str().expect("validated URL")).into(),
        document: Some(
            Sha256::new()
                .chain_update(world.to_le_bytes())
                .chain_update(loader)
                .finalize()
                .into(),
        ),
    };
    let matched = previous.is_some_and(|prior| prior.matches(&current));
    output.basis = Some(current);
    let mut candidate = output.state.clone();
    candidate["page"]["text"] = Value::String(prefix.replacement);
    if private_text(&candidate, obs.blocked).is_err() {
        return output;
    }
    let Some(bytes) = encode(&candidate) else {
        return output;
    };
    if !worthwhile(measurement.baseline.len(), bytes.len()) {
        measurement.reason = "too_small";
        return output;
    }
    measurement.reason = if matched { "eligible" } else { "no_match" };
    measurement.candidate = Some(bytes);
    if matched && mode == Mode::B1 {
        output.state = candidate;
    }
    output
}

#[cfg(test)]
mod tests;
