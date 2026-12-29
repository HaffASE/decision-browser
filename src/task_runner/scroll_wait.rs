//! Advice is based on observed wheel movement. It never dispatches input.
use super::{Action, BrowserStep, Value};

struct Position {
    world: i64,
    loader: String,
    url: String,
    y: f64,
}

pub(super) struct Scroll {
    direction: &'static str,
    moved: bool,
    cycle: bool,
}

#[derive(Default)]
pub(super) struct Progress {
    previous: Option<Position>,
    // Direction of the last scroll preceded by at least two unchanged waits.
    after_waits: Option<&'static str>,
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
        let prior_direction = self.after_waits.take();
        self.latest = None;
        if let Some(BrowserStep::Scroll(Some(direction))) = step
            && let Some(start) = previous
            && (world, loader, url) == (start.world, start.loader.as_str(), start.url.as_str())
        {
            self.after_waits = (waits >= 2).then_some(direction);
            self.latest = Some(Scroll {
                direction,
                moved: if direction == "down" {
                    y > start.y
                } else {
                    y < start.y
                },
                cycle: waits >= 2 && prior_direction == Some(direction),
            });
        }
    }

    pub(super) fn matches_changed(&mut self, waited: bool) {
        self.after_waits = None;
        if waited {
            self.latest = None;
        } else if let Some(scroll) = &mut self.latest {
            // Keep the just-observed movement, but new evidence breaks a cycle.
            scroll.cycle = false;
        }
    }
}

impl Scroll {
    pub(super) fn hint(&self, offered: &[Action], matches: bool, repeated_wait: bool) -> String {
        let mut hint = String::from(if repeated_wait {
            "Wait again only for pending changes. Two waits left the observation unchanged. "
        } else {
            "Wait only for pending changes. "
        });
        if self.cycle {
            hint.push_str("Break the wait-wait-scroll cycle. ");
        }
        if !self.moved {
            hint.push_str("The scroll position did not advance in that direction. ");
        }
        hint.push_str(if matches {
            "Check the current view and relevant find matches."
        } else {
            "Check the current view."
        });
        if self.moved
            && offered
                .iter()
                .any(|a| a.operation == "scroll" && a.value.as_deref() == Some(self.direction))
        {
            hint.push_str(&format!(
                " If details are missing, scroll {} again.",
                self.direction
            ));
        }
        hint
    }
}
