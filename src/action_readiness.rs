//! One input, one optional quiet-window credit, one checked observation.
//! Only the task runner can opt in after ordinary action admission.
use super::super::{NETWORK_QUIET_WINDOW, NETWORK_SETTLE_TIMEOUT};
use super::*;

// Build-time rollback for the whole path. No page, environment or MCP option.
const ENABLED: bool = true;
const WATCH: &str = include_str!("../assets/action_readiness.js");
const READ_LIMIT: Duration = Duration::from_secs(1);
const SAMPLE: &str = "globalThis.__matrixReadiness?.sample() ?? 'invalid'";
const PROGRESS: &str = "globalThis.__matrixReadiness?.progress() ?? 'pending'";

pub(super) struct InputWindow {
    linked: bool,
    loader: String,
    url: String,
    deadline: Instant,
    read_until: Instant,
    pub(super) fast: bool,
}

impl InputWindow {
    pub(super) fn tracks_reads(&self, now: Instant) -> bool {
        now < self.read_until
    }
}

impl MatrixPage {
    pub(crate) fn watch_next_input(&mut self) {
        self.watch_input = ENABLED;
    }

    pub(super) fn prepare_input_window(
        &mut self,
        operation: &str,
        target: &str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        if !self.task_scope
            || !self.cdp.track_announcements
            || self.cdp.confirm_snapshot_after.is_some()
            || !matches!(operation, "fill" | "select")
            || !self.cdp.still_settled()
        {
            return Ok(());
        }
        let (frame, loader) = self.main_frame_identity(guard)?;
        if self.world_loader.as_ref() != Some(&loader) {
            return Err(failure("document changed before input"));
        }
        let element = self.element_expression(target)?;
        let url = serde_json::to_string(&self.observed_url)?;
        let script = format!("{WATCH}({element},'{operation}',{url})");
        let installed = match self.eval_ui_probe(&script, Instant::now() + ORDINARY_SETTLE, guard) {
            Ok(v) => v,
            Err(error) if error.is::<CdpProbeTimeout>() => Value::Null,
            Err(error) => return Err(error),
        };
        if installed == true || installed == "unrelated" {
            self.cdp.begin_action_reads(&frame, &loader);
            self.input_window = Some(InputWindow {
                linked: installed == true,
                loader,
                url: self.observed_url.clone(),
                deadline: self.cdp.deadline,
                read_until: self.cdp.deadline,
                fast: false,
            });
        }
        Ok(())
    }

    // A pending read and unrelated background traffic cannot be distinguished
    // here. Give either the original two windows, including the late debounce.
    fn can_credit_input(&self) -> bool {
        self.cdp.still_settled()
            && self
                .cdp
                .action_reads
                .as_ref()
                .is_some_and(|r| !r.invalid && !r.saw_read())
    }

    fn input_sample(
        &mut self,
        expression: &str,
        until: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        let end = until.min(Instant::now() + ORDINARY_SETTLE);
        match self.eval_ui_probe(expression, end, guard) {
            Err(error) if error.is::<CdpProbeTimeout>() || destroyed_context(error.as_ref()) => {
                Ok(Value::Null)
            }
            sample => sample,
        }
    }

    pub(super) fn settle_input(
        &mut self,
        window: &mut InputWindow,
        dispatched: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        window.deadline = self.cdp.deadline.min(dispatched + NETWORK_SETTLE_TIMEOUT);
        window.read_until = window.deadline.min(dispatched + READ_LIMIT);
        // The ordinary UI poll has already serviced the CDP queue. Any write,
        // navigation or ambiguous event observed there disqualifies this credit.
        let ui_end = Instant::now();
        #[cfg(test)]
        let dispatched = if self.sequential_input_ui {
            ui_end
        } else {
            dispatched
        };
        if window.linked
            && self.world.is_some()
            && self.can_credit_input()
            && self.input_sample(SAMPLE, window.deadline, guard)? == "ready"
        {
            thread::sleep(
                STATE_POLL.min(window.deadline.saturating_duration_since(Instant::now())),
            );
            if self.input_sample(SAMPLE, window.deadline, guard)? == "ready"
                && self.can_credit_input()
            {
                self.cdp.wait_for_network(
                    window.deadline,
                    guard,
                    NetworkWait::Input(dispatched),
                )?;
                if self.can_credit_input()
                    && self.input_sample(SAMPLE, window.deadline, guard)? == "ready"
                    && self.can_credit_input()
                {
                    window.fast = true;
                    return Ok(());
                }
                // Losing the proof does not erase real quiet time after the
                // ordinary probe. A write inside any probe invalidates it.
                return self.cdp.wait_for_network(
                    window.deadline,
                    guard,
                    NetworkWait::Input(ui_end),
                );
            }
        }
        self.cdp
            .wait_for_network(window.deadline, guard, NetworkWait::Fresh)
    }

    fn tracking_input_reads(&self, window: &InputWindow) -> bool {
        window.linked
            && self.world.is_some()
            && window.tracks_reads(Instant::now())
            && self
                .cdp
                .action_reads
                .as_ref()
                .is_some_and(|r| !r.invalid && r.saw_read() && (r.pending() || !r.all_failed()))
    }

