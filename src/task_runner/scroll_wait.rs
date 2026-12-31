//! Recovery is based on observed wheel movement. It never dispatches input.
use super::{Action, BrowserStep, Value};

struct Position {
    world: i64,
    loader: String,
    url: String,
    y: f64,
}

pub(super) struct Scroll {
    direction: &'static str,
    recovery: Option<Recovery>,
}

enum Recovery {
    First,
    Continued,
    Repeated,
}

#[derive(Default)]
pub(super) struct Progress {
    previous: Option<Position>,
    pub(super) latest: Option<Scroll>,
}

impl Progress {
    pub(super) fn observe(
        &mut self,
        snapshot: &Value,
        context: Option<(i64, &str)>,
        step: Option<BrowserStep>,
        waits: u64,
        unchanged: bool,
    ) {
        if unchanged && matches!(step, Some(BrowserStep::Wait)) {
            return;
        }
        let (Some((world, loader)), Some(url), Some(y)) = (
            context,
            snapshot["url"].as_str(),
            snapshot["scroll"]["y"].as_f64(),
        ) else {
            *self = Self::default();
            return;
        };
        let previous = self.previous.replace(Position {
            world,
            loader: loader.to_owned(),
            url: url.to_owned(),
            y,
        });
        let last = self.latest.take();
        if let Some(BrowserStep::Scroll(Some(direction))) = step
            && let Some(start) = previous
            && (world, loader, url) == (start.world, start.loader.as_str(), start.url.as_str())
            && match direction {
                "down" => y > start.y,
                "up" => y < start.y,
                _ => false,
            }
        {
            let recovering = last.as_ref().is_some_and(|s| s.recovery.is_some());
            if recovering && last.is_some_and(|s| s.direction != direction) {
                // Do not encourage oscillation on a reversal.
                return;
            }
            let recovery = match (recovering, waits >= 2) {
                (false, false) => None,
                (false, true) => Some(Recovery::First),
                (true, false) => Some(Recovery::Continued),
                (true, true) => Some(Recovery::Repeated),
            };
            self.latest = Some(Scroll {
                direction,
                recovery,
            });
        }
    }
}

impl Scroll {
    // The first idle WAIT after an advancing scroll is still available.
    // Never suppress WAIT just because a scroll in the opposite direction exists.
    pub(super) fn can_continue(&self, offered: &[Action]) -> bool {
        matches!(
            self.recovery,
            Some(Recovery::Continued | Recovery::Repeated)
        ) && offered
            .iter()
            .any(|a| a.operation == "scroll" && a.value.as_deref() == Some(self.direction))
    }

    pub(super) fn hint(
        &self,
        offered: &[Action],
        matches: bool,
        remaining: u64,
    ) -> Option<(usize, String)> {
        // A scroll can reveal the answer, but a selection needs another decision.
        if remaining <= 1 {
            return None;
        }
        let index = offered
            .iter()
            .position(|a| a.operation == "scroll" && a.value.as_deref() == Some(self.direction))?;
        let condition = if matches {
            "if the current view and find matches lack the needed details"
        } else {
            "if details are still missing"
        };
        let direction = self.direction;
        let label = if let Some(recovery) = &self.recovery {
            let reason = match recovery {
                Recovery::First => "Two waits showed no change.",
                Recovery::Continued => "Use visible facts first. Wait only for pending changes.",
                Recovery::Repeated => "Break the wait cycle.",
            };
            format!(
                "Scroll {direction} — continue now {condition}. {reason} Up to {remaining} decisions left. Save one for your choice."
            )
        } else {
            format!("Scroll {direction} — continue {condition}.")
        };
        Some((index, label))
    }
}
