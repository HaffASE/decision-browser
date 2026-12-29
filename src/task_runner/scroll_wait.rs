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
    after_waits: bool,
    cycle: bool,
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
            self.latest = Some(Scroll {
                direction,
                after_waits: waits >= 2,
                cycle: waits >= 2
                    && last.is_some_and(|s| s.after_waits && s.direction == direction),
            });
        }
    }
}

impl Scroll {
    pub(super) fn hint(&self, offered: &[Action], matches: bool) -> Option<(usize, String)> {
        let index = offered
            .iter()
            .position(|a| a.operation == "scroll" && a.value.as_deref() == Some(self.direction))?;
        let reason = if self.cycle {
            "break the wait cycle and "
        } else {
            ""
        };
        let condition = if matches {
            "if the current view and find matches lack the needed details"
        } else {
            "if details are still missing"
        };
        Some((
            index,
            format!("Scroll {} — {reason}continue {condition}.", self.direction),
        ))
    }
}