    // Two equal generations are needed even on the ordinary path with a GET.
    // Start checking near the end of its second, entirely new quiet interval.
    // A probe cannot authorize a shorter wait or advance settled_activity.
    fn wait_for_input_reads(
        &mut self,
        window: &InputWindow,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let start = Instant::now();
        let mut previous = None;
        let mut next = start;
        let wait = if self.tracking_input_reads(window)
            && self.cdp.still_settled()
            && window.tracks_reads(start + NETWORK_QUIET_WINDOW)
        {
            let sample_at = start + NETWORK_QUIET_WINDOW - 2 * STATE_POLL;
            self.cdp.wait_for_network(
                window.deadline,
                guard,
                NetworkWait::ServeUntil(&|| Instant::now() >= sample_at),
            )?;
            if self.tracking_input_reads(window) && self.cdp.still_settled() {
                let revision = self.input_revision(true);
                let sample = self.input_sample(PROGRESS, window.read_until, guard)?;
                if sample.is_string() && revision == self.input_revision(true) {
                    previous = Some(revision);
                }
                next = Instant::now() + STATE_POLL;
            }
            // Mandatory traffic inside either call forces a whole new window.
            NetworkWait::FreshFrom(start)
        } else {
            NetworkWait::Fresh
        };
        self.cdp.wait_for_network(window.deadline, guard, wait)?;
        loop {
            let mut revision = self.input_revision(true);
            while self.tracking_input_reads(window) {
                guard()?;
                thread::sleep(
                    next.min(window.read_until)
                        .saturating_duration_since(Instant::now()),
                );
                if !window.tracks_reads(Instant::now()) {
                    break;
                }
                // The isolated observer compares node identities and rendered
                // labels. Discard the pair if a response crossed either probe.
                revision = self.input_revision(true);
                let sample = self.input_sample(PROGRESS, window.read_until, guard)?;
                if sample == "unrelated" {
                    break;
                }
                if sample.is_string() && revision == self.input_revision(true) {
                    if sample == "ready" && previous == Some(revision) {
                        break;
                    }
                    previous = Some(revision);
                } else {
                    previous = None;
                }
                next = Instant::now() + STATE_POLL;
            }
            self.cdp
                .wait_for_network(window.deadline, guard, NetworkWait::Resume)?;
            if !self.tracking_input_reads(window) || revision == self.input_revision(true) {
                return Ok(());
            }
            // Resume may have consumed a GET immediately after the reply to
            // the second probe. Recheck the new generation in the same budget.
            previous = None;
        }
    }

    fn input_revision(&self, track_reads: bool) -> (u64, u64) {
        let revision = self
            .cdp
            .action_reads
            .as_ref()
            .filter(|_| track_reads)
            .map_or(0, |r| r.revision);
        (self.cdp.navigation_activity, revision)
    }

    fn same_input_document(&self, window: &InputWindow) -> bool {
        self.world_loader.as_ref() == Some(&window.loader) && self.observed_url == window.url
    }

    pub(super) fn input_snapshot(
        &mut self,
        mut window: InputWindow,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        let bounded = || {
            guard()?;
            if Instant::now() >= window.deadline {
                return Err(NetworkSettlementTimeout("quiet_window").into());
            }
            Ok(())
        };
        let guard = &bounded;
        let goal = serde_json::to_string(&self.navigation_goal)?;
        let mut retried = false;
        loop {
            guard()?;
            let started = Instant::now();
            if window.fast {
                self.cdp
                    .wait_for_network(window.deadline, guard, NetworkWait::Resume)?;
                if !self.can_credit_input()
                    || !self.same_input_document(&window)
                    || self.input_sample(SAMPLE, window.deadline, guard)? != "ready"
                    || !self.can_credit_input()
                {
                    window.fast = false;
                    self.cdp
                        .wait_for_network(window.deadline, guard, NetworkWait::Fresh)?;
                }
            }
            if !window.fast {
                self.wait_for_input_reads(&window, guard)?;
            }
            self.timings.settle += started.elapsed();
            let track_reads = window.tracks_reads(Instant::now());
            let before = self.input_revision(track_reads);
            let started = Instant::now();
            let state = self.observe_with_guard(guard)?;
            self.timings.observe += started.elapsed();
            self.revalidate_navigation_guarded(guard)?;
            let original = self.same_input_document(&window);
            let mut stable = before == self.input_revision(track_reads);
            let inspect =
                window.linked || self.cdp.action_reads.as_ref().is_some_and(|r| r.saw_read());
            if stable && original && inspect {
                let current =
                    self.eval_until(&format!("{OBSERVE}({goal}, true)"), window.deadline, guard)?;
                stable = state == current;
                if window.fast {
                    stable = stable
                        && self.can_credit_input()
                        && !["oversized", "textTruncated", "depthTruncated"]
                            .iter()
                            .any(|key| state[key] == true)
                        && self.eval_until(
                            &format!(
                                "globalThis.__matrixReadiness?.matches({}) ?? false",
                                serde_json::to_string(&state["text"])?
                            ),
                            window.deadline,
                            guard,
                        )? == true;
                }
            } else if window.fast {
                stable = false;
            }
            if stable && original && inspect {
                self.revalidate_navigation_guarded(guard)?;
                stable = before == self.input_revision(track_reads)
                    && (!window.fast || self.can_credit_input());
            }
            if stable && original {
                // Retain the observer through both document checks. A GET racing
                // the cleanup still invalidates this read. Without an observer
                // PROGRESS then waits conservatively until the soft deadline.
                self.eval_until(
                    "globalThis.__matrixReadiness?.stop(); true",
                    window.deadline,
                    guard,
                )?;
                self.cdp
                    .wait_for_network(window.deadline, guard, NetworkWait::Resume)?;
                stable = before == self.input_revision(track_reads)
                    && (!window.fast || self.can_credit_input());
            }
            if stable {
                return Ok(state);
            }
            if retried {
                return Err(failure("document changed during observation"));
            }
            retried = true;
            if window.fast {
                self.cdp
                    .wait_for_network(window.deadline, guard, NetworkWait::Fresh)?;
                window.fast = false;
            }
        }
    }
}
