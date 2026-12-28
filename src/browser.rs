use base64::Engine;
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::handshake::HandshakeError;
use tungstenite::{Message, WebSocket};

// One internal switch controls the observer and both advisory network hooks.
const INPUT_READINESS_ENABLED: bool = true;

mod action_reads;
use action_reads::{ActionReads, ReadTracker};
#[path = "matrix_browser.rs"]
mod matrix_browser;
#[cfg(test)]
pub(crate) use matrix_browser::RouteReconciliationPrerequisite;
pub(crate) use matrix_browser::{
    ActionPrecondition, BrowserDiagnostic, ExistingTabPresentation, FormActionPrecondition,
    RecoveryEvidence, RouteReconciliation, browser_diagnostics, explicit_existing_chrome_available,
    run_existing_task_scenario_with_presentation, run_extraction_scenario, run_navigation_scenario,
};
pub use matrix_browser::{
    MatrixPage, MatrixPhaseTimings, existing_chrome_available, run_existing_task_scenario,
    run_scenario, run_task_scenario,
};

pub type BrowserResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[cfg(test)]
pub(crate) enum QualificationEvent<'a> {
    Console(&'a Value),
    Input(&'static str),
    Snapshot,
}

#[cfg(test)]
thread_local! {
    pub(crate) static BATCH_WITNESS: std::cell::Cell<Option<fn(QualificationEvent<'_>)>> = const { std::cell::Cell::new(None) };
    // Some(0) arms a single lost reply. Count successful replies even after
    // the first one so the test also detects a repeated text insertion.
    pub(crate) static LOSE_FIRST_INSERT_ACK: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[derive(Debug)]
struct CdpProtocolError {
    method: String,
    code: Option<i64>,
    detail: Value,
}

impl std::fmt::Display for CdpProtocolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "CDP {} failed: {}", self.method, self.detail)
    }
}

impl Error for CdpProtocolError {}

#[derive(Debug)]
pub(crate) struct NetworkGuardCommandError {
    pub(crate) command: &'static str,
    pub(crate) code: &'static str,
    pub(crate) request: NetworkGuardRequest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NetworkGuardRequest {
    phase: &'static str,
    resource: &'static str,
    method: &'static str,
    decision: &'static str,
    redirected: bool,
    network_cancellation_observed: bool,
}

impl NetworkGuardRequest {
    pub(crate) fn from_paused(event: &Value, allow: bool) -> Self {
        let params = &event["params"];
        Self {
            phase: match params.get("responseErrorReason") {
                Some(error) if error == "Aborted" => "response_aborted",
                Some(_) => "response_error",
                None if params.get("responseStatusCode").is_some()
                    || params.get("responseHeaders").is_some() =>
                {
                    "response_headers"
                }
                None => "request",
            },
            resource: match params["resourceType"].as_str() {
                Some("Document") => "document",
                Some("Fetch") => "fetch",
                Some("XHR") => "xhr",
                Some("Image") => "image",
                None | Some("") => "unknown",
                Some(_) => "other",
            },
            method: match params["request"]["method"].as_str() {
                Some("GET") => "GET",
                Some("HEAD") => "HEAD",
                Some("OPTIONS") => "OPTIONS",
                None | Some("") => "unknown",
                Some(_) => "other",
            },
            decision: if allow { "allow" } else { "block" },
            redirected: params["redirectedRequestId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            network_cancellation_observed: false,
        }
    }
}

impl NetworkGuardCommandError {
    fn from_response(command: &'static str, error: &Value, request: NetworkGuardRequest) -> Self {
        let code = match (error["code"].as_i64(), error["message"].as_str()) {
            (Some(-32602), Some("Invalid InterceptionId.")) => "invalid_interception_id",
            (Some(-32601), _) => "unsupported_command",
            (Some(-32602), _) => "invalid_params",
            (Some(-32000), _) => "cdp_server_error",
            _ => "cdp_protocol_error",
        };
        Self {
            command,
            code,
            request,
        }
    }

    pub(crate) fn request_evidence(&self) -> String {
        format!(
            "browser:network_guard_request command={} code={} phase={} resource={} method={} decision={} redirected={} network_cancellation_observed={}",
            self.command,
            self.code,
            self.request.phase,
            self.request.resource,
            self.request.method,
            self.request.decision,
            self.request.redirected,
            self.request.network_cancellation_observed
        )
    }
}

impl std::fmt::Display for NetworkGuardCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(if self.command == "Fetch.getResponseBody" {
            "document response inspection failed"
        } else {
            "network guard command failed"
        })
    }
}

impl Error for NetworkGuardCommandError {}

impl CdpProtocolError {
    fn unsupported_command(&self, method: &str) -> bool {
        self.method == method && matches!(self.code, Some(-32601 | -32602))
    }
}

#[derive(Debug)]
struct CdpProbeTimeout;

impl std::fmt::Display for CdpProbeTimeout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CDP probe deadline exceeded")
    }
}

impl Error for CdpProbeTimeout {}

#[derive(Debug)]
pub(crate) struct NetworkSettlementTimeout(pub(crate) &'static str);

impl std::fmt::Display for NetworkSettlementTimeout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("network settlement deadline exceeded")
    }
}

impl Error for NetworkSettlementTimeout {}

#[derive(Debug)]
struct CdpWriteNotStarted;

impl std::fmt::Display for CdpWriteNotStarted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CDP probe write deadline exceeded before queueing")
    }
}

impl Error for CdpWriteNotStarted {}

#[derive(Clone, Copy)]
struct ProbeLimits<'a> {
    deadline: Instant,
    guard: &'a dyn Fn() -> BrowserResult<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum CommandKind {
    Regular,
    RouteProbe,
    UiProbe,
}

enum NetworkWait<'a> {
    Fresh,
    // Count the time spent polling the renderer only for an input that has
    // seen no mandatory activity, including inside a CDP command.
    Input(Instant),
    // A new window started at this instant. An advisory probe may have
    // serviced part of it, never a previous action or the first window.
    FreshFrom(Instant),
    Navigation(Instant),
    Resume,
    ServeUntil(&'a dyn Fn() -> bool),
}

impl NetworkWait<'_> {
    fn quiet_window_complete(
        &self,
        now: Instant,
        since: Instant,
        route: Option<&RouteNavigation>,
        queue_drained: bool,
    ) -> bool {
        let quiet = now.duration_since(since);
        if quiet < NETWORK_QUIET_WINDOW {
            // A witnessed read-only navigation can spend this interval in
            // flight. Only the drained socket path may use parser completion.
            return queue_drained
                && matches!(self, Self::Navigation(start) if now.duration_since(*start) >= NETWORK_QUIET_WINDOW)
                && route.is_some_and(|route| {
                    route.left_source_document() && route.direct_get == DirectGet::Parsed
                });
        }
        if let Self::Navigation(start) = self
            && let Some(route) = route
            && route.unchecked
            && route.committed_loader.is_none()
        {
            let elapsed = now.duration_since(*start);
            // Bound the extra wait even under continuous unrelated events.
            if elapsed >= SCRIPTED_ROUTE_WINDOW + SCRIPTED_RENDER_WINDOW {
                return true;
            }
            // A queued history event may follow an unrelated CDP message.
            // A request can return 204, and a hover or an early script can
            // visit the destination and return before the click takes effect.
            let reached = route.scripted_route.is_current();
            let visited = route.scripted_route != ScriptedRoute::Unseen;
            return queue_drained
                && (reached || elapsed >= SCRIPTED_ROUTE_WINDOW)
                && (!visited || quiet >= SCRIPTED_RENDER_WINDOW);
        }
        true
    }
}

struct CdpSocket {
    stream: TcpStream,
    deadline: Option<Instant>,
}

impl CdpSocket {
    // A guarded read is nonblocking so cancellation is checked at least as
    // often as before. Wake immediately for replies and intercepted requests.
    fn wait_readable(&self, deadline: Instant) -> io::Result<()> {
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(2));
        #[cfg(unix)]
        if wait >= Duration::from_millis(1) {
            use std::os::fd::AsRawFd;
            let mut descriptor = libc::pollfd {
                fd: self.stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one live descriptor, owned by self throughout the poll.
            if unsafe { libc::poll(&mut descriptor, 1, wait.as_millis() as libc::c_int) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            // The caller rechecks the guard and deadline before reading.
            return Ok(());
        }
        thread::sleep(wait);
        Ok(())
    }

    fn check_deadline(&self) -> io::Result<()> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "CDP probe I/O deadline exceeded",
            ));
        }
        Ok(())
    }
}

impl std::ops::Deref for CdpSocket {
    type Target = TcpStream;

    fn deref(&self) -> &Self::Target {
        &self.stream
    }
}

impl Read for CdpSocket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.check_deadline()?;
        self.stream.read(buffer)
    }
}

impl Write for CdpSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.check_deadline()?;
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check_deadline()?;
        self.stream.flush()
    }
}

const COUNTER_HTML: &str = include_str!("../examples/browser-control/counter.html");
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const NETWORK_SETTLE_TIMEOUT: Duration = Duration::from_secs(3);
const NETWORK_QUIET_WINDOW: Duration = Duration::from_millis(150);
// An intercepted click can schedule History API and DOM updates without any
// requests. Both allowances overlap the normal network wait.
const SCRIPTED_ROUTE_WINDOW: Duration = Duration::from_millis(650);
const SCRIPTED_RENDER_WINDOW: Duration = Duration::from_millis(400);
// Allow a final poll after a full quiet window at the edge of the first timeout.
const COMMITTED_ROUTE_GRACE: Duration =
    NETWORK_QUIET_WINDOW.saturating_add(Duration::from_millis(50));
const CDP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
const OBSERVE_COUNTER: &str = "(() => { const count = document.getElementById('count'); const button = document.getElementById('inc'); if (!count || !button || document.readyState !== 'complete') return null; const r = button.getBoundingClientRect(); return {url: location.href, count: Number(count.textContent), label: button.textContent, x: r.x + r.width / 2, y: r.y + r.height / 2, width: r.width, height: r.height}; })()";

pub struct CounterEvidence {
    pub before: u32,
    pub after: u32,
    pub png: Vec<u8>,
}

/// Exercise exactly one native click against the owned loopback fixture.
pub fn run_counter(
    choose_increment: impl FnOnce(&str, u32) -> BrowserResult<()>,
) -> BrowserResult<CounterEvidence> {
    run_counter_guarded(choose_increment, || Ok(()))
}

/// Stop cancelled work before provider calls and each native input dispatch.
pub fn run_counter_guarded(
    choose_increment: impl FnOnce(&str, u32) -> BrowserResult<()>,
    check_cancelled: impl Fn() -> BrowserResult<()>,
) -> BrowserResult<CounterEvidence> {
    check_cancelled()?;
    let fixture = CounterServer::start()?;
    check_cancelled()?;
    let mut chrome = OwnedChrome::launch()?;
    let outcome = run_counter_in_browser(&fixture.url, &chrome, choose_increment, &check_cancelled);
    combine_owned_cleanup(outcome, chrome.finish())
}

fn run_counter_in_browser(
    url: &str,
    chrome: &OwnedChrome,
    choose_increment: impl FnOnce(&str, u32) -> BrowserResult<()>,
    check_cancelled: &impl Fn() -> BrowserResult<()>,
) -> BrowserResult<CounterEvidence> {
    check_cancelled()?;
    let deadline = Instant::now() + RUN_TIMEOUT;
    let endpoint = chrome.debugging_endpoint(deadline)?;
    let mut cdp = Cdp::connect(&endpoint, deadline)?;
    let outcome = run_counter_on_page(url, &mut cdp, deadline, choose_increment, check_cancelled);
    // Failure and cancellation also require a graceful browser shutdown before
    // the process supervisor considers its bounded termination fallback.
    let _ = cdp.call("Browser.close", json!({}), None);
    outcome
}

fn run_counter_on_page(
    url: &str,
    cdp: &mut Cdp,
    deadline: Instant,
    choose_increment: impl FnOnce(&str, u32) -> BrowserResult<()>,
    check_cancelled: &impl Fn() -> BrowserResult<()>,
) -> BrowserResult<CounterEvidence> {
    let context = cdp.call("Target.createBrowserContext", json!({}), None)?;
    let context_id = string_field(&context, "browserContextId")?;
    let target = cdp.call(
        "Target.createTarget",
        json!({"url": "about:blank", "browserContextId": context_id}),
        None,
    )?;
    let target_id = string_field(&target, "targetId")?;
    let attached = cdp.call(
        "Target.attachToTarget",
        json!({"targetId": target_id, "flatten": true}),
        None,
    )?;
    let session = string_field(&attached, "sessionId")?;
    cdp.call("Page.enable", json!({}), Some(&session))?;
    cdp.call("Runtime.enable", json!({}), Some(&session))?;
    let navigation = cdp.call("Page.navigate", json!({"url": url}), Some(&session))?;
    if let Some(error) = navigation.get("errorText") {
        return Err(failure(format!("counter navigation failed: {error}")));
    }

    // Poll this exact document so an unrelated lifecycle event cannot unlock input.
    let observation = loop {
        check_cancelled()?;
        let observed = cdp.evaluate(OBSERVE_COUNTER, &session)?;
        if !observed.is_null() {
            break observed;
        }
        if Instant::now() >= deadline {
            return Err(failure("counter fixture did not become ready"));
        }
        thread::sleep(Duration::from_millis(20));
    };
    if observation.get("url").and_then(Value::as_str) != Some(url) {
        return Err(failure("counter document URL changed before input"));
    }
    let before = counter_value(&observation["count"])?;
    if before != 0 {
        return Err(failure("counter must start at zero"));
    }
    let label = string_field(&observation, "label")?;
    check_cancelled()?;
    choose_increment(&label, before)?;
    check_cancelled()?;
    let observation = cdp.evaluate(OBSERVE_COUNTER, &session)?;
    if observation.get("url").and_then(Value::as_str) != Some(url)
        || counter_value(&observation["count"])? != before
        || observation.get("label").and_then(Value::as_str) != Some(&label)
    {
        return Err(failure("counter changed during provider selection"));
    }
    let x = number_field(&observation, "x")?;
    let y = number_field(&observation, "y")?;
    if number_field(&observation, "width")? <= 0.0 || number_field(&observation, "height")? <= 0.0 {
        return Err(failure("counter button has no clickable area"));
    }
    let hit = cdp.evaluate(
        &format!(
            "location.href === {} && Number(document.getElementById('count').textContent) === 0 && document.elementFromPoint({x}, {y}) === document.getElementById('inc')",
            serde_json::to_string(url)?,
        ),
        &session,
    )?;
    if hit != Value::Bool(true) {
        return Err(failure("counter button failed the native hit test"));
    }
    for (event, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
        check_cancelled()?;
        cdp.call(
            "Input.dispatchMouseEvent",
            json!({"type": event, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1}),
            Some(&session),
        )?;
    }
    let final_state = cdp.evaluate(
        "({url: location.href, count: Number(document.getElementById('count').textContent)})",
        &session,
    )?;
    if final_state.get("url").and_then(Value::as_str) != Some(url) {
        return Err(failure("counter document URL changed after input"));
    }
    let after = counter_value(&final_state["count"])?;
    if after != 1 {
        return Err(failure(format!(
            "expected one native click, observed {after}"
        )));
    }
    let screenshot = cdp.call(
        "Page.captureScreenshot",
        json!({"format": "png", "captureBeyondViewport": false}),
        Some(&session),
    )?;
    let png =
        base64::engine::general_purpose::STANDARD.decode(string_field(&screenshot, "data")?)?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(failure("CDP screenshot is not PNG"));
    }
    cdp.call("Target.closeTarget", json!({"targetId": target_id}), None)?;
    cdp.call(
        "Target.disposeBrowserContext",
        json!({"browserContextId": context_id}),
        None,
    )?;
    Ok(CounterEvidence { before, after, png })
}

mod batch_activity;

struct Cdp {
    batch_observer: batch_activity::Observer,
    #[cfg(test)]
    batch_journal: Option<matrix_browser::batch_qualification::Journal>,
    socket: WebSocket<CdpSocket>,
    next_id: u64,
    deadline: Instant,
    origin_filter: Option<(String, String)>,
    filter_commands: std::collections::HashMap<u64, PausedNetworkCommand>,
    document_responses: std::collections::HashMap<u64, Value>,
    pending_network: std::collections::HashMap<String, PendingNetwork>,
    track_announcements: bool,
    read_tracker: ReadTracker,
    action_reads: Option<ActionReads>,
    navigation_activity: u64,
    settled_activity: u64,
    // An early read may overlap the next decision, never its execution.
    confirm_snapshot_after: Option<Instant>,
    initial_navigation: Option<InitialNavigation>,
    initial_route: InitialRoute,
    extraction: Option<ExtractionDocument>,
    route_navigation: Option<RouteNavigation>,
}

// A first snapshot at a different URL is insufficient proof of a server
// redirect. Bind the HTTP hop to Chrome's initial document loader. Never
// retain query-bearing URLs here or accept a second redirect.
#[derive(Default)]
struct InitialRoute {
    requests: usize,
    redirect: Option<InitialHop>,
}

struct InitialHop {
    from: String,
    to: String,
    loader: String,
    status: u64,
}

fn permanent_slash_removal(from: &str, to: &str, status: u64) -> bool {
    matches!(status, 301 | 308)
        && !from.contains(['?', '#'])
        && !from.ends_with("//")
        && from.strip_suffix('/') == Some(to)
}

impl InitialRoute {
    fn observe(&mut self, params: &Value) {
        self.requests += 1;
        self.redirect = None;
        let response = &params["redirectResponse"];
        let Some(status @ (301 | 302 | 303 | 307 | 308)) = response["status"].as_u64() else {
            return;
        };
        if self.requests != 2 || params["request"]["method"] != "GET" {
            return;
        }
        if let (Some(from), Some(to), Some(loader)) = (
            response["url"].as_str(),
            params["request"]["url"].as_str(),
            params["loaderId"].as_str(),
        ) && !from.contains(['?', '#'])
            && !to.contains(['?', '#'])
            && !loader.is_empty()
        {
            self.redirect = Some(InitialHop {
                from: from.to_owned(),
                to: to.to_owned(),
                loader: loader.to_owned(),
                status,
            });
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LinkWait<'a> {
    Checked(&'a str),
    Navigation(&'a str),
}

// Once the exact URL has appeared, a later change cannot remove the
// requirement to check the next snapshot against that destination.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptedRoute {
    Unseen,
    Current,
    RenderWindowElapsed,
    Left,
}

impl ScriptedRoute {
    fn is_current(self) -> bool {
        matches!(self, Self::Current | Self::RenderWindowElapsed)
    }

    fn record_quiet_window(&mut self, quiet: Duration) {
        if *self == Self::Current && quiet >= SCRIPTED_RENDER_WINDOW {
            *self = Self::RenderWindowElapsed;
        }
    }

    fn observe(&mut self, matches: bool) {
        if matches {
            *self = Self::Current;
        } else if self.is_current() {
            *self = Self::Left;
        }
    }
}

#[derive(PartialEq, Eq)]
enum DirectGet {
    Waiting,
    Response,
    Finished,
    Parsed,
    Disabled,
}

struct RouteNavigation {
    unchecked: bool,
    frame: String,
    initial_loader: String,
    initial_url: String,
    expected: String,
    scripted_route: ScriptedRoute,
    direct_get: DirectGet,
    anchor_requested: bool,
    native_default_click: bool,
    context: i64,
    binding: String,
    click_reports: u8,
    network_id: Option<String>,
    document: Option<RouteDocument>,
    committed_loader: Option<String>,
    invalidated: bool,
}

struct RouteDocument {
    interception_id: String,
    phase: RouteDocumentPhase,
}

enum RouteDocumentPhase {
    Requested,
    Acknowledged,
    Aborted {
        interception_expired: bool,
        replacement: Option<RouteReplacement>,
    },
}

struct RouteReplacement {
    interception_id: String,
    continued: bool,
    fulfilled: bool,
    response_loader: Option<String>,
}

impl RouteNavigation {
    fn source_ping<'a>(&self, params: &'a Value) -> Option<&'a str> {
        if self.unchecked
            && !self.invalidated
            && params["type"] == "Ping"
            && params["frameId"] == self.frame
            && params["loaderId"] == self.initial_loader
            && params["request"]["method"] == "POST"
            && params.get("redirectResponse").is_none()
        {
            params["request"]["url"].as_str()
        } else {
            None
        }
    }

    fn has_source_referrer(&self, headers: &Value) -> bool {
        let Some(headers) = headers.as_object() else {
            return false;
        };
        let mut refs = headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("referer"));
        let source = self.initial_url.split('#').next().unwrap_or_default();
        !source.is_empty()
            && Some(source) != self.expected.split('#').next()
            && refs.next().and_then(|(_, value)| value.as_str()) == Some(source)
            && refs.next().is_none()
    }

    fn native_navigation(&self) -> bool {
        self.unchecked
            && !self.invalidated
            && self.native_default_click
            && self.anchor_requested
            && self.network_id.is_some()
    }

    // A Ping from a discarded loader may never receive loadingFinished.
    // Only let a response stop blocking observation on a witnessed link
    // navigation. Neither the ping nor the click proves an external effect.
    fn left_source_document(&self) -> bool {
        self.native_navigation() && self.committed_loader == self.network_id
    }

    fn observe(&mut self, event: &Value) {
        let params = &event["params"];
        // Any potentially effectful request, including an announcement
        // before its Fetch pause, disables overlap for the entire click.
        if matches!(
            event["method"].as_str(),
            Some("Network.requestWillBeSent" | "Fetch.requestPaused")
        ) && PendingNetwork::needs_settlement(None, params["request"]["method"].as_str())
        {
            self.direct_get = DirectGet::Disabled;
        }
        match event["method"].as_str() {
            Some("Network.loadingFailed")
                if params["requestId"].as_str().is_some()
                    && params["requestId"].as_str() == self.network_id.as_deref() =>
            {
                self.direct_get = DirectGet::Disabled;
            }
            Some("Network.requestWillBeSent")
                if params["type"] == "Document"
                    && self.network_id.is_some()
                    && params["requestId"].as_str() != self.network_id.as_deref() =>
            {
                self.direct_get = DirectGet::Disabled;
            }
            Some("Network.loadingFinished")
                if self.direct_get == DirectGet::Response
                    && self.left_source_document()
                    && params["requestId"].as_str() == self.network_id.as_deref() =>
            {
                self.direct_get = DirectGet::Finished;
            }
            Some("Page.domContentEventFired") if self.direct_get == DirectGet::Finished => {
                self.direct_get = DirectGet::Parsed;
            }
            Some("Runtime.bindingCalled") if params["name"] == self.binding => {
                if params["executionContextId"].as_i64() != Some(self.context)
                    || self.click_reports != 0
                    || params["payload"] != "native_default_click"
                {
                    self.invalidated = true;
                } else {
                    self.native_default_click = true;
                }
                self.click_reports = self.click_reports.saturating_add(1);
            }
            Some("Page.frameRequestedNavigation") if params["frameId"] == self.frame => {
                if self.anchor_requested
                    || params["reason"] != "anchorClick"
                    || params["disposition"] != "currentTab"
                    || params["url"] != self.expected
                {
                    self.invalidated = true;
                }
                self.anchor_requested = true;
            }
            Some("Fetch.requestPaused") if params["resourceType"] == "Document" => {
                self.observe_document_pause(params);
            }
            Some("Network.requestWillBeSent")
                if params["requestId"].as_str() == self.network_id.as_deref()
                    && params.get("redirectResponse").is_some() =>
            {
                self.invalidated = true;
            }
            Some("Network.responseReceived")
                if params["requestId"].as_str() == self.network_id.as_deref()
                    && let Some(RouteDocument {
                        phase:
                            RouteDocumentPhase::Aborted {
                                replacement: Some(replacement),
                                ..
                            },
                        ..
                    }) = self.document.as_mut() =>
            {
                let loader = params["loaderId"].as_str().filter(|id| !id.is_empty());
                if params["type"] != "Document"
                    || params["frameId"] != self.frame
                    || params["response"]["url"] != self.expected
                    || !matches!(params["response"]["status"].as_u64(), Some(200..=299))
                    || loader.is_none()
                    || replacement.response_loader.is_some()
                {
                    self.invalidated = true;
                } else {
                    replacement.response_loader = loader.map(str::to_owned);
                }
            }
            Some("Page.frameNavigated") if params["frame"]["id"] == self.frame => {
                self.scripted_route.observe(false);
                let frame = &params["frame"];
                let loader = frame["loaderId"]
                    .as_str()
                    .filter(|loader| !loader.is_empty());
                if !self.anchor_requested
                    || self.committed_loader.is_some()
                    || frame["parentId"].is_string()
                    || Cdp::frame_document_url(frame).as_deref() != Some(self.expected.as_str())
                    || loader.is_none()
                    || loader == Some(self.initial_loader.as_str())
                {
                    self.invalidated = true;
                }
                self.committed_loader = loader.map(str::to_owned);
            }
            Some("Page.navigatedWithinDocument" | "Page.documentOpened")
                if params["frameId"] == self.frame || params["frame"]["id"] == self.frame =>
            {
                // A document request can return 204. Its ID must not mask
                // a same-document visit or a later return to the source.
                self.scripted_route.observe(
                    self.unchecked
                        && event["method"] == "Page.navigatedWithinDocument"
                        && params["frameId"] == self.frame
                        && params["url"] == self.expected,
                );
                self.invalidated = true;
            }
            _ => {}
        }
    }

    fn observe_document_pause(&mut self, params: &Value) {
        let direct_get = params["request"]["method"] == "GET";
        if params["frameId"] != self.frame
            || params["request"]["url"] != self.expected
            || !(direct_get || params["request"]["method"] == "HEAD")
            || params.get("redirectedRequestId").is_some()
        {
            self.invalidated = true;
            return;
        }
        let network = params["networkId"].as_str().filter(|id| !id.is_empty());
        let interception = params["requestId"].as_str().filter(|id| !id.is_empty());
        let status = params.get("responseStatusCode");
        let headers = params.get("responseHeaders");
        let error = params.get("responseErrorReason");
        if status.is_none() && headers.is_none() && error.is_none() {
            // Chrome can replace an aborted interception within the same
            // navigation. A different network ID is a different witness.
            if direct_get
                && network.is_some()
                && network == self.network_id.as_deref()
                && self.committed_loader.is_none()
                && let Some(interception) = interception
                && let Some(RouteDocument {
                    interception_id,
                    phase: RouteDocumentPhase::Aborted { replacement, .. },
                }) = self.document.as_mut()
                && replacement.is_none()
                && interception != interception_id.as_str()
            {
                *replacement = Some(RouteReplacement {
                    interception_id: interception.to_owned(),
                    continued: false,
                    fulfilled: false,
                    response_loader: None,
                });
            } else if self.anchor_requested && self.network_id.is_none() && network.is_some() {
                self.network_id = network.map(str::to_owned);
                if direct_get && let Some(interception) = interception {
                    self.document = Some(RouteDocument {
                        interception_id: interception.to_owned(),
                        phase: RouteDocumentPhase::Requested,
                    });
                }
            } else {
                self.invalidated = true;
            }
            return;
        }
        if network != self.network_id.as_deref() {
            self.invalidated = true;
        } else if let Some(document) = self.document.as_mut() {
            self.direct_get = if self.direct_get == DirectGet::Waiting
                && matches!(document.phase, RouteDocumentPhase::Acknowledged)
                && direct_get
                && interception == Some(document.interception_id.as_str())
                && status.and_then(Value::as_u64) == Some(200)
                && headers.is_some()
                && error.is_none()
            {
                DirectGet::Response
            } else {
                DirectGet::Disabled
            };
            match &mut document.phase {
                RouteDocumentPhase::Acknowledged
                    if direct_get
                        && interception == Some(document.interception_id.as_str())
                        && status.is_none()
                        && headers.is_none()
                        && error.and_then(Value::as_str) == Some("Aborted")
                        && self.committed_loader.is_none() =>
                {
                    document.phase = RouteDocumentPhase::Aborted {
                        interception_expired: false,
                        replacement: None,
                    };
                }
                RouteDocumentPhase::Aborted { replacement, .. } => {
                    if !direct_get
                        || replacement.as_ref().is_none_or(|replacement| {
                            interception != Some(replacement.interception_id.as_str())
                                || replacement.fulfilled
                        })
                        || !matches!(status.and_then(Value::as_u64), Some(200..=203 | 205..=299))
                        || headers.is_none()
                        || error.is_some()
                    {
                        self.invalidated = true;
                    }
                }
                _ => self.document = None,
            }
        }
    }

    fn observe_guard_reply(&mut self, command: &PausedNetworkCommand, reply: &Value) {
        if self.invalidated
            || command.session.as_deref() != reply["sessionId"].as_str()
            || command.network_id != self.network_id
            || command.request.resource != "document"
            || command.request.method != "GET"
            || command.request.decision != "allow"
            || command.request.redirected
        {
            return;
        }
        let Some(document) = self.document.as_mut() else {
            return;
        };
        let original = command.request_id.as_deref() == Some(document.interception_id.as_str());
        let success = reply.get("error").is_none() && reply["result"].is_object();
        match &mut document.phase {
            RouteDocumentPhase::Requested
                if original
                    && success
                    && command.request.phase == "request"
                    && command.command.method() == "Fetch.continueRequest" =>
            {
                document.phase = RouteDocumentPhase::Acknowledged;
            }
            RouteDocumentPhase::Aborted {
                interception_expired,
                replacement,
            } => {
                if original
                    && command.request.phase == "response_aborted"
                    && command.command.method() == "Fetch.continueRequest"
                    && invalid_interception_id(&reply["error"])
                {
                    *interception_expired = true;
                } else if success
                    && let Some(replacement) = replacement
                    && command.request_id.as_deref() == Some(replacement.interception_id.as_str())
                {
                    match (command.request.phase, command.command.method()) {
                        ("request", "Fetch.continueRequest") => replacement.continued = true,
                        ("response_headers", "Fetch.fulfillRequest") => {
                            replacement.fulfilled = true
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn expired_aborted_document(&self) -> bool {
        !self.invalidated
            && matches!(
                self.document,
                Some(RouteDocument {
                    phase: RouteDocumentPhase::Aborted {
                        interception_expired: true,
                        ..
                    },
                    ..
                })
            )
    }

    fn replacement_committed(&self) -> bool {
        matches!(&self.document, Some(RouteDocument {
            phase: RouteDocumentPhase::Aborted {
                interception_expired: true,
                replacement: Some(RouteReplacement { continued: true, fulfilled: true, response_loader: Some(loader), .. }),
            },
            ..
        }) if self.committed_loader.as_ref() == Some(loader))
    }

    fn document_aborted(&self) -> bool {
        matches!(
            self.document,
            Some(RouteDocument {
                phase: RouteDocumentPhase::Aborted { .. },
                ..
            })
        )
    }

    fn replacement_response(&self, command: &PausedNetworkCommand) -> bool {
        matches!(&self.document, Some(RouteDocument {
            phase: RouteDocumentPhase::Aborted {
                replacement: Some(replacement),
                ..
            },
            ..
        }) if command.request_id.as_deref() == Some(replacement.interception_id.as_str())
            && command.network_id == self.network_id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InitialNavigation {
    BeforeDocumentHeaders,
    AfterDocumentHeaders,
}

enum FilterCommand {
    Required(&'static str),
    DenyReadOnlySubresource,
    ResumeAbortedInitialDocument,
}

struct PausedNetworkCommand {
    command: FilterCommand,
    request: NetworkGuardRequest,
    session: Option<String>,
    network_id: Option<String>,
    request_id: Option<String>,
}

impl PausedNetworkCommand {
    fn new(command: FilterCommand, request: NetworkGuardRequest, event: &Value) -> Self {
        Self {
            command,
            request,
            session: event["sessionId"].as_str().map(str::to_owned),
            network_id: event["params"]["networkId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            request_id: if request.resource == "document" {
                event["params"]["requestId"].as_str().map(str::to_owned)
            } else {
                None
            },
        }
    }
}

fn invalid_interception_id(error: &Value) -> bool {
    error["code"] == -32602 && error["message"] == "Invalid InterceptionId."
}

impl FilterCommand {
    fn method(&self) -> &'static str {
        match self {
            Self::Required(method) => method,
            Self::DenyReadOnlySubresource => "Fetch.failRequest",
            Self::ResumeAbortedInitialDocument => "Fetch.continueRequest",
        }
    }
}

enum PendingNetwork {
    // Network and Fetch are independent domains. An early announcement
    // blocks observation until interception or a terminal transport event.
    // Only a matching source Ping carries a URL for the later Fetch pause.
    Announced(Option<String>),
    Loading,
    ReadOnlyDocument(String),
    FetchHeaders(String),
    BodyBytes(u64),
    Ping { url: String, departing: bool },
    SourcePing,
    AnsweredPing,
}

impl PendingNetwork {
    fn needs_settlement(kind: Option<&str>, method: Option<&str>) -> bool {
        kind == Some("Document") || !matches!(method, Some("GET" | "HEAD" | "OPTIONS"))
    }

    fn correlate_ping(&mut self, params: &Value, route: &RouteNavigation) {
        *self = match self {
            Self::Ping { url, .. } if route.source_ping(params) == Some(url.as_str()) => {
                Self::SourcePing
            }
            Self::Ping { .. } | Self::SourcePing | Self::AnsweredPing => Self::Loading,
            _ => return,
        };
    }

    fn observes_completion(&mut self, method: &str, params: &Value) -> bool {
        match method {
            // Both end the browser request. Neither establishes an external effect.
            "Network.loadingFinished" | "Network.loadingFailed" => return true,
            _ if matches!(self, Self::Announced(_)) => {
                if method != "Network.requestWillBeSentExtraInfo" {
                    *self = Self::Announced(None);
                }
            }
            "Network.requestWillBeSent" if params["redirectResponse"].is_object() => {
                *self = Self::Loading;
            }
            "Network.requestWillBeSent"
                if matches!(self, Self::ReadOnlyDocument(url)
                    if params["request"]["url"].as_str() != Some(url.as_str())
                        || !matches!(params["request"]["method"].as_str(), Some("GET" | "HEAD"))) =>
            {
                *self = Self::Loading;
            }
            "Network.responseReceivedExtraInfo"
                if matches!(
                    self,
                    Self::Ping { .. } | Self::SourcePing | Self::AnsweredPing
                ) =>
            {
                *self = if matches!(self, Self::SourcePing)
                    && matches!(params["statusCode"].as_u64(), Some(200..=299))
                    && params["headers"].is_object()
                {
                    Self::AnsweredPing
                } else {
                    Self::Loading
                };
            }
            "Network.responseReceived" => {
                let length = match self {
                    Self::FetchHeaders(url)
                        if params["response"]["url"].as_str() == Some(url.as_str())
                            && matches!(params["type"].as_str(), Some("Fetch" | "XHR"))
                            && params["response"]["protocol"] == "http/1.1"
                            && params["response"]["status"].as_u64() == Some(200) =>
                    {
                        Self::unencoded_body_length(&params["response"]["headers"])
                    }
                    _ => None,
                };
                *self = length.map_or(Self::Loading, Self::BodyBytes);
            }
            "Network.dataReceived" => {
                if let Self::BodyBytes(remaining) = self {
                    match params["dataLength"]
                        .as_u64()
                        .and_then(|size| remaining.checked_sub(size))
                    {
                        Some(0) => return true,
                        Some(left) => *remaining = left,
                        None => *self = Self::Loading,
                    }
                }
            }
            _ => {}
        }
        false
    }

    // A page can consume fetch headers without reading the body. Chrome then
    // reports its delivered bytes but may withhold loadingFinished. Count those
    // bytes only for an HTTP/1.1 response framed by an unambiguous length.
    fn unencoded_body_length(headers: &Value) -> Option<u64> {
        let mut length = None;
        for (name, value) in headers.as_object()? {
            if ["transfer-encoding", "content-encoding", "content-range"]
                .iter()
                .any(|excluded| name.eq_ignore_ascii_case(excluded))
            {
                return None;
            }
            if name.eq_ignore_ascii_case("content-length") {
                let value = value.as_str()?;
                if length.is_some() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                length = Some(value.parse().ok()?);
            }
        }
        length.filter(|size| *size > 0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PageGrant {
    WebSocket(String),
    Redirect(String),
    AppendQuery(String),
}

enum ExtractionPolicy {
    ExistingChrome,
    Isolated(Option<PageGrant>),
}

enum ExtractionRedirect {
    Initial,
    Pending(String),
    Followed,
}

struct ExtractionDocument {
    session: String,
    expected_url: String,
    network_url: String,
    main_frame: String,
    generation: u64,
    invalidated: bool,
    initial_request: Option<String>,
    redirect: ExtractionRedirect,
    policy: ExtractionPolicy,
    last_socket_data: Option<Instant>,
    navigation: Option<(String, String)>,
    committed_loader: Option<String>,
    loading_started: bool,
}

impl ExtractionDocument {
    fn has_socket(&self) -> bool {
        matches!(
            self.policy,
            ExtractionPolicy::Isolated(Some(PageGrant::WebSocket(_)))
        )
    }

    fn redirect_location(&self, params: &Value) -> Option<String> {
        use crate::native_policy::{Classification, classify};
        let status = params["responseStatusCode"].as_u64()?;
        if !matches!(self.redirect, ExtractionRedirect::Initial)
            || !matches!(status, 301 | 302 | 303 | 307 | 308)
            || self.expected_url.contains('#')
        {
            return None;
        }
        let mut locations = params["responseHeaders"].as_array()?.iter().filter(|h| {
            h["name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("location"))
        });
        let location = locations.next()?["value"].as_str()?;
        let source = reqwest::Url::parse(&self.expected_url).ok()?;
        let target = source.join(location).ok()?;
        if locations.next().is_some()
            || source.origin() != target.origin()
            || target.fragment().is_some()
            || !target.username().is_empty()
            || target.password().is_some()
        {
            return None;
        }
        let ExtractionPolicy::Isolated(grant) = &self.policy else {
            return None;
        };
        let allowed = match grant {
            Some(PageGrant::Redirect(exact)) => {
                source.query().is_none() && target.as_str() == exact
            }
            Some(PageGrant::AppendQuery(key)) => {
                // The site can append only the declared opaque value. Keep
                // the original path and query byte-for-byte, including order.
                let token = target
                    .as_str()
                    .strip_prefix(source.as_str())?
                    .strip_prefix('&')?
                    .strip_prefix(key)?
                    .strip_prefix('=')?;
                source.query().is_some_and(|q| !q.is_empty())
                    && !source.query_pairs().any(|(name, _)| name == key.as_str())
                    && (1..=4096).contains(&token.len())
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
            }
            // By default permit only a strict prefix of the checked URL.
            None => permanent_slash_removal(source.as_str(), target.as_str(), status),
            Some(PageGrant::WebSocket(_)) => false,
        };
        (allowed && classify(target.as_str(), &[], false) == Classification::Ordinary)
            .then(|| target.into())
    }

    fn admit_document(&mut self, params: &Value, id: &str, url: &str, response: bool) -> bool {
        if self.invalidated
            || params["frameId"] != self.main_frame
            || params["request"]["method"] != "GET"
            || id.is_empty()
            || self.committed_loader.is_some()
            || self.navigation.is_some()
        {
            return false;
        }
        if response {
            if url != self.network_url || self.initial_request.as_deref() != Some(id) {
                return false;
            }
            // Only a proven redirect may skip CSP injection. Other 3xx
            // responses can carry a renderable body, e.g. 300 without Location.
            if matches!(params["responseStatusCode"].as_u64(), Some(300..=399)) {
                let Some(target) = self.redirect_location(params) else {
                    return false;
                };
                self.redirect = ExtractionRedirect::Pending(target);
            }
            return true;
        }
        if let Some(previous) = &self.initial_request {
            if params["redirectedRequestId"] != *previous
                || id == previous
                || !matches!(&self.redirect, ExtractionRedirect::Pending(target) if target == url)
            {
                return false;
            }
            self.redirect = ExtractionRedirect::Followed;
            self.expected_url = url.to_owned();
            self.network_url = url.to_owned();
        } else if url != self.network_url || params.get("redirectedRequestId").is_some() {
            return false;
        }
        self.initial_request = Some(id.to_owned());
        true
    }
}

impl Cdp {
    fn connect(endpoint: &str, deadline: Instant) -> BrowserResult<Self> {
        let address = endpoint
            .strip_prefix("ws://127.0.0.1:")
            .and_then(|rest| rest.split('/').next())
            .ok_or_else(|| failure("Chrome returned a non-loopback CDP endpoint"))?;
        let port = address.parse::<u16>()?;
        let connect_deadline = deadline.min(Instant::now() + CDP_CONNECT_TIMEOUT);
        let remaining = connect_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(failure(
                "CDP connection deadline exceeded before TCP connect",
            ));
        }
        let stream = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            remaining.min(Duration::from_secs(2)),
        )
        .map_err(|error| failure(format!("CDP TCP connection failed: {error}")))?;

        // Chrome can publish its listening port before it answers the upgrade.
        // Resume the handshake on this socket, preserving any bytes already read.
        let stream = CdpSocket {
            stream,
            deadline: None,
        };
        stream.set_nonblocking(true)?;
        let mut handshake = tungstenite::client(endpoint, stream);
        while let Err(HandshakeError::Interrupted(pending)) = handshake {
            let remaining = connect_deadline.saturating_duration_since(Instant::now());
            thread::sleep(remaining.min(Duration::from_millis(10)));
            if Instant::now() >= connect_deadline {
                return Err(failure("CDP WebSocket handshake timed out"));
            }
            handshake = pending.handshake();
        }
        if Instant::now() >= connect_deadline {
            return Err(failure("CDP WebSocket handshake timed out"));
        }
        let (socket, _) = handshake
            .map_err(|error| failure(format!("CDP WebSocket handshake failed: {error}")))?;
        socket.get_ref().set_nonblocking(false)?;
        socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(250)))?;
        socket
            .get_ref()
            .set_write_timeout(Some(Duration::from_secs(2)))?;
        Ok(Self {
            socket,
            next_id: 0,
            deadline,
            batch_observer: batch_activity::Observer::default(),
            #[cfg(test)]
            batch_journal: None,
            origin_filter: None,
            filter_commands: std::collections::HashMap::new(),
            document_responses: std::collections::HashMap::new(),
            pending_network: std::collections::HashMap::new(),
            track_announcements: false,
            read_tracker: ReadTracker::default(),
            action_reads: None,
            navigation_activity: 0,
            settled_activity: 0,
            confirm_snapshot_after: None,
            initial_navigation: None,
            initial_route: InitialRoute::default(),
            extraction: None,
            route_navigation: None,
        })
    }

    fn begin_action_reads(&mut self, frame: &str, loader: &str) {
        self.action_reads = self
            .track_announcements
            .then(|| self.read_tracker.begin(frame, loader));
    }

    fn restrict_origin(
        &mut self,
        session: &str,
        origin: &str,
        task_cache: bool,
    ) -> BrowserResult<()> {
        self.restrict_requests(session, origin, None, task_cache)
    }

    fn restrict_extraction(
        &mut self,
        session: &str,
        url: &reqwest::Url,
        policy: ExtractionPolicy,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let tree =
            self.call_with_guard("Page.getFrameTree", json!({}), Some(session), Some(guard))?;
        let main_frame = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("document_changed"))?
            .to_owned();
        let mut network_url = url.clone();
        network_url.set_fragment(None);
        self.extraction = Some(ExtractionDocument {
            session: session.to_owned(),
            expected_url: url.to_string(),
            network_url: network_url.to_string(),
            main_frame,
            generation: 0,
            invalidated: false,
            initial_request: None,
            redirect: ExtractionRedirect::Initial,
            policy,
            last_socket_data: None,
            navigation: None,
            committed_loader: None,
            loading_started: false,
        });
        self.restrict_requests(
            session,
            &url.origin().ascii_serialization(),
            Some(guard),
            false,
        )
    }

    fn extraction_generation(&self) -> BrowserResult<u64> {
        let document = self
            .extraction
            .as_ref()
            .ok_or_else(|| failure("document_changed"))?;
        if document.invalidated {
            return Err(failure("document_changed"));
        }
        Ok(document.generation)
    }

    fn frame_document_url(frame: &Value) -> Option<String> {
        let mut url = reqwest::Url::parse(frame["url"].as_str()?).ok()?;
        if let Some(fragment) = frame["urlFragment"].as_str() {
            url.set_fragment(Some(fragment.strip_prefix('#')?));
        }
        Some(url.to_string())
    }

    fn bind_extraction_navigation(&mut self, navigation: &Value) -> BrowserResult<()> {
        let document = self
            .extraction
            .as_mut()
            .ok_or_else(|| failure("document_changed"))?;
        let frame = navigation["frameId"]
            .as_str()
            .ok_or_else(|| failure("document_changed"))?;
        let loader = navigation["loaderId"]
            .as_str()
            .filter(|loader| !loader.is_empty())
            .ok_or_else(|| failure("document_changed"))?;
        if document.invalidated
            || matches!(document.redirect, ExtractionRedirect::Pending(_))
            || frame != document.main_frame
            || document.navigation.is_some()
            || document.initial_request.is_none()
            || document
                .committed_loader
                .as_deref()
                .is_some_and(|committed| committed != loader)
        {
            return Err(failure("document_changed"));
        }
        document.navigation = Some((frame.to_owned(), loader.to_owned()));
        Ok(())
    }

    fn restrict_requests(
        &mut self,
        session: &str,
        origin: &str,
        guard: Option<&dyn Fn() -> BrowserResult<()>>,
        task_cache: bool,
    ) -> BrowserResult<()> {
        self.origin_filter = Some((session.to_owned(), origin.to_owned()));
        self.call_with_guard("Network.enable", json!({}), Some(session), guard)?;
        self.call_with_guard(
            "Network.setBypassServiceWorker",
            json!({"bypass":true}),
            Some(session),
            guard,
        )?;
        self.call_with_guard(
            "Network.setCacheDisabled",
            json!({"cacheDisabled":!task_cache}),
            Some(session),
            guard,
        )?;
        self.call_with_guard(
            "Fetch.enable",
            json!({"patterns":[{"urlPattern":"*","requestStage":"Request"},{"urlPattern":"*","resourceType":"Document","requestStage":"Response"}]}),
            Some(session),
            guard,
        )?;
        Ok(())
    }

    fn send_message(
        &mut self,
        message: Message,
        limits: Option<ProbeLimits<'_>>,
        kind: CommandKind,
    ) -> BrowserResult<()> {
        let Some(limits) = limits else {
            self.socket.send(message)?;
            return Ok(());
        };
        (limits.guard)()?;
        if Instant::now() >= limits.deadline {
            return Err(CdpWriteNotStarted.into());
        }
        // A nonblocking write can retain a partially sent frame. Queue it only
        // once, then flush that same frame until complete or the deadline.
        // For an optional UI poll, perform the first nonblocking flush as
        // part of send. A slow guard between queueing and flushing can expire
        // the short poll with a frame still buffered. Once fully sent, a late
        // reply can be ignored by ID. Fetch and input retain both checks.
        let result = if kind == CommandKind::UiProbe {
            self.socket.send(message)
        } else {
            self.socket.write(message)
        };
        match result {
            Ok(()) if kind == CommandKind::UiProbe => return Ok(()),
            Ok(()) => {}
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::TimedOut => {
                return Err(failure("CDP probe write deadline exceeded"));
            }
            Err(error) => return Err(error.into()),
        }
        loop {
            (limits.guard)()?;
            let remaining = limits.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(failure("CDP probe write deadline exceeded"));
            }
            match self.socket.flush() {
                Ok(()) => return Ok(()),
                Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(remaining.min(Duration::from_millis(2)));
                }
                Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::TimedOut => {
                    return Err(failure("CDP probe write deadline exceeded"));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn handle_paused_request(
        &mut self,
        event: &Value,
        limits: Option<ProbeLimits<'_>>,
    ) -> BrowserResult<()> {
        let (session, origin) = self
            .origin_filter
            .as_ref()
            .ok_or_else(|| failure("unexpected paused network request"))?;
        if event["sessionId"] != *session {
            return Err(failure("network request came from an unguarded session"));
        }
        let request_id = event["params"]["requestId"]
            .as_str()
            .ok_or_else(|| failure("paused request ID missing"))?;
        let url = event["params"]["request"]["url"]
            .as_str()
            .ok_or_else(|| failure("paused request URL missing"))?;
        let resource_type = event["params"]["resourceType"].as_str();
        let document_request = resource_type == Some("Document");
        let response_status = event["params"].get("responseStatusCode");
        let response_headers = event["params"].get("responseHeaders");
        let response_error = event["params"].get("responseErrorReason");
        if document_request
            && (response_status.is_some() || response_headers.is_some())
            && self.initial_navigation.is_some()
        {
            self.initial_navigation = Some(InitialNavigation::AfterDocumentHeaders);
        }
        let document_response = response_status.is_some() || response_error.is_some();
        let mut extraction_request_allowed = true;
        if let Some(document) = self.extraction.as_mut()
            && document_request
        {
            extraction_request_allowed =
                document.admit_document(&event["params"], request_id, url, document_response);
            if !extraction_request_allowed {
                document.invalidated = true;
            }
        }
        let http_method = event["params"]["request"]["method"].as_str();
        let read_only_allowed =
            self.extraction.is_none() || matches!(http_method, Some("GET" | "HEAD"));
        let allow = extraction_request_allowed
            && read_only_allowed
            && reqwest::Url::parse(url).ok().is_some_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.origin().ascii_serialization() == *origin
            });
        let request = NetworkGuardRequest::from_paused(event, allow);
        if INPUT_READINESS_ENABLED && self.track_announcements {
            self.read_tracker.observe(
                self.action_reads.as_mut(),
                "Fetch.requestPaused",
                &event["params"],
                Some(allow),
            );
        }
        if self.filter_commands.len() >= 4096 {
            return Err(failure("network guard queue limit"));
        }
        let wait_for_completion = PendingNetwork::needs_settlement(resource_type, http_method);
        let network_id = event["params"]["networkId"].as_str();
        let aborted_initial_document = self.initial_navigation
            == Some(InitialNavigation::BeforeDocumentHeaders)
            && allow
            && document_request
            && http_method == Some("GET")
            && response_status.is_none()
            && response_headers.is_none()
            && response_error.and_then(Value::as_str) == Some("Aborted")
            && network_id.and_then(|id| self.pending_network.get(id)).is_some_and(
                |pending| matches!(pending, PendingNetwork::ReadOnlyDocument(initial) if initial == url),
            );
        if let Some(id) = network_id {
            let announced = match self.pending_network.get(id) {
                Some(PendingNetwork::Announced(_)) => self.pending_network.remove(id),
                _ => None,
            };
            // A second interception for this network ID may be a redirect,
            // a response, or a request with changed semantics. Only the
            // original request stage may qualify for supplemental settlement.
            if let Some(
                pending @ (PendingNetwork::ReadOnlyDocument(_)
                | PendingNetwork::Ping { .. }
                | PendingNetwork::SourcePing
                | PendingNetwork::AnsweredPing),
            ) = self.pending_network.get_mut(id)
            {
                *pending = PendingNetwork::Loading;
            }
            if allow && wait_for_completion {
                self.pending_network
                    .entry(id.to_owned())
                    .or_insert_with(|| {
                        if document_request
                            && !document_response
                            && !id.is_empty()
                            && event["params"].get("redirectedRequestId").is_none()
                            && matches!(http_method, Some("GET" | "HEAD"))
                        {
                            PendingNetwork::ReadOnlyDocument(url.to_owned())
                        } else if !document_response
                            && !id.is_empty()
                            && response_headers.is_none()
                            && http_method == Some("POST")
                            && resource_type == Some("Ping")
                            && event["params"].get("redirectedRequestId").is_none()
                            && self.route_navigation.as_ref().is_some_and(|route| {
                                route.unchecked
                                    && !route.invalidated
                                    && event["params"]["frameId"] == route.frame
                            })
                        {
                            match announced {
                                Some(PendingNetwork::Announced(Some(sent))) if sent == url => {
                                    PendingNetwork::SourcePing
                                }
                                Some(_) => PendingNetwork::Loading,
                                None => PendingNetwork::Ping {
                                    url: url.to_owned(),
                                    departing: self.route_navigation.as_ref().is_some_and(
                                        |route| {
                                            route.native_navigation()
                                                && route.committed_loader.is_none()
                                                && route.network_id.as_deref() != Some(id)
                                                && route.has_source_referrer(
                                                    &event["params"]["request"]["headers"],
                                                )
                                        },
                                    ),
                                },
                            }
                        } else if !document_response
                            && matches!(
                                event["params"]["resourceType"].as_str(),
                                Some("Fetch" | "XHR")
                            )
                        {
                            PendingNetwork::FetchHeaders(url.to_owned())
                        } else {
                            PendingNetwork::Loading
                        }
                    });
            }
        }
        self.next_id += 1;
        let id = self.next_id;
        let response_code = response_status.and_then(Value::as_u64);
        let (method, params) = if allow
            && response_code.is_some_and(|code| (300..400).contains(&code) || code == 204)
        {
            ("Fetch.continueResponse", json!({"requestId":request_id}))
        } else if allow && response_code.is_some() {
            let mut headers = event["params"]["responseHeaders"]
                .as_array()
                .cloned()
                .ok_or_else(|| failure("document response headers missing"))?;
            // A response policy applies before any page script runs. Limit
            // unsupported browsing contexts and transports to the owned page.
            let policy = if let Some(document) = &self.extraction {
                let mut policy = format!(
                    "sandbox allow-scripts allow-same-origin; base-uri 'self'; form-action 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; connect-src {origin}"
                );
                // Only operator configuration can add a validated WSS source.
                // Fetch interception still denies cross-origin HTTP requests.
                if let ExtractionPolicy::Isolated(Some(PageGrant::WebSocket(endpoint))) =
                    &document.policy
                {
                    policy.push(' ');
                    policy.push_str(endpoint);
                }
                policy
            } else {
                format!(
                    "sandbox allow-scripts allow-same-origin allow-forms; base-uri 'self'; form-action {origin}; frame-src 'none'; worker-src 'none'; object-src 'none'; connect-src {origin}"
                )
            };
            headers.push(json!({"name":"Content-Security-Policy","value":policy}));
            // HTTP/2 has no reason phrase. Let Chrome derive the canonical
            // phrase from the status code when reconstructing the response.
            self.document_responses.insert(id,json!({"requestId":request_id,"responseCode":event["params"]["responseStatusCode"],"responseHeaders":headers}));
            ("Fetch.getResponseBody", json!({"requestId":request_id}))
        } else if allow && document_response {
            ("Fetch.continueRequest", json!({"requestId":request_id}))
        } else if allow {
            (
                "Fetch.continueRequest",
                json!({"requestId":request_id,"interceptResponse":document_request}),
            )
        } else {
            (
                "Fetch.failRequest",
                json!({"requestId":request_id,"errorReason":"BlockedByClient"}),
            )
        };
        self.send_message(
            Message::Text(
                json!({"id":id,"method":method,"sessionId":session,"params":params})
                    .to_string()
                    .into(),
            ),
            limits,
            CommandKind::Regular,
        )?;
        let command = if aborted_initial_document {
            FilterCommand::ResumeAbortedInitialDocument
        } else if !allow
            && resource_type.is_some_and(|kind| !kind.is_empty() && kind != "Document")
            && !document_response
            && matches!(http_method, Some("GET" | "HEAD"))
        {
            FilterCommand::DenyReadOnlySubresource
        } else {
            FilterCommand::Required(method)
        };
        self.filter_commands
            .insert(id, PausedNetworkCommand::new(command, request, event));
        Ok(())
    }

    fn starts_activity(&self, event: &Value) -> bool {
        let kind = match event["method"].as_str() {
            Some("Fetch.requestPaused") => "resourceType",
            Some("Network.requestWillBeSent") if self.track_announcements => "type",
            Some(
                "Page.frameNavigated" | "Page.navigatedWithinDocument" | "Page.documentOpened",
            ) if self.track_announcements => return true,
            _ => return false,
        };
        PendingNetwork::needs_settlement(
            event["params"][kind].as_str(),
            event["params"]["request"]["method"].as_str(),
        )
    }

    fn process_network_event(
        &mut self,
        event: &Value,
        limits: Option<ProbeLimits<'_>>,
    ) -> BrowserResult<bool> {
        self.batch_observer.observe(event);
        #[cfg(test)]
        if let Some(witness) = BATCH_WITNESS.get()
            && event["method"] == "Runtime.consoleAPICalled"
            && self
                .origin_filter
                .as_ref()
                .is_some_and(|(session, _)| event["sessionId"] == *session)
        {
            witness(QualificationEvent::Console(&event["params"]));
        }
        #[cfg(test)]
        if let Some(journal) = &mut self.batch_journal {
            journal.observe(event);
        }
        if self.initial_navigation.is_some()
            && event["method"] == "Network.requestWillBeSent"
            && event["params"]["type"] == "Document"
            && self
                .origin_filter
                .as_ref()
                .is_some_and(|(session, _)| event["sessionId"] == *session)
        {
            self.initial_route.observe(&event["params"]);
        }
        // Keep evidence even when a write starts and finishes inside one
        // observation or a Fetch pause has no Network ID.
        if self.track_announcements
            && self
                .origin_filter
                .as_ref()
                .is_some_and(|(session, _)| event["sessionId"] == *session)
        {
            if self.starts_activity(event) {
                self.navigation_activity = self.navigation_activity.wrapping_add(1);
                if let Some(reads) = self.action_reads.as_mut() {
                    reads.invalid = true;
                }
            }
            if INPUT_READINESS_ENABLED
                && let Some(method) = event["method"].as_str()
                && method.starts_with("Network.")
            {
                self.read_tracker.observe(
                    self.action_reads.as_mut(),
                    method,
                    &event["params"],
                    None,
                );
            }
        }
        // Chrome can share a Network ID across redirect hops. Keep a matching
        // cancellation as diagnostic evidence for the network chain.
        if event["method"] == "Network.loadingFailed"
            && event["params"]["canceled"] == true
            && event["params"]["errorText"] == "net::ERR_ABORTED"
            && self
                .origin_filter
                .as_ref()
                .is_some_and(|(session, _)| event["sessionId"] == *session)
            && let Some(network_id) = event["params"]["requestId"]
                .as_str()
                .filter(|id| !id.is_empty())
        {
            for command in self.filter_commands.values_mut() {
                if command.session.as_deref() == event["sessionId"].as_str()
                    && command.network_id.as_deref() == Some(network_id)
                {
                    command.request.network_cancellation_observed = true;
                }
            }
        }
        if self
            .origin_filter
            .as_ref()
            .is_some_and(|(session, _)| event["sessionId"] == *session)
            && let Some(route) = self.route_navigation.as_mut()
        {
            route.observe(event);
        }
        if let Some(document) = self.extraction.as_mut()
            && event["sessionId"] == document.session
        {
            if document.has_socket() && event["method"] == "Network.webSocketFrameReceived" {
                // A timestamp is enough. Never retain the frame payload.
                document.last_socket_data = Some(Instant::now());
            }
            let frame = &event["params"]["frame"];
            let main_navigation =
                event["method"] == "Page.frameNavigated" && frame["parentId"].is_null();
            let main_update = matches!(
                event["method"].as_str(),
                Some("Page.navigatedWithinDocument" | "Page.frameStartedLoading")
            ) && event["params"]["frameId"] == document.main_frame;
            let document_opened =
                event["method"] == "Page.documentOpened" && frame["id"] == document.main_frame;
            if main_navigation || main_update || document_opened {
                document.generation += 1;
                if document_opened {
                    document.invalidated = true;
                } else if main_navigation {
                    let loader = frame["loaderId"]
                        .as_str()
                        .filter(|loader| !loader.is_empty());
                    if frame["id"] != document.main_frame
                        || loader.is_none()
                        || document.committed_loader.is_some()
                        || Self::frame_document_url(frame).as_deref()
                            != Some(document.expected_url.as_str())
                        || document
                            .navigation
                            .as_ref()
                            .is_some_and(|(_, initial)| Some(initial.as_str()) != loader)
                    {
                        document.invalidated = true;
                    }
                    if document.committed_loader.is_none() {
                        document.committed_loader = loader.map(str::to_owned);
                    }
                } else if event["method"] == "Page.frameStartedLoading" {
                    if document.loading_started || document.committed_loader.is_some() {
                        document.invalidated = true;
                    }
                    document.loading_started = true;
                } else if let Some(url) = event["params"]["url"].as_str()
                    && url != document.expected_url
                {
                    document.invalidated = true;
                }
            }
        }
        if let Some(mut response) = event["id"]
            .as_u64()
            .and_then(|id| self.document_responses.remove(&id))
        {
            use base64::Engine;
            let mut command = self
                .filter_commands
                .remove(&event["id"].as_u64().unwrap())
                .ok_or_else(|| failure("document response command context missing"))?;
            if self
                .route_navigation
                .as_ref()
                .is_some_and(|route| route.replacement_response(&command))
                && command.session.as_deref() != event["sessionId"].as_str()
            {
                return Err(failure("document response session mismatch"));
            }
            if let Some(error) = event.get("error") {
                return Err(NetworkGuardCommandError::from_response(
                    "Fetch.getResponseBody",
                    error,
                    command.request,
                )
                .into());
            }
            let body = event["result"]["body"]
                .as_str()
                .ok_or_else(|| failure("document body missing"))?;
            if body.len() > 16 * 1024 * 1024 {
                return Err(failure("document body exceeds transport limit"));
            }
            let bytes = if event["result"]["base64Encoded"] == true {
                base64::engine::general_purpose::STANDARD.decode(body)?
            } else {
                body.as_bytes().to_vec()
            };
            let headers = response["responseHeaders"]
                .as_array_mut()
                .ok_or_else(|| failure("document response headers missing"))?;
            headers.retain(|header| {
                !header["name"].as_str().is_some_and(|name| {
                    ["content-encoding", "content-length", "transfer-encoding"]
                        .iter()
                        .any(|excluded| name.eq_ignore_ascii_case(excluded))
                })
            });
            headers.push(json!({"name":"Content-Length","value":bytes.len().to_string()}));
            response["body"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
            self.next_id += 1;
            let id = self.next_id;
            self.send_message(Message::Text(json!({"id":id,"method":"Fetch.fulfillRequest","params":response,"sessionId":self.origin_filter.as_ref().unwrap().0}).to_string().into()), limits, CommandKind::Regular)?;
            command.command = FilterCommand::Required("Fetch.fulfillRequest");
            self.filter_commands.insert(id, command);
            return Ok(true);
        }
        if event["method"] == "Fetch.requestPaused" {
            self.handle_paused_request(event, limits)?;
            return Ok(true);
        }
        if self
            .origin_filter
            .as_ref()
            .is_some_and(|(session, _)| event["sessionId"] == *session)
            && let Some(method) = event["method"].as_str()
            && let Some(id) = event["params"]["requestId"].as_str()
            && method.starts_with("Network.")
        {
            if let Some(pending) = self.pending_network.get_mut(id) {
                if method == "Network.requestWillBeSent"
                    && let Some(route) = &self.route_navigation
                {
                    pending.correlate_ping(&event["params"], route);
                }
                // During unload Chrome can omit both the loader announcement
                // and loadingFinished. Require the same source on the paused
                // request before commit and the wire headers after commit.
                if method == "Network.requestWillBeSentExtraInfo"
                    && let PendingNetwork::Ping { departing, .. } = pending
                    && std::mem::take(departing)
                    && self.route_navigation.as_ref().is_some_and(|route| {
                        route.left_source_document()
                            && route.has_source_referrer(&event["params"]["headers"])
                    })
                {
                    *pending = PendingNetwork::SourcePing;
                }
                if pending.observes_completion(method, &event["params"]) {
                    self.pending_network.remove(id);
                }
                return Ok(true);
            }
            if self.track_announcements
                && method == "Network.requestWillBeSent"
                && PendingNetwork::needs_settlement(
                    event["params"]["type"].as_str(),
                    event["params"]["request"]["method"].as_str(),
                )
            {
                if self.pending_network.len() >= 4096 {
                    return Err(failure("network guard queue limit"));
                }
                let ping = self
                    .route_navigation
                    .as_ref()
                    .and_then(|route| route.source_ping(&event["params"]))
                    .map(str::to_owned);
                self.pending_network
                    .insert(id.to_owned(), PendingNetwork::Announced(ping));
                return Ok(true);
            }
        }
        if let Some(command) = event["id"]
            .as_u64()
            .and_then(|id| self.filter_commands.remove(&id))
        {
            if let Some(route) = self.route_navigation.as_mut() {
                route.observe_guard_reply(&command, event);
            }
            // These requests can lose their interception before Chrome handles
            // the reply. A missing aborted job leaves navigation pending.
            if let Some(error) = event.get("error")
                && !(matches!(
                    command.command,
                    FilterCommand::DenyReadOnlySubresource
                        | FilterCommand::ResumeAbortedInitialDocument
                ) && invalid_interception_id(error))
            {
                return Err(NetworkGuardCommandError::from_response(
                    command.command.method(),
                    error,
                    command.request,
                )
                .into());
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// Drain request-stage pauses and wait for their network completions before
    /// observing the next action. Pending commands are never replayed.
    fn settle_network(&mut self) -> BrowserResult<()> {
        // Use the same bounded poll as guarded observations. A blocking read
        // would extend the 150 ms quiet window to the socket's receive timeout.
        self.settle_network_guarded(&|| Ok(()))
    }

    fn settle_network_guarded(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.settle_network_until(Instant::now() + NETWORK_SETTLE_TIMEOUT, guard)
    }

    fn settle_extraction(&mut self, guard: &dyn Fn() -> BrowserResult<()>) -> BrowserResult<()> {
        // An open socket never goes idle in the HTTP sense. Keep servicing
        // intercepted requests while waiting for the first burst and its render.
        const STREAM_LIMIT: Duration = Duration::from_secs(10);
        const STREAM_QUIET: Duration = Duration::from_millis(1800);
        if !self
            .extraction
            .as_ref()
            .is_some_and(ExtractionDocument::has_socket)
        {
            return self.settle_network_guarded(guard);
        }
        let deadline = Instant::now() + STREAM_LIMIT;
        loop {
            self.settle_network_until(deadline, guard)?;
            self.extraction_generation()?;
            if Instant::now() + NETWORK_QUIET_WINDOW >= deadline
                || self
                    .extraction
                    .as_ref()
                    .and_then(|doc| doc.last_socket_data)
                    .is_some_and(|at| at.elapsed() >= STREAM_QUIET)
            {
                return Ok(());
            }
        }
    }

    fn settle_network_until(
        &mut self,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.wait_for_network(deadline, guard, NetworkWait::Fresh)
    }

    fn resume_network_settlement(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.wait_for_network(
            Instant::now() + NETWORK_SETTLE_TIMEOUT,
            guard,
            NetworkWait::Resume,
        )
    }

    fn wait_for_network(
        &mut self,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
        wait: NetworkWait<'_>,
    ) -> BrowserResult<()> {
        guard()?;
        if self.origin_filter.is_none() {
            return Ok(());
        }
        let limits = ProbeLimits {
            deadline: self.deadline.min(deadline),
            guard,
        };
        self.socket.get_ref().set_nonblocking(true)?;
        self.socket.get_mut().deadline = Some(limits.deadline);
        let result = self.settle_network_with_limits(limits, wait);
        self.socket.get_mut().deadline = None;
        self.socket.get_ref().set_nonblocking(false)?;
        result
    }

    fn settle_network_for_route(
        &mut self,
        link: Option<LinkWait<'_>>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let result = if matches!(link, Some(LinkWait::Navigation(_))) {
            let start = Instant::now();
            self.wait_for_network(
                start + NETWORK_SETTLE_TIMEOUT,
                guard,
                NetworkWait::Navigation(start),
            )
        } else {
            self.settle_network_guarded(guard)
        };
        if let (Err(error), Some(link)) = (&result, link)
            && error.is::<NetworkSettlementTimeout>()
            && Instant::now() < self.deadline
        {
            match link {
                LinkWait::Checked(url) if self.has_only_pending_route(url) => {
                    return self.settle_network_guarded(guard);
                }
                LinkWait::Navigation(url) => {
                    let Some(extension) = self.navigation_wait_extension(url) else {
                        return result;
                    };
                    self.settle_network_until(Instant::now() + extension, guard)?;
                    // A 204 or a cancelled request also drains the queue. Do not
                    // offer the original link again after an uncertain timeout.
                    if self
                        .route_navigation
                        .as_ref()
                        .is_some_and(RouteNavigation::left_source_document)
                    {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        result
    }

    // Acknowledged beacons can coexist with a slow GET. Keep them pending
    // until the matching main-frame commit and the full quiet window.
    fn navigation_wait_extension(&self, expected: &str) -> Option<Duration> {
        let route = self.route_navigation.as_ref()?;
        if !route.native_navigation()
            || route.expected != expected
            || !self.filter_commands.is_empty()
            || !self.document_responses.is_empty()
        {
            return None;
        }
        if route.left_source_document() {
            return self
                .pending_network
                .values()
                .all(|request| matches!(request, PendingNetwork::AnsweredPing))
                .then_some(COMMITTED_ROUTE_GRACE);
        }
        let document = route.network_id.as_ref()?;
        (route.committed_loader.is_none()
            && matches!(self.pending_network.get(document), Some(PendingNetwork::ReadOnlyDocument(url)) if url == expected)
            && self.pending_network.iter().all(|(id, request)| {
                id == document || matches!(request, PendingNetwork::AnsweredPing)
            })).then_some(NETWORK_SETTLE_TIMEOUT)
    }

    fn awaiting_interception(&self) -> bool {
        self.route_navigation.as_ref().is_some_and(|route| {
            route.unchecked
                && !route.invalidated
                && route.anchor_requested
                && route.network_id.is_none()
        })
    }

    fn still_settled(&self) -> bool {
        self.settled_activity == self.navigation_activity && self.network_idle()
    }

    fn network_idle(&self) -> bool {
        self.pending_network.is_empty()
            && self.filter_commands.is_empty()
            && self.document_responses.is_empty()
            && !self.awaiting_interception()
    }

    fn has_only_pending_route(&self, expected: &str) -> bool {
        self.filter_commands.is_empty()
            && self.document_responses.is_empty()
            && self.pending_network.len() == 1
            && self.pending_network.values().any(
                |pending| matches!(pending, PendingNetwork::ReadOnlyDocument(url) if url == expected),
            )
    }

    fn can_repeat_initial_navigation(&self) -> bool {
        self.initial_navigation == Some(InitialNavigation::BeforeDocumentHeaders)
            && self.filter_commands.is_empty()
            && self.pending_network.is_empty()
    }

    // Called only once the socket and quiet window have both drained. Do not
    // discard evidence while another request or command can invalidate it.
    fn drained_after_quiet_window(&mut self) -> bool {
        if self.awaiting_interception()
            || !self.filter_commands.is_empty()
            || !self.document_responses.is_empty()
        {
            return false;
        }
        if !self.pending_network.is_empty()
            && self
                .route_navigation
                .as_ref()
                .is_some_and(RouteNavigation::left_source_document)
            && self
                .pending_network
                .values()
                .all(|p| matches!(p, PendingNetwork::AnsweredPing))
        {
            self.pending_network.clear();
        }
        self.pending_network.is_empty()
    }

    // Record only the blocking state, never request IDs, headers or URLs.
    fn settlement_timeout(&self) -> NetworkSettlementTimeout {
        let reason = if !self.filter_commands.is_empty() {
            "guard_command"
        } else if !self.document_responses.is_empty() {
            "document_response"
        } else if self.awaiting_interception() {
            "interception"
        } else if self.pending_network.len() > 1 {
            "multiple_requests"
        } else {
            match self.pending_network.values().next() {
                None => "quiet_window",
                Some(PendingNetwork::Announced(_)) => "announced",
                Some(PendingNetwork::ReadOnlyDocument(_)) => "document",
                Some(PendingNetwork::FetchHeaders(_)) => "fetch_headers",
                Some(PendingNetwork::BodyBytes(_)) => "body_bytes",
                Some(PendingNetwork::Ping { .. }) => "ping",
                Some(PendingNetwork::SourcePing) => "source_ping",
                Some(PendingNetwork::AnsweredPing) => "answered_ping",
                Some(PendingNetwork::Loading) => "loading",
            }
        };
        NetworkSettlementTimeout(reason)
    }

    fn settle_network_with_limits(
        &mut self,
        limits: ProbeLimits<'_>,
        wait: NetworkWait<'_>,
    ) -> BrowserResult<()> {
        let deadline = limits.deadline;
        // Immediately after action settlement, drain queued events before
        // reusing that quiet window. New effects always start a fresh one.
        let mut quiet_since = match wait {
            NetworkWait::Input(start) | NetworkWait::FreshFrom(start)
                if self.still_settled()
                    && self.action_reads.as_ref().is_some_and(|r| !r.invalid) =>
            {
                Some(start)
            }
            NetworkWait::Resume | NetworkWait::ServeUntil(_) if self.still_settled() => None,
            _ => Some(Instant::now()),
        };
        loop {
            (limits.guard)()?;
            // A decision or a probe timer can finish mid-write. Only a drained quiet window
            // below may advance settled_activity. The caller still revalidates
            // the page and resumes any incomplete wait before input or finish.
            if let NetworkWait::ServeUntil(done) = wait
                && done()
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(self.settlement_timeout().into());
            }
            let message = match self.socket.read() {
                Ok(message) => message,
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    if quiet_since.is_none_or(|t| {
                        wait.quiet_window_complete(
                            Instant::now(),
                            t,
                            self.route_navigation.as_ref(),
                            true,
                        )
                    }) && self.drained_after_quiet_window()
                    {
                        if matches!(wait, NetworkWait::Navigation(_))
                            && let Some(route) = self.route_navigation.as_mut()
                            && let Some(since) = quiet_since
                        {
                            route.scripted_route.record_quiet_window(since.elapsed());
                            let until = since + NETWORK_QUIET_WINDOW;
                            if Instant::now() < until {
                                self.confirm_snapshot_after = Some(until);
                            }
                        }
                        self.settled_activity = self.navigation_activity;
                        if !matches!(wait, NetworkWait::ServeUntil(_)) {
                            return Ok(());
                        }
                        quiet_since = None;
                    }
                    // On watched inputs wake at the end of the quiet interval,
                    // even when less than one socket poll remains. Only the
                    // next guarded read and drain above can finish the wait.
                    let wake = quiet_since
                        .filter(|_| self.action_reads.is_some())
                        .map(|since| since + NETWORK_QUIET_WINDOW)
                        .filter(|end| *end > Instant::now())
                        .map_or(deadline, |end| deadline.min(end));
                    self.socket.get_ref().wait_readable(wake)?;
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if let Message::Text(text) = message {
                let event: Value = serde_json::from_str(&text)?;
                let completing = event["params"]["requestId"]
                    .as_str()
                    .is_some_and(|id| self.pending_network.contains_key(id));
                let effect = self.starts_activity(&event);
                // A decision may take longer than a settlement window. A
                // single blocked Fetch reply must still respect that window.
                let mut event_limits = limits;
                if matches!(wait, NetworkWait::ServeUntil(_)) {
                    event_limits.deadline = deadline.min(Instant::now() + NETWORK_SETTLE_TIMEOUT);
                }
                self.process_call_event(&event, Some(event_limits))?;
                if completing || effect {
                    quiet_since = Some(Instant::now());
                }
                if !matches!(
                    wait,
                    NetworkWait::ServeUntil(_) | NetworkWait::Input(_) | NetworkWait::FreshFrom(_)
                ) && self.network_idle()
                    && quiet_since.is_some_and(|t| {
                        wait.quiet_window_complete(
                            Instant::now(),
                            t,
                            self.route_navigation.as_ref(),
                            false,
                        )
                    })
                {
                    self.settled_activity = self.navigation_activity;
                    return Ok(());
                }
            }
        }
    }

    fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> BrowserResult<Value> {
        let deadline = self.deadline.min(Instant::now() + COMMAND_TIMEOUT);
        if Instant::now() >= deadline {
            return Err(failure("CDP run deadline exceeded"));
        }
        self.call_with_limits(
            method,
            params,
            session,
            deadline,
            None,
            CommandKind::Regular,
        )
    }

    fn call_with_guard(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        guard: Option<&dyn Fn() -> BrowserResult<()>>,
    ) -> BrowserResult<Value> {
        match guard {
            Some(guard) => self.call_until(method, params, session, self.deadline, guard),
            None => self.call(method, params, session),
        }
    }

    fn call_with_limits(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        deadline: Instant,
        network_limits: Option<ProbeLimits<'_>>,
        kind: CommandKind,
    ) -> BrowserResult<Value> {
        let limits = network_limits.map(|limits| ProbeLimits { deadline, ..limits });
        self.next_id += 1;
        let id = self.next_id;
        let mut request = json!({"id": id, "method": method, "params": params});
        if let Some(session_id) = session {
            request["sessionId"] = Value::String(session_id.to_owned());
        }
        self.send_message(Message::Text(request.to_string().into()), limits, kind)
            .map_err(|error| {
                // A read-only probe may expire before it enters the socket
                // buffer. Partial writes and Fetch follow-ups still fail.
                if error.downcast_ref::<CdpWriteNotStarted>().is_some() {
                    CdpProbeTimeout.into()
                } else {
                    error
                }
            })?;
        loop {
            if let Some(limits) = limits {
                (limits.guard)()?;
            }
            if Instant::now() >= deadline {
                if limits.is_some() {
                    return Err(CdpProbeTimeout.into());
                }
                return Err(failure(format!("CDP command timed out: {method}")));
            }
            let message = match self.socket.read() {
                Ok(message) => message,
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if limits.is_some() {
                        self.socket.get_ref().wait_readable(deadline)?;
                    }
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let Message::Text(text) = message else {
                continue;
            };
            let response: Value = serde_json::from_str(&text)?;
            if self.process_call_event(&response, network_limits)? {
                continue;
            }

            if response.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if kind == CommandKind::RouteProbe && response["sessionId"].as_str() != session {
                return Err(failure("CDP reply session mismatch"));
            }
            if let Some(error) = response.get("error") {
                return Err(CdpProtocolError {
                    method: method.to_owned(),
                    code: error["code"].as_i64(),
                    detail: error.clone(),
                }
                .into());
            }
            if response.get("result").is_some() {
                #[cfg(test)]
                if method == "Input.insertText"
                    && let Some(count) = LOSE_FIRST_INSERT_ACK.get()
                {
                    LOSE_FIRST_INSERT_ACK.set(Some(count + 1));
                    if count == 0 {
                        return Err(io::Error::from(io::ErrorKind::ConnectionReset).into());
                    }
                }
                self.batch_observer
                    .acknowledge(method, session, response["sessionId"].as_str());
            }
            return response
                .get("result")
                .cloned()
                .ok_or_else(|| failure("CDP response has no result"));
        }
    }

    fn process_call_event(
        &mut self,
        event: &Value,
        limits: Option<ProbeLimits<'_>>,
    ) -> BrowserResult<bool> {
        // A received Fetch callback can require a write even after an optional UI poll expires.
        let previous = std::mem::replace(
            &mut self.socket.get_mut().deadline,
            limits.map(|limits| limits.deadline),
        );
        let result = self.process_network_event(event, limits);
        self.socket.get_mut().deadline = previous;
        result
    }

    /// Send one read-only observation with a caller-owned deadline. A cutoff
    /// after writing is distinguishable from an uncertain partial write.
    fn call_until(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        self.call_with_deadlines(
            method,
            params,
            session,
            deadline,
            ProbeLimits { deadline, guard },
            CommandKind::Regular,
        )
    }

    fn call_route_probe(
        &mut self,
        method: &str,
        params: Value,
        session: &str,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        self.call_with_deadlines(
            method,
            params,
            Some(session),
            deadline,
            ProbeLimits { deadline, guard },
            CommandKind::RouteProbe,
        )
    }

    fn call_ui_probe(
        &mut self,
        params: Value,
        session: &str,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        self.call_with_deadlines(
            "Runtime.evaluate",
            params,
            Some(session),
            deadline,
            ProbeLimits {
                deadline: Instant::now() + NETWORK_SETTLE_TIMEOUT,
                guard,
            },
            CommandKind::UiProbe,
        )
    }

    fn call_with_deadlines(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        deadline: Instant,
        limits: ProbeLimits<'_>,
        kind: CommandKind,
    ) -> BrowserResult<Value> {
        let deadline = deadline.min(self.deadline);
        let limits = ProbeLimits {
            deadline: limits.deadline.min(self.deadline),
            ..limits
        };
        (limits.guard)()?;
        if Instant::now() >= deadline {
            return Err(CdpProbeTimeout.into());
        }
        self.socket.get_ref().set_nonblocking(true)?;
        self.socket.get_mut().deadline = Some(deadline);
        let result = self.call_with_limits(method, params, session, deadline, Some(limits), kind);
        self.socket.get_mut().deadline = None;
        self.socket.get_ref().set_nonblocking(false)?;
        result
    }

    fn evaluate(&mut self, expression: &str, session: &str) -> BrowserResult<Value> {
        let result = self.call(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true}),
            Some(session),
        )?;
        if result.get("exceptionDetails").is_some() {
            return Err(failure("counter observation raised a JavaScript exception"));
        }
        result
            .pointer("/result/value")
            .cloned()
            .ok_or_else(|| failure("CDP observation has no value"))
    }
}

struct OwnedChrome {
    child: Option<Child>,
    profile: PathBuf,
    cleanup_complete: bool,
}

const OWNED_EXIT_FAST_WINDOW: Duration = Duration::from_millis(250);
const OWNED_EXIT_FAST_POLL: Duration = Duration::from_millis(4);
const OWNED_CHILD_EXIT_GRACE: Duration = Duration::from_secs(2);
const OWNED_CHILD_TERMINATION_GRACE: Duration = Duration::from_secs(2);
#[cfg(unix)]
const OWNED_GROUP_EXIT_GRACE: Duration = Duration::from_secs(4);
#[cfg(unix)]
const OWNED_GROUP_POLL: Duration = Duration::from_millis(100);
const OWNED_PROCESS_POLL: Duration = Duration::from_millis(25);

#[derive(Debug)]
pub(crate) enum OwnedChromeCleanupError {
    ChildWaitFailed,
    ChildExitUnconfirmed,
    TerminationFailed,
    #[cfg(unix)]
    GroupIdentityChanged,
    #[cfg(unix)]
    GroupProbeFailed,
    #[cfg(unix)]
    GroupInventoryUnverified,
    #[cfg(unix)]
    GroupStillPresent,
    ProfileRemoveFailed,
}

impl OwnedChromeCleanupError {
    pub(crate) fn diagnostic(&self) -> BrowserDiagnostic {
        let (stage, code) = match self {
            Self::ChildWaitFailed => ("cleanup_child", "wait_failed"),
            Self::ChildExitUnconfirmed => ("cleanup_child", "exit_unconfirmed"),
            #[cfg(unix)]
            Self::TerminationFailed => ("cleanup_group", "termination_failed"),
            #[cfg(not(unix))]
            Self::TerminationFailed => ("cleanup_child", "termination_failed"),
            #[cfg(unix)]
            Self::GroupIdentityChanged => ("cleanup_group", "identity_changed"),
            #[cfg(unix)]
            Self::GroupProbeFailed => ("cleanup_group", "probe_failed"),
            #[cfg(unix)]
            Self::GroupInventoryUnverified => ("cleanup_group", "inventory_unverified"),
            #[cfg(unix)]
            Self::GroupStillPresent => ("cleanup_group", "still_present"),
            Self::ProfileRemoveFailed => ("cleanup_profile", "remove_failed"),
        };
        BrowserDiagnostic { stage, code }
    }
}

impl std::fmt::Display for OwnedChromeCleanupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let diagnostic = self.diagnostic();
        write!(formatter, "{}: {}", diagnostic.stage, diagnostic.code)
    }
}

impl Error for OwnedChromeCleanupError {}

#[derive(Debug)]
pub(crate) struct OwnedChromeCleanupFailure {
    pub(crate) during_run: Option<Box<dyn Error + Send + Sync>>,
    pub(crate) cleanup: OwnedChromeCleanupError,
}

impl std::fmt::Display for OwnedChromeCleanupFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(error) = &self.during_run {
            write!(formatter, "{error}; ")?;
        }
        write!(formatter, "browser cleanup failed: {}", self.cleanup)
    }
}

impl Error for OwnedChromeCleanupFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.during_run
            .as_deref()
            .map(|error| error as &(dyn Error + 'static))
            .or(Some(&self.cleanup))
    }
}

pub(crate) fn combine_owned_cleanup<T>(
    outcome: BrowserResult<T>,
    cleanup: Result<(), OwnedChromeCleanupError>,
) -> BrowserResult<T> {
    match cleanup {
        Ok(()) => outcome,
        Err(cleanup) => Err(OwnedChromeCleanupFailure {
            during_run: outcome.err(),
            cleanup,
        }
        .into()),
    }
}

impl OwnedChrome {
    fn launch() -> BrowserResult<Self> {
        Self::launch_with_window(true, (900, 700), false)
    }

    #[cfg(all(test, target_os = "linux"))]
    fn launch_headed() -> BrowserResult<Self> {
        Self::launch_with_window(false, (900, 700), false)
    }

    fn launch_with_window(
        headless: bool,
        (width, height): (u16, u16),
        no_startup_window: bool,
    ) -> BrowserResult<Self> {
        let executable = chrome_executable()?;
        let profile = unique_profile()?;
        let mut command = Command::new(executable);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        if headless {
            command.arg("--headless=new");
        }
        // A login Keychain prompt can stall HTTPS with a temporary HOME.
        // Owned Chrome always uses a disposable profile.
        #[cfg(target_os = "macos")]
        command.arg("--use-mock-keychain");
        let child = command
            .arg("--remote-debugging-port=0")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("--window-size={width},{height}"))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-sync",
                "--metrics-recording-only",
            ])
            // Isolated navigation creates its own target in a fresh context.
            // No separate default-profile renderer is needed for that task.
            .arg(if no_startup_window {
                "--no-startup-window"
            } else {
                "about:blank"
            })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(child) => Ok(Self {
                child: Some(child),
                profile,
                cleanup_complete: false,
            }),
            Err(error) => {
                fs::remove_dir_all(&profile)?;
                Err(error.into())
            }
        }
    }

    fn debugging_endpoint(&self, deadline: Instant) -> BrowserResult<String> {
        self.debugging_endpoint_guarded(deadline, &|| Ok(()))
    }

    fn debugging_endpoint_guarded(
        &self,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<String> {
        let deadline = deadline.min(Instant::now() + Duration::from_secs(10));
        let port_file = self.profile.join("DevToolsActivePort");
        loop {
            guard()?;
            if let Ok(contents) = fs::read_to_string(&port_file) {
                let mut lines = contents.lines();
                if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                    let port = port.parse::<u16>()?;
                    if path.starts_with("/devtools/browser/") {
                        return Ok(format!("ws://127.0.0.1:{port}{path}"));
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(failure(
                    "Chrome did not publish its CDP endpoint within 10 seconds",
                ));
            }
            thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(OWNED_PROCESS_POLL),
            );
        }
    }

    fn finish(&mut self) -> Result<(), OwnedChromeCleanupError> {
        // Drop retries failed cleanup. After success the path may belong to someone else.
        if self.cleanup_complete {
            return Ok(());
        }
        if let Some(child) = self.child.as_mut() {
            #[cfg(unix)]
            let group = i32::try_from(child.id())
                .map_err(|_| OwnedChromeCleanupError::GroupIdentityChanged)?;
            if !wait_for_owned_child(child, OWNED_CHILD_EXIT_GRACE)? {
                #[cfg(unix)]
                terminate_owned_group(child)?;
                #[cfg(not(unix))]
                child
                    .kill()
                    .map_err(|_| OwnedChromeCleanupError::TerminationFailed)?;
                if !wait_for_owned_child(child, OWNED_CHILD_TERMINATION_GRACE)? {
                    return Err(OwnedChromeCleanupError::ChildExitUnconfirmed);
                }
            }
            // After reaping the leader, never send a terminating signal to the
            // group. Its number can no longer prove its identity.
            #[cfg(unix)]
            wait_for_owned_group(group)?;
            self.child = None;
        }
        match fs::remove_dir_all(&self.profile) {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && fs::symlink_metadata(&self.profile)
                        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) => {}
            Err(_) => return Err(OwnedChromeCleanupError::ProfileRemoveFailed),
        }
        self.cleanup_complete = true;
        Ok(())
    }
}

fn wait_for_owned_child(
    child: &mut Child,
    grace: Duration,
) -> Result<bool, OwnedChromeCleanupError> {
    let start = Instant::now();
    let deadline = start + grace;
    loop {
        if child
            .try_wait()
            .map_err(|_| OwnedChromeCleanupError::ChildWaitFailed)?
            .is_some()
        {
            return Ok(true);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        // Notice a normal Browser.close promptly. Back off for slow exits
        // without shortening the grace period or changing who can be signalled.
        let poll = if start.elapsed() < OWNED_EXIT_FAST_WINDOW {
            OWNED_EXIT_FAST_POLL
        } else {
            OWNED_PROCESS_POLL
        };
        thread::sleep(remaining.min(poll));
    }
}

#[cfg(unix)]
fn terminate_owned_group(child: &mut Child) -> Result<(), OwnedChromeCleanupError> {
    let group =
        i32::try_from(child.id()).map_err(|_| OwnedChromeCleanupError::GroupIdentityChanged)?;
    if child
        .try_wait()
        .map_err(|_| OwnedChromeCleanupError::ChildWaitFailed)?
        .is_some()
    {
        return Ok(());
    }
    // The unreaped child keeps its PID from being reused. Also check that it
    // remains the leader of the group created at launch.
    let current_group = unsafe { libc::getpgid(group) };
    if current_group == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return Ok(());
    }
    if current_group != group {
        return Err(OwnedChromeCleanupError::GroupIdentityChanged);
    }
    if unsafe { libc::kill(-group, libc::SIGKILL) } != 0
        && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    {
        return Err(OwnedChromeCleanupError::TerminationFailed);
    }
    Ok(())
}

#[cfg(unix)]
fn wait_for_owned_group(group: i32) -> Result<(), OwnedChromeCleanupError> {
    let deadline = Instant::now() + OWNED_GROUP_EXIT_GRACE;
    let mut unresolved = OwnedChromeCleanupError::GroupInventoryUnverified;
    loop {
        if unsafe { libc::kill(-group, 0) } != 0 {
            match io::Error::last_os_error().raw_os_error() {
                Some(libc::ESRCH) => return Ok(()),
                Some(libc::EPERM) => {}
                _ => return Err(OwnedChromeCleanupError::GroupProbeFailed),
            }
        }
        if Instant::now() >= deadline {
            return Err(unresolved);
        }
        // A present group may only contain zombies. If inventory shows no
        // matching rows, keep waiting for the group probe to report ESRCH.
        unresolved = match process_group_in_inventory(group, deadline) {
            Ok(GroupInventory::ZombiesOnly) => return Ok(()),
            Ok(GroupInventory::Live) => OwnedChromeCleanupError::GroupStillPresent,
            Err(_) if Instant::now() >= deadline => unresolved,
            Ok(GroupInventory::Absent) | Err(_) => {
                OwnedChromeCleanupError::GroupInventoryUnverified
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        thread::sleep(remaining.min(OWNED_GROUP_POLL));
    }
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum GroupInventory {
    Absent,
    ZombiesOnly,
    Live,
}

#[cfg(unix)]
fn inventory_group_state(bytes: &[u8], group: i32, owner: u32) -> BrowserResult<GroupInventory> {
    let text = std::str::from_utf8(bytes).map_err(|_| failure("process inventory is not UTF-8"))?;
    let mut rows = 0;
    let mut state = GroupInventory::Absent;
    for line in text.lines() {
        let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
        if fields.len() != 3 {
            return Err(failure("process inventory has an invalid row"));
        }
        let observed_group = fields[0]
            .parse::<i32>()
            .map_err(|_| failure("process inventory has an invalid group"))?;
        if observed_group < -1 {
            return Err(failure("process inventory has an invalid group"));
        }
        rows += 1;
        // System processes can have no group and use status flags that vary
        // by host. Their ownership and liveness do not affect our group.
        if observed_group != group {
            continue;
        }
        let observed_owner = fields[1]
            .parse::<i64>()
            .map_err(|_| failure("process inventory has an invalid owner"))?;
        let process_state = fields[2];
        if !(i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&observed_owner)
            || !process_state.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(failure("process inventory has invalid process state"));
        }
        // Darwin ps can render system UIDs as signed values.
        if observed_owner as u32 != owner {
            return Err(failure("process group identity changed"));
        }
        // Zombies have no executable work or open resources. Treat any other
        // state, including an unknown status, as potentially live.
        if !process_state.starts_with('Z') {
            state = GroupInventory::Live;
        } else if state == GroupInventory::Absent {
            state = GroupInventory::ZombiesOnly;
        }
    }
    if rows == 0 {
        return Err(failure("process inventory is empty"));
    }
    Ok(state)
}

#[cfg(unix)]
fn process_group_in_inventory(group: i32, deadline: Instant) -> BrowserResult<GroupInventory> {
    use std::os::fd::AsRawFd;
    let mut process = Command::new("/bin/ps")
        .args(["-A", "-o", "pgid=,uid=,stat="])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let outcome = (|| {
        let mut stdout = process
            .stdout
            .take()
            .ok_or_else(|| failure("process inventory output missing"))?;
        let flags = unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_GETFL) };
        if flags < 0
            || unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) }
                < 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8192];
        loop {
            if Instant::now() >= deadline {
                return Err(failure("process inventory timed out"));
            }
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if bytes.len() + count > 4 * 1024 * 1024 {
                        return Err(failure("process inventory exceeds limit"));
                    }
                    bytes.extend_from_slice(&buffer[..count]);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(error) => return Err(error.into()),
            }
        }
        loop {
            if let Some(status) = process.try_wait()? {
                if !status.success() {
                    return Err(failure("process inventory failed"));
                }
                return inventory_group_state(&bytes, group, unsafe { libc::geteuid() });
            }
            if Instant::now() >= deadline {
                return Err(failure("process inventory timed out"));
            }
            thread::sleep(Duration::from_millis(5));
        }
    })();
    if process.try_wait()?.is_none() {
        let _ = process.kill();
        let _ = process.wait();
    }
    outcome
}

impl Drop for OwnedChrome {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

struct CounterServer {
    url: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl CounterServer {
    fn start() -> BrowserResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let path = format!("/counter-{}.html", unique_suffix()?);
        let url = format!("http://{address}{path}");
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                        let mut request = [0_u8; 8192];
                        if let Ok(length) = stream.read(&mut request) {
                            let expected = format!("GET {path} HTTP/1.1\r\n");
                            let (status, body) =
                                if request[..length].starts_with(expected.as_bytes()) {
                                    ("200 OK", COUNTER_HTML)
                                } else {
                                    ("404 Not Found", "Not found")
                                };
                            let response = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(response.as_bytes());
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            url,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for CounterServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn chrome_executable() -> BrowserResult<PathBuf> {
    if let Some(path) = std::env::var_os("DECISION_BROWSER_CHROME") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(failure(
            "DECISION_BROWSER_CHROME must name a browser executable",
        ));
    }
    let candidates = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
        "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
        "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
    ];
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .ok_or_else(|| failure("Chrome not found; set DECISION_BROWSER_CHROME to its executable"))
}

fn unique_profile() -> BrowserResult<PathBuf> {
    let path = std::env::temp_dir().join(format!("decision-browser-rust-cdp-{}", unique_suffix()?));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&path)?;
    Ok(path)
}

fn unique_suffix() -> BrowserResult<String> {
    Ok(format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ))
}

fn string_field(value: &Value, name: &str) -> BrowserResult<String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| failure(format!("CDP result is missing string field {name}")))
}

fn number_field(value: &Value, name: &str) -> BrowserResult<f64> {
    value
        .get(name)
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
        .ok_or_else(|| failure(format!("CDP result is missing finite number field {name}")))
}

fn counter_value(value: &Value) -> BrowserResult<u32> {
    value
        .as_u64()
        .and_then(|count| u32::try_from(count).ok())
        .ok_or_else(|| failure("counter observation is not an unsigned integer"))
}

fn failure(message: impl Into<String>) -> Box<dyn Error + Send + Sync> {
    io::Error::other(message.into()).into()
}

#[cfg(test)]
mod cdp_connection_tests {
    use super::*;

    #[test]
    fn decision_reply_cannot_certify_an_unfinished_quiet_window() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let _socket = tungstenite::accept(stream)?;
            wait_finished.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut cdp = Cdp::connect(&endpoint, deadline)?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.track_announcements = true;
        cdp.process_network_event(
            &json!({"sessionId":"owned","method":"Page.navigatedWithinDocument","params":{}}),
            None,
        )?;
        assert!(cdp.network_idle());
        cdp.wait_for_network(deadline, &|| Ok(()), NetworkWait::ServeUntil(&|| true))?;
        assert!(!cdp.still_settled());
        let started = Instant::now();
        cdp.resume_network_settlement(&|| Ok(()))?;
        assert!(started.elapsed() >= NETWORK_QUIET_WINDOW);
        assert!(cdp.still_settled());
        finished.send(())?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn quiet_network_settlement_uses_its_quiet_window_not_socket_timeout() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let _socket = tungstenite::accept(stream)?;
            wait_finished.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))?;
        let started = Instant::now();
        let result = cdp.settle_network();
        let elapsed = started.elapsed();
        finished.send(())?;
        peer.join().expect("test WebSocket peer panicked")?;
        result?;
        assert!(
            elapsed >= Duration::from_millis(150),
            "quiet window was shortened"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "settlement waited for the socket timeout: {elapsed:?}"
        );
        Ok(())
    }

    #[test]
    fn cdp_connect_waits_for_a_slow_websocket_upgrade() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(CDP_CONNECT_TIMEOUT))?;
            // Once the request arrives, wait past the former five-second timeout.
            assert_eq!(stream.peek(&mut [0])?, 1);
            thread::sleep(Duration::from_millis(5250));
            let _socket = tungstenite::accept(stream)?;
            Ok(())
        });
        let _cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(15))?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn cdp_connect_stops_at_the_caller_deadline_when_upgrade_stalls() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        // The listening socket completes TCP but never answers the upgrade.
        let started = Instant::now();
        let result = Cdp::connect(&endpoint, started + Duration::from_millis(200));
        drop(listener);
        let error = result.err().expect("silent peer unexpectedly upgraded");
        assert_eq!(error.to_string(), "CDP WebSocket handshake timed out");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "CDP handshake exceeded its short caller deadline: {:?}",
            started.elapsed()
        );
        Ok(())
    }
}

#[cfg(test)]
mod cdp_probe_tests {
    use super::*;

    #[test]
    fn network_guard_errors_identify_commands_without_response_details() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let _socket = tungstenite::accept(stream)?;
            wait_finished.recv_timeout(Duration::from_secs(2))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        for (index, method) in [
            "Fetch.continueRequest",
            "Fetch.continueResponse",
            "Fetch.failRequest",
            "Fetch.fulfillRequest",
            "Fetch.getResponseBody",
        ]
        .into_iter()
        .enumerate()
        {
            let id = index as u64 + 1;
            let request = NetworkGuardRequest::from_paused(&Value::Null, true);
            cdp.filter_commands.insert(
                id,
                PausedNetworkCommand::new(FilterCommand::Required(method), request, &Value::Null),
            );
            if method == "Fetch.getResponseBody" {
                cdp.document_responses.insert(id, json!({}));
            }
            let error = cdp
                .process_network_event(
                    &json!({"id":id,"error":{
                        "code":-32602,"message":"Invalid InterceptionId.",
                        "data":"https://private.test/?token=private-value"
                    }}),
                    None,
                )
                .unwrap_err();
            let diagnostic = error
                .downcast_ref::<NetworkGuardCommandError>()
                .expect("network command lost its typed diagnostic");
            assert_eq!(diagnostic.command, method);
            assert_eq!(diagnostic.code, "invalid_interception_id");
            assert_eq!(
                error.to_string(),
                if method == "Fetch.getResponseBody" {
                    "document response inspection failed"
                } else {
                    "network guard command failed"
                }
            );
            assert!(!format!("{error:?}").contains("private"));
            assert!(cdp.filter_commands.is_empty());
            assert!(cdp.document_responses.is_empty());
        }
        cdp.document_responses.insert(999, json!({}));
        let error = cdp
            .process_network_event(&json!({"id":999,"result":{}}), None)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "document response command context missing"
        );
        assert!(cdp.document_responses.is_empty());
        assert!(cdp.filter_commands.is_empty());
        finished.send(())?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn network_guard_error_categories_use_fixed_protocol_terms() {
        for (code, message, expected) in [
            (-32602, "Invalid InterceptionId.", "invalid_interception_id"),
            (-32602, "Invalid request ID.", "invalid_params"),
            (-32601, "unknown private command", "unsupported_command"),
            (-32000, "private browser state", "cdp_server_error"),
            (-12345, "unrecognized private failure", "cdp_protocol_error"),
        ] {
            let error = NetworkGuardCommandError::from_response(
                "Fetch.continueRequest",
                &json!({"code":code,"message":message}),
                NetworkGuardRequest::from_paused(&Value::Null, true),
            );
            assert_eq!(error.code, expected);
            assert!(!format!("{error:?}").contains("private"));
        }
        assert_eq!(
            NetworkGuardCommandError::from_response(
                "Fetch.failRequest",
                &Value::Null,
                NetworkGuardRequest::from_paused(&Value::Null, false)
            )
            .code,
            "cdp_protocol_error"
        );
    }

    #[test]
    fn network_guard_request_classes_contain_only_fixed_terms() {
        for (params, expected) in [
            (json!({}), ("request", "unknown", "unknown", false)),
            (
                json!({"resourceType":"Document", "request":{"method":"GET"}}),
                ("request", "document", "GET", false),
            ),
            (
                json!({"resourceType":"Fetch", "request":{"method":"HEAD"}, "responseStatusCode":200}),
                ("response_headers", "fetch", "HEAD", false),
            ),
            (
                json!({"resourceType":"XHR", "request":{"method":"OPTIONS"}, "responseHeaders":[]}),
                ("response_headers", "xhr", "OPTIONS", false),
            ),
            (
                json!({"resourceType":"Image", "request":{"method":"POST"}, "responseErrorReason":"Aborted"}),
                ("response_aborted", "image", "other", false),
            ),
            (
                json!({"resourceType":"private-resource", "request":{"method":"private-method"},
                "responseErrorReason":"private-error", "redirectedRequestId":"private-redirect"}),
                ("response_error", "other", "other", true),
            ),
        ] {
            let mut params = params;
            params["requestId"] = json!("private-request");
            params["networkId"] = json!("private-network");
            params["request"]["url"] = json!("https://private.test/?token=private-query");
            for allow in [false, true] {
                let request = NetworkGuardRequest::from_paused(&json!({"params":params}), allow);
                assert_eq!(
                    (
                        request.phase,
                        request.resource,
                        request.method,
                        request.redirected
                    ),
                    expected
                );
                assert_eq!(request.decision, if allow { "allow" } else { "block" });
                let error = NetworkGuardCommandError::from_response(
                    "Fetch.continueRequest",
                    &json!({"code":-32602,"message":"Invalid InterceptionId.", "data":"private-error"}),
                    request,
                );
                assert!(!format!("{error:?} {}", error.request_evidence()).contains("private"));
            }
        }
    }

    #[test]
    fn required_network_guard_failure_keeps_the_paused_request_class() -> BrowserResult<()> {
        let cases = [
            (
                "Document",
                "GET",
                "https://example.test/private-query",
                None,
                "Fetch.continueRequest",
                "request",
                "allow",
            ),
            (
                "Image",
                "GET",
                "https://example.test/private-query",
                None,
                "Fetch.continueRequest",
                "request",
                "allow",
            ),
            (
                "XHR",
                "POST",
                "https://example.test/private-query",
                None,
                "Fetch.continueRequest",
                "request",
                "allow",
            ),
            (
                "Document",
                "GET",
                "https://example.test/private-query",
                Some(json!({"responseStatusCode":204})),
                "Fetch.continueResponse",
                "response_headers",
                "allow",
            ),
            (
                "Document",
                "HEAD",
                "https://example.test/private-query",
                Some(json!({"responseErrorReason":"Aborted"})),
                "Fetch.continueRequest",
                "response_aborted",
                "allow",
            ),
            (
                "Fetch",
                "OPTIONS",
                "https://example.test/private-query",
                Some(json!({"responseErrorReason":"private-error"})),
                "Fetch.continueRequest",
                "response_error",
                "allow",
            ),
            (
                "Document",
                "GET",
                "https://foreign.test/private-query",
                None,
                "Fetch.failRequest",
                "request",
                "block",
            ),
        ];
        let methods: Vec<_> = cases.iter().map(|case| case.4).collect();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            for method in methods {
                let command: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(command["method"], method);
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        for (resource, method, url, response, command, phase, decision) in cases {
            let mut event = json!({"method":"Fetch.requestPaused", "sessionId":"owned", "params":{
                "requestId":"private-request", "networkId":"private-network", "resourceType":resource,
                "request":{"url":url,"method":method}
            }});
            if let Some(response) = response {
                event["params"]
                    .as_object_mut()
                    .unwrap()
                    .extend(response.as_object().unwrap().clone());
            }
            cdp.process_network_event(&event, None)?;
            let error = cdp
                .process_network_event(
                    &json!({"id":cdp.next_id, "error":{
                        "code":-32602,"message":"Invalid InterceptionId.","data":"private-error"
                    }}),
                    None,
                )
                .unwrap_err();
            let diagnostic = error.downcast_ref::<NetworkGuardCommandError>().unwrap();
            assert_eq!(diagnostic.command, command);
            assert_eq!(diagnostic.code, "invalid_interception_id");
            assert_eq!(
                diagnostic.request,
                NetworkGuardRequest::from_paused(&event, decision == "allow")
            );
            assert_eq!(diagnostic.request.phase, phase);
            assert!(!format!("{error:?} {}", diagnostic.request_evidence()).contains("private"));
            assert!(cdp.filter_commands.is_empty());
            assert!(cdp.document_responses.is_empty());
        }
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn network_guard_cancellation_matches_only_the_live_guarded_network_id() -> BrowserResult<()> {
        let cases = [
            (
                Some("private-network"),
                "owned",
                "private-network",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "owned",
                true,
            ),
            (
                Some("private-network"),
                "other",
                "private-network",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                Some("private-network"),
                "owned",
                "other-network",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                Some("private-network"),
                "owned",
                "private-fetch-id",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                None,
                "owned",
                "private-network",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                Some(""),
                "owned",
                "",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                Some("private-network"),
                "owned",
                "private-network",
                "Network.loadingFailed",
                false,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                Some("private-network"),
                "owned",
                "private-network",
                "Network.loadingFailed",
                true,
                "private-error",
                "owned",
                false,
            ),
            (
                Some("private-network"),
                "owned",
                "private-network",
                "Network.loadingFinished",
                true,
                "net::ERR_ABORTED",
                "owned",
                false,
            ),
            (
                Some("private-network"),
                "new-owned",
                "private-network",
                "Network.loadingFailed",
                true,
                "net::ERR_ABORTED",
                "new-owned",
                false,
            ),
        ];
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            for _ in 0..cases.len() + 1 {
                let command: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(command["method"], "Fetch.continueRequest");
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        for (network, session, id, method, canceled, text, guarded_session, expected) in cases {
            cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
            let mut pause = json!({"method":"Fetch.requestPaused", "sessionId":"owned", "params":{
                "requestId":"private-fetch-id", "resourceType":"Fetch",
                "request":{"url":"https://example.test/private-url","method":"GET"}
            }});
            if let Some(id) = network {
                pause["params"]["networkId"] = json!(id);
            }
            cdp.process_network_event(&pause, None)?;
            cdp.origin_filter = Some((
                guarded_session.to_owned(),
                "https://example.test".to_owned(),
            ));
            cdp.process_network_event(
                &json!({"method":method,"sessionId":session,"params":{
                    "requestId":id,"canceled":canceled,"errorText":text
                }}),
                None,
            )?;
            let error = cdp
                .process_network_event(
                    &json!({"id":cdp.next_id,"error":{
                        "code":-32602,"message":"Invalid InterceptionId."
                    }}),
                    None,
                )
                .unwrap_err();
            let diagnostic = error.downcast_ref::<NetworkGuardCommandError>().unwrap();
            assert_eq!(diagnostic.request.network_cancellation_observed, expected);
            assert!(
                diagnostic
                    .request_evidence()
                    .ends_with(&format!("network_cancellation_observed={expected}"))
            );
            assert!(!format!("{error:?} {}", diagnostic.request_evidence()).contains("private"));
            assert!(cdp.filter_commands.is_empty());
            assert!(cdp.document_responses.is_empty());
        }
        // A terminal event after the command reply has no request history to update.
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.process_network_event(&json!({"method":"Fetch.requestPaused", "sessionId":"owned", "params":{
            "requestId":"private-fetch-id", "networkId":"private-network", "resourceType":"Fetch",
            "request":{"url":"https://example.test/private-url","method":"GET"}
        }}), None)?;
        cdp.process_network_event(&json!({"id":cdp.next_id,"result":{}}), None)?;
        assert!(!cdp.process_network_event(
            &json!({"method":"Network.loadingFailed", "sessionId":"owned", "params":{
                "requestId":"private-network","canceled":true,"errorText":"net::ERR_ABORTED"
            }}),
            None
        )?);
        assert!(cdp.filter_commands.is_empty());
        assert!(cdp.pending_network.is_empty());
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn network_guard_document_errors_preserve_response_context_through_fulfillment()
    -> BrowserResult<()> {
        for fail_after_body in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
            let (commands, wait_command) = std::sync::mpsc::channel();
            let (finished, wait_finished) = std::sync::mpsc::channel();
            let peer = thread::spawn(move || -> BrowserResult<()> {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut socket = tungstenite::accept(stream)?;
                let body: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(body["method"], "Fetch.getResponseBody");
                commands.send(body["id"].as_u64().unwrap())?;
                if fail_after_body {
                    let fulfill: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                    assert_eq!(fulfill["method"], "Fetch.fulfillRequest");
                    commands.send(fulfill["id"].as_u64().unwrap())?;
                }
                wait_finished.recv_timeout(Duration::from_secs(2))?;
                socket.get_ref().set_nonblocking(true)?;
                assert!(
                    matches!(socket.read(), Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock)
                );
                Ok(())
            });
            let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
            cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
            let event = json!({"method":"Fetch.requestPaused", "sessionId":"owned", "params":{
                "requestId":"private-request", "networkId":"private-network", "resourceType":"Document",
                "request":{"url":"https://example.test/private-query","method":"POST"},
                "responseStatusCode":200,"responseHeaders":[{"name":"private-header","value":"private-value"}],
                "redirectedRequestId":"private-redirect"
            }});
            cdp.process_network_event(&event, None)?;
            cdp.process_network_event(
                &json!({"method":"Network.loadingFailed", "sessionId":"owned", "params":{
                    "requestId":"private-network", "canceled":true, "errorText":"net::ERR_ABORTED"
                }}),
                None,
            )?;
            let mut command_id = wait_command.recv_timeout(Duration::from_secs(2))?;
            if fail_after_body {
                cdp.process_network_event(&json!({"id":command_id,"result":{"body":"private-body","base64Encoded":false}}), None)?;
                command_id = wait_command.recv_timeout(Duration::from_secs(2))?;
            }
            let error = cdp
                .process_network_event(
                    &json!({"id":command_id,"error":{
                        "code":-32602,"message":"Invalid InterceptionId.","data":"private-error"
                    }}),
                    None,
                )
                .unwrap_err();
            let diagnostic = error.downcast_ref::<NetworkGuardCommandError>().unwrap();
            assert_eq!(
                diagnostic.command,
                if fail_after_body {
                    "Fetch.fulfillRequest"
                } else {
                    "Fetch.getResponseBody"
                }
            );
            assert_eq!(diagnostic.code, "invalid_interception_id");
            let mut request = NetworkGuardRequest::from_paused(&event, true);
            request.network_cancellation_observed = true;
            assert_eq!(diagnostic.request, request);
            assert_eq!(
                diagnostic.request_evidence(),
                format!(
                    "browser:network_guard_request command={} code=invalid_interception_id phase=response_headers resource=document method=other decision=allow redirected=true network_cancellation_observed=true",
                    diagnostic.command
                )
            );
            assert!(!format!("{error:?} {}", diagnostic.request_evidence()).contains("private"));
            assert!(cdp.filter_commands.is_empty());
            assert!(cdp.document_responses.is_empty());
            finished.send(())?;
            peer.join().expect("test WebSocket peer panicked")?;
        }
        Ok(())
    }

    #[test]
    fn missing_interception_is_accepted_only_for_read_only_subresource_denials() -> BrowserResult<()>
    {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let cases = [
            (
                "GET",
                Some("Image"),
                "foreign",
                "Invalid InterceptionId.",
                true,
            ),
            (
                "GET",
                Some("Document"),
                "foreign",
                "Invalid InterceptionId.",
                false,
            ),
            (
                "POST",
                Some("Fetch"),
                "foreign",
                "Invalid InterceptionId.",
                false,
            ),
            (
                "GET",
                Some("Image"),
                "example",
                "Invalid InterceptionId.",
                false,
            ),
            (
                "GET",
                Some("Image"),
                "foreign",
                "Invalid request ID.",
                false,
            ),
            ("GET", None, "foreign", "Invalid InterceptionId.", false),
        ];
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            for (_, _, host, _, _) in cases {
                let command: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(
                    command["method"],
                    if host == "example" {
                        "Fetch.continueRequest"
                    } else {
                        "Fetch.failRequest"
                    }
                );
                if host == "foreign" {
                    assert_eq!(command["params"]["errorReason"], "BlockedByClient");
                }
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        for (method, kind, host, error, accepted) in cases {
            let mut params = json!({
                "requestId":"paused",
                "request":{"url":format!("https://{host}.test/resource"),"method":method}
            });
            if let Some(kind) = kind {
                params["resourceType"] = json!(kind);
            }
            cdp.handle_paused_request(&json!({"sessionId":"owned","params":params}), None)?;
            let result = cdp.process_network_event(
                &json!({"id":cdp.next_id,"error":{"code":-32602,"message":error}}),
                None,
            );
            if accepted {
                assert!(result?);
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "network guard command failed"
                );
            }
            assert!(cdp.filter_commands.is_empty());
        }
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn aborted_initial_document_leaves_the_replacement_under_the_guard() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let before_headers = Some(InitialNavigation::BeforeDocumentHeaders);
        let cases = [
            (before_headers, "GET", "Aborted", "navigation", true),
            (None, "GET", "Aborted", "navigation", false),
            (
                Some(InitialNavigation::AfterDocumentHeaders),
                "GET",
                "Aborted",
                "navigation",
                false,
            ),
            (before_headers, "POST", "Aborted", "navigation", false),
            (before_headers, "GET", "Failed", "navigation", false),
            (before_headers, "GET", "Aborted", "other", false),
        ];
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            for (_, _, _, _, accepted) in cases {
                let first: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(first["method"], "Fetch.continueRequest");
                assert_eq!(first["params"]["interceptResponse"], true);
                let abort: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(abort["method"], "Fetch.continueRequest");
                assert_eq!(abort["params"], json!({"requestId":"first"}));
                if accepted {
                    let replacement: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                    assert_eq!(replacement["method"], "Fetch.continueRequest");
                    assert_eq!(
                        replacement["params"],
                        json!({
                            "requestId":"replacement", "interceptResponse":true
                        })
                    );
                }
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(4))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        for (phase, method, error, abort_network_id, accepted) in cases {
            cdp.initial_navigation = phase;
            let first = json!({
                "method":"Fetch.requestPaused", "sessionId":"owned",
                "params":{
                    "requestId":"first", "networkId":"navigation", "resourceType":"Document",
                    "request":{"url":"https://example.test/","method":method}
                }
            });
            cdp.process_network_event(&first, None)?;
            cdp.process_network_event(&json!({"id":cdp.next_id,"result":{}}), None)?;
            let mut abort = first.clone();
            abort["params"]["networkId"] = json!(abort_network_id);
            abort["params"]["responseErrorReason"] = json!(error);
            cdp.process_network_event(&abort, None)?;
            let result = cdp.process_network_event(
                &json!({"id":cdp.next_id,"error":{"code":-32602,"message":"Invalid InterceptionId."}}),
                None,
            );
            if accepted {
                assert!(result?);
                assert!(cdp.pending_network.contains_key("navigation"));
                let mut replacement = first;
                replacement["params"]["requestId"] = json!("replacement");
                cdp.process_network_event(&replacement, None)?;
                assert!(matches!(
                    cdp.filter_commands.get(&cdp.next_id),
                    Some(PausedNetworkCommand {
                        command: FilterCommand::Required(_),
                        ..
                    })
                ));
                cdp.process_network_event(&json!({"id":cdp.next_id,"result":{}}), None)?;
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "network guard command failed"
                );
            }
            cdp.pending_network.clear();
            assert!(cdp.filter_commands.is_empty());
        }
        peer.join().expect("test WebSocket peer panicked")
    }

    fn test_extraction_document(url: &str, grant: Option<PageGrant>) -> ExtractionDocument {
        ExtractionDocument {
            session: "owned".to_owned(),
            expected_url: url.to_owned(),
            network_url: url.to_owned(),
            main_frame: "main".to_owned(),
            generation: 0,
            invalidated: false,
            initial_request: Some("document".to_owned()),
            redirect: ExtractionRedirect::Initial,
            policy: ExtractionPolicy::Isolated(grant),
            last_socket_data: None,
            navigation: None,
            committed_loader: None,
            loading_started: false,
        }
    }

    fn redirect_response(location: &str) -> Value {
        json!({"frameId":"main","request":{"method":"GET"},"responseStatusCode":302,
            "responseHeaders":[{"name":"Location","value":location}]})
    }

    #[test]
    fn extraction_redirect_requires_one_matching_initial_request_and_destination() {
        let source = "https://example.test/old";
        let target = "https://example.test/read";
        let mut doc = test_extraction_document(source, Some(PageGrant::Redirect(target.into())));
        for other in [
            "/elsewhere",
            "/read?x=1",
            "/read#changed",
            "https://other.test/read",
            "https://user@example.test/read",
        ] {
            assert!(doc.redirect_location(&redirect_response(other)).is_none());
        }
        let response = redirect_response("/read");
        let mut ambiguous = response.clone();
        ambiguous["responseHeaders"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"location","value":"/read"}));
        assert!(doc.redirect_location(&ambiguous).is_none());
        assert!(!doc.admit_document(&response, "unrelated", source, true));
        assert!(doc.admit_document(&response, "document", source, true));
        let mut next =
            json!({"frameId":"main","request":{"method":"GET"},"redirectedRequestId":"unrelated"});
        assert!(!doc.admit_document(&next, "next", target, false));
        next["redirectedRequestId"] = json!("document");
        assert!(!doc.admit_document(&next, "document", target, false));
        assert!(!doc.admit_document(&next, "next", source, false));
        assert!(doc.admit_document(&next, "next", target, false));
        assert_eq!(doc.expected_url, target);
        assert!(!doc.admit_document(&response, "next", target, true));
        for grant in [
            None,
            Some(PageGrant::WebSocket("wss://example.test/feed".into())),
            Some(PageGrant::Redirect("https://example.test/delete".into())),
        ] {
            let doc = test_extraction_document(source, grant);
            assert!(
                doc.redirect_location(&redirect_response("/delete"))
                    .is_none()
            );
        }
    }

    #[test]
    fn extraction_redirect_only_appends_one_opaque_query_value() {
        let source = "https://example.test/search?q=one%20two";
        let doc = test_extraction_document(source, Some(PageGrant::AppendQuery("stamp".into())));
        let redirect = |location: &str| doc.redirect_location(&redirect_response(location));
        let target = format!("{source}&stamp=az_8.-~");
        assert_eq!(redirect(&target), Some(target));
        for other in [
            "/search?q=one+two&stamp=x",
            "/search?q=changed&stamp=x",
            "/search?q=one%20two&key=x",
            "/other?q=one%20two&stamp=x",
        ] {
            assert!(redirect(other).is_none());
        }
        for token in [
            "",
            "x&next=1",
            "x#part",
            "x=y",
            "x%26",
            "x/y",
            &"a".repeat(4097),
        ] {
            assert!(redirect(&format!("{source}&stamp={token}")).is_none());
        }
        assert!(redirect(&format!("{source}&stamp={}", "a".repeat(4096))).is_some());
        let duplicate = format!("{source}&%73tamp=old");
        let doc =
            test_extraction_document(&duplicate, Some(PageGrant::AppendQuery("stamp".into())));
        assert!(
            doc.redirect_location(&redirect_response(&format!("{duplicate}&stamp=x")))
                .is_none()
        );
    }

    #[test]
    fn extraction_filter_restricts_methods_destinations_and_preserves_site_policy()
    -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<Vec<Value>> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            let mut received = Vec::new();
            for _ in 0..6 {
                received.push(serde_json::from_str(socket.read()?.to_text()?)?);
            }
            Ok(received)
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.extraction = Some(test_extraction_document("https://example.test/read", None));
        cdp.handle_paused_request(
            &json!({"sessionId":"owned","params":{
                "requestId":"document","frameId":"main","resourceType":"Document","responseStatusCode":200,
                "responseHeaders":[{"name":"Content-Security-Policy","value":"script-src 'none'"}],
                "request":{"url":"https://example.test/read","method":"GET"}
            }}),
            None,
        )?;
        for (id, method, url, kind) in [
            ("get", "GET", "https://example.test/asset", "Script"),
            ("head", "HEAD", "https://example.test/asset", "Image"),
            ("post", "POST", "https://example.test/read", "Fetch"),
            ("foreign", "GET", "https://foreign.test/asset", "Image"),
            (
                "redirect",
                "GET",
                "https://example.test/elsewhere",
                "Document",
            ),
        ] {
            cdp.handle_paused_request(
                &json!({"sessionId":"owned", "params":{
                    "requestId":id,"resourceType":kind,"request":{"url":url,"method":method}
                }}),
                None,
            )?;
        }
        let saved = cdp.document_responses.values().next().unwrap();
        let policies: Vec<_> = saved["responseHeaders"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|header| header["name"] == "Content-Security-Policy")
            .filter_map(|header| header["value"].as_str())
            .collect();
        assert_eq!(policies.len(), 2);
        assert_eq!(policies[0], "script-src 'none'");
        assert!(policies[1].contains("form-action 'none'"));
        assert!(policies[1].contains("frame-src 'none'; worker-src 'none'; object-src 'none'"));
        assert!(cdp.extraction_generation().is_err());
        let received = peer.join().expect("test WebSocket peer panicked")?;
        assert_eq!(
            received
                .iter()
                .map(|request| request["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "Fetch.getResponseBody",
                "Fetch.continueRequest",
                "Fetch.continueRequest",
                "Fetch.failRequest",
                "Fetch.failRequest",
                "Fetch.failRequest"
            ]
        );
        Ok(())
    }

    #[test]
    fn extraction_generation_tracks_history_roundtrips_and_same_url_reload() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let _socket = tungstenite::accept(stream)?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.extraction = Some(ExtractionDocument {
            initial_request: None,
            ..test_extraction_document("https://example.test/read", None)
        });
        cdp.process_network_event(&json!({"sessionId":"foreign","method":"Page.frameStartedLoading","params":{"frameId":"main"}}), None)?;
        assert_eq!(cdp.extraction_generation()?, 0);
        cdp.process_network_event(&json!({"sessionId":"owned","method":"Page.frameStartedLoading","params":{"frameId":"main"}}), None)?;
        cdp.process_network_event(&json!({"sessionId":"owned","method":"Page.frameNavigated","params":{"frame":{"id":"main","url":"https://example.test/read","loaderId":"new"}}}), None)?;
        assert_eq!(cdp.extraction_generation()?, 2);
        for url in [
            "https://example.test/elsewhere",
            "https://example.test/read",
        ] {
            cdp.process_network_event(&json!({"sessionId":"owned","method":"Page.navigatedWithinDocument","params":{"frameId":"main","url":url}}), None)?;
        }
        assert_eq!(cdp.extraction.as_ref().unwrap().generation, 4);
        assert_eq!(
            cdp.extraction_generation().unwrap_err().to_string(),
            "document_changed"
        );
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn expiring_before_probe_write_leaves_the_socket_usable() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(request["params"]["expression"], "after cutoff");
            socket.send(Message::Text(
                json!({"id":request["id"],"result":{"value":true}})
                    .to_string()
                    .into(),
            ))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        let send_guard = std::cell::Cell::new(false);
        let deadline = Instant::now() + Duration::from_millis(25);
        let error = cdp
            .call_until(
                "Runtime.evaluate",
                json!({"expression":"expired probe"}),
                None,
                deadline,
                &|| {
                    if send_guard.replace(true) {
                        thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    }
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(error.downcast_ref::<CdpProbeTimeout>().is_some());
        assert_eq!(
            cdp.call(
                "Runtime.evaluate",
                json!({"expression":"after cutoff"}),
                None
            )?["value"],
            true
        );
        peer.join().expect("test WebSocket peer panicked")
    }

    fn link_witness(unchecked: bool) -> RouteNavigation {
        RouteNavigation {
            unchecked,
            frame: "main".to_owned(),
            initial_loader: "original".to_owned(),
            initial_url: "https://example.test/source".into(),
            expected: "https://example.test/details".to_owned(),
            scripted_route: ScriptedRoute::Unseen,
            direct_get: DirectGet::Waiting,
            anchor_requested: false,
            native_default_click: false,
            context: 7,
            binding: "action-binding".to_owned(),
            click_reports: 0,
            network_id: None,
            document: None,
            committed_loader: None,
            invalidated: false,
        }
    }

    #[test]
    fn route_navigation_binding_requires_the_exact_context_and_one_report() {
        for (context, binding, payload, accepted) in [
            (7, "action-binding", "native_default_click", true),
            (8, "action-binding", "native_default_click", false),
            (7, "other-binding", "native_default_click", false),
            (7, "action-binding", "invalid_click", false),
        ] {
            let mut route = link_witness(false);
            let event = json!({"method":"Runtime.bindingCalled","params":{
                "executionContextId":context,"name":binding,"payload":payload
            }});
            route.observe(&event);
            assert_eq!(route.native_default_click && !route.invalidated, accepted);
            if accepted {
                route.observe(&event);
                assert!(route.invalidated);
            }
        }
    }

    #[test]
    fn direct_get_overlap_requires_a_parsed_destination_and_no_other_effects() {
        let mut route = link_witness(true);
        route.anchor_requested = true;
        route.native_default_click = true;
        route.network_id = Some("new".into());
        route.document = Some(RouteDocument {
            interception_id: "fetch".into(),
            phase: RouteDocumentPhase::Acknowledged,
        });
        let response = json!({"method":"Fetch.requestPaused","params":{
            "requestId":"fetch","networkId":"new","frameId":"main","resourceType":"Document",
            "request":{"url":route.expected,"method":"GET"},"responseStatusCode":200,"responseHeaders":[]
        }});
        let commit = json!({"method":"Page.frameNavigated","params":{"frame":{
            "id":"main","loaderId":"new","url":route.expected
        }}});
        let finish = json!({"method":"Network.loadingFinished","params":{"requestId":"new"}});
        let parsed = json!({"method":"Page.domContentEventFired"});
        let start = Instant::now();
        let wait = NetworkWait::Navigation(start);
        let now = start + NETWORK_QUIET_WINDOW;
        let recent = now - Duration::from_millis(20);
        for event in [
            json!({"method":"Fetch.requestPaused","params":{"resourceType":"Ping","request":{"method":"POST"}}}),
            json!({"method":"Network.loadingFailed","params":{"requestId":"new"}}),
            json!({"method":"Network.requestWillBeSent","params":{"requestId":"other","type":"Document","request":{"method":"GET"}}}),
        ] {
            route.observe(&event);
            assert!(route.direct_get == DirectGet::Disabled);
            route.direct_get = DirectGet::Waiting;
        }
        for event in [&response, &commit, &finish] {
            route.observe(event);
            assert!(!wait.quiet_window_complete(now, recent, Some(&route), true));
        }
        route.observe(&parsed);
        assert!(wait.quiet_window_complete(now, recent, Some(&route), true));
        assert!(!wait.quiet_window_complete(
            now - Duration::from_millis(1),
            recent,
            Some(&route),
            true
        ));
        assert!(!wait.quiet_window_complete(now, recent, Some(&route), false));
        assert!(!NetworkWait::Resume.quiet_window_complete(now, recent, Some(&route), true));
        route.observe(&json!({"method":"Network.requestWillBeSent","params":{
            "requestId":"late","type":"Fetch","request":{"method":"POST"}
        }}));
        route.observe(&json!({"method":"Network.loadingFinished","params":{"requestId":"late"}}));
        route.observe(&parsed);
        assert!(!wait.quiet_window_complete(now, recent, Some(&route), true));
        assert!(wait.quiet_window_complete(
            recent + NETWORK_QUIET_WINDOW,
            recent,
            Some(&route),
            true
        ));
    }

    #[test]
    fn scripted_render_wait_requires_the_full_interval_on_the_current_route() {
        let mut route = ScriptedRoute::Unseen;
        route.record_quiet_window(SCRIPTED_RENDER_WINDOW);
        assert!(route == ScriptedRoute::Unseen);
        route.observe(true);
        // The route cap can expire with only a short quiet interval.
        route.record_quiet_window(SCRIPTED_RENDER_WINDOW - Duration::from_millis(1));
        assert!(route == ScriptedRoute::Current);
        route.record_quiet_window(SCRIPTED_RENDER_WINDOW);
        assert!(route == ScriptedRoute::RenderWindowElapsed);
        assert!(route.is_current());
        route.observe(true);
        assert!(route == ScriptedRoute::Current);
        route.record_quiet_window(SCRIPTED_RENDER_WINDOW);
        route.observe(false);
        route.record_quiet_window(SCRIPTED_RENDER_WINDOW);
        assert!(route == ScriptedRoute::Left);
        assert!(!route.is_current());
    }

    #[test]
    fn scripted_link_grace_is_bounded_and_skipped_for_document_navigation() {
        let mut route = link_witness(true);
        let start = Instant::now();
        let click = NetworkWait::Navigation(start);
        let idle = start + NETWORK_QUIET_WINDOW;
        assert!(click.quiet_window_complete(idle, start, None, true));
        assert!(!click.quiet_window_complete(idle, start, Some(&route), true));
        let mut native = link_witness(true);
        native.observe(&json!({"method":"Runtime.bindingCalled","params":{
            "executionContextId":7,"name":"action-binding","payload":"native_default_click"
        }}));
        assert!(!click.quiet_window_complete(idle, start, Some(&native), true));
        native.network_id = Some("request".into());
        assert!(!click.quiet_window_complete(idle, start, Some(&native), true));
        assert!(click.quiet_window_complete(
            start + SCRIPTED_ROUTE_WINDOW,
            start,
            Some(&native),
            true
        ));
        native.committed_loader = Some("new".into());
        assert!(click.quiet_window_complete(idle, start, Some(&native), true));
        let prevented = json!({"method":"Runtime.bindingCalled","params":{
            "executionContextId":7,"name":"action-binding","payload":"invalid_click"
        }});
        route.observe(&prevented);
        assert!(!click.quiet_window_complete(idle, start, Some(&route), true));
        assert!(NetworkWait::Fresh.quiet_window_complete(idle, start, Some(&route), true));
        assert!(NetworkWait::Resume.quiet_window_complete(idle, start, Some(&route), true));
        let latest = start + SCRIPTED_ROUTE_WINDOW;
        let tick = Duration::from_millis(1);
        assert!(!click.quiet_window_complete(latest - tick, start, Some(&route), true));
        assert!(click.quiet_window_complete(latest, start, Some(&route), true));
        assert!(!click.quiet_window_complete(latest, start, Some(&route), false));
        assert!(click.quiet_window_complete(
            latest + SCRIPTED_RENDER_WINDOW,
            start,
            Some(&route),
            false
        ));

        let history = json!({"method":"Page.navigatedWithinDocument","params":{
            "frameId":"main","url":route.expected
        }});
        route.observe(&history);
        let rendered = idle + SCRIPTED_RENDER_WINDOW;
        assert!(!click.quiet_window_complete(rendered - tick, idle, Some(&route), true));
        assert!(click.quiet_window_complete(rendered, idle, Some(&route), true));
        let cap = latest + SCRIPTED_RENDER_WINDOW;
        let recent = cap - NETWORK_QUIET_WINDOW;
        assert!(!click.quiet_window_complete(cap - tick, recent - tick, Some(&route), true));
        assert!(click.quiet_window_complete(cap, recent, Some(&route), true));
        assert!(!click.quiet_window_complete(cap, recent + tick, Some(&route), true));
        assert!(!route.native_navigation());

        let mut checked = link_witness(false);
        checked.observe(&prevented);
        assert!(click.quiet_window_complete(idle, start, Some(&checked), true));
        // A synchronous history change can precede the click report.
        let mut immediate = link_witness(true);
        immediate.observe(&history);
        immediate.observe(&prevented);
        assert!(!click.quiet_window_complete(idle, start, Some(&immediate), true));
        assert!(click.quiet_window_complete(
            start + SCRIPTED_RENDER_WINDOW,
            start,
            Some(&immediate),
            true
        ));
        assert!(!immediate.native_navigation());
    }

    #[test]
    fn transient_history_does_not_shorten_the_click_window() {
        let mut route = link_witness(true);
        let start = Instant::now();
        let wait = NetworkWait::Navigation(start);
        let history = json!({"method":"Page.navigatedWithinDocument","params":{
            "frameId":"main","url":route.expected
        }});
        route.observe(&history);
        route.observe(&json!({"method":"Page.navigatedWithinDocument","params":{
            "frameId":"main","url":"https://example.test/"
        }}));
        assert!(route.scripted_route == ScriptedRoute::Left);
        assert!(!wait.quiet_window_complete(
            start + SCRIPTED_RENDER_WINDOW,
            start,
            Some(&route),
            true
        ));
        let next = start + Duration::from_millis(500);
        route.observe(&history);
        assert!(!wait.quiet_window_complete(next + NETWORK_QUIET_WINDOW, next, Some(&route), true));
        assert!(wait.quiet_window_complete(
            next + SCRIPTED_RENDER_WINDOW,
            next,
            Some(&route),
            true
        ));
    }

    #[test]
    fn scripted_link_grace_survives_document_open_and_a_request_without_commit() {
        let start = Instant::now();
        let change = start + SCRIPTED_ROUTE_WINDOW;
        let wait = NetworkWait::Navigation(start);
        for requested in [false, true] {
            let mut route = link_witness(true);
            if requested {
                // A 204 can leave a request ID but no committed loader.
                route.network_id = Some("request".into());
            }
            route.observe(&json!({"method":"Page.navigatedWithinDocument","params":{
                "frameId":"main","url":route.expected
            }}));
            assert!(route.scripted_route == ScriptedRoute::Current);
            route.observe(&json!({"method":"Page.documentOpened","params":{
                "frame":{"id":"main","url":route.expected,"loaderId":"original"}
            }}));
            assert!(!wait.quiet_window_complete(
                change + NETWORK_QUIET_WINDOW,
                change,
                Some(&route),
                true
            ));
            assert!(wait.quiet_window_complete(
                change + SCRIPTED_RENDER_WINDOW,
                change,
                Some(&route),
                true
            ));
            route.observe(&json!({"method":"Page.navigatedWithinDocument","params":{
                "frameId":"main","url":"https://example.test/"
            }}));
            assert!(route.scripted_route == ScriptedRoute::Left);
            assert!(!route.native_navigation());
            assert!(route.invalidated);
        }
    }

    #[test]
    fn scripted_link_grace_still_polls_the_task_guard_after_network_quiet() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (release, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let _socket = tungstenite::accept(stream)?;
            wait.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.origin_filter = Some(("owned".into(), "https://example.test".into()));
        cdp.track_announcements = true;
        let mut route = link_witness(true);
        route.observe(&json!({"method":"Runtime.bindingCalled","params":{
            "executionContextId":7,"name":"action-binding","payload":"invalid_click"
        }}));
        let expected = route.expected.clone();
        cdp.route_navigation = Some(route);
        // A silent peer would normally settle before cancellation.
        let cancel_at = Instant::now() + NETWORK_QUIET_WINDOW + Duration::from_millis(100);
        let result = cdp.settle_network_for_route(Some(LinkWait::Navigation(&expected)), &|| {
            if Instant::now() >= cancel_at {
                return Err(failure("cancelled"));
            }
            Ok(())
        });
        release.send(())?;
        peer.join().expect("test WebSocket peer panicked")?;
        assert_eq!(result.unwrap_err().to_string(), "cancelled");
        Ok(())
    }

    #[test]
    fn route_navigation_witness_requires_a_single_native_anchor_and_fresh_loader() {
        let expected = "https://example.test/details";
        for (reason, disposition, destination, eligible) in [
            ("anchorClick", "currentTab", expected, true),
            ("scriptInitiated", "currentTab", expected, false),
            ("anchorClick", "newTab", expected, false),
            (
                "anchorClick",
                "currentTab",
                "https://example.test/other",
                false,
            ),
        ] {
            let mut route = RouteNavigation {
                unchecked: false,
                frame: "main".to_owned(),
                initial_loader: "original".to_owned(),
                initial_url: "https://example.test/source".into(),
                expected: expected.to_owned(),
                scripted_route: ScriptedRoute::Unseen,
                direct_get: DirectGet::Waiting,
                anchor_requested: false,
                native_default_click: false,
                context: 1,
                binding: "binding".to_owned(),
                click_reports: 0,
                network_id: None,
                document: None,
                committed_loader: None,
                invalidated: false,
            };
            let request = json!({"method":"Page.frameRequestedNavigation","params":{
                "frameId":"main","reason":reason,"disposition":disposition,"url":destination
            }});
            route.observe(&request);
            route.observe(&json!({"method":"Fetch.requestPaused","params":{
                "frameId":"main","resourceType":"Document","networkId":"route-request",
                "request":{"url":expected,"method":"GET"}
            }}));
            route.observe(&json!({"method":"Page.frameNavigated","params":{"frame":{
                "id":"main","loaderId":"replacement","url":expected
            }}}));
            assert_eq!(
                !route.invalidated, eligible,
                "{reason} {disposition} {destination}"
            );
            assert_eq!(route.committed_loader.as_deref(), Some("replacement"));
            route.observe(&request);
            assert!(
                route.invalidated,
                "a second navigation must invalidate the witness"
            );
        }
    }

    #[test]
    fn route_abort_requires_the_original_guarded_document() {
        const URL: &str = "https://example.test/products/";
        let original = json!({"sessionId":"owned","method":"Fetch.requestPaused","params":{
            "requestId":"original","networkId":"navigation","resourceType":"Document","frameId":"main",
            "request":{"url":URL,"method":"GET"}
        }});
        for disagreement in [
            None,
            Some(("original_ack_session", json!("foreign"))),
            Some(("/params/requestId", json!("different"))),
            Some(("/params/networkId", json!("unrelated"))),
            Some(("/params/frameId", json!("child"))),
            Some((
                "/params/request/url",
                json!("https://example.test/elsewhere"),
            )),
            Some(("/params/request/method", json!("HEAD"))),
            Some(("/params/responseErrorReason", json!("Failed"))),
            Some(("/params/responseHeaders", json!([]))),
            Some(("/params/redirectedRequestId", json!("redirect"))),
            Some(("abort_reply_session", json!("foreign"))),
            Some(("abort_reply_error", json!("other error"))),
        ] {
            let mut route = RouteNavigation {
                unchecked: false,
                frame: "main".to_owned(),
                initial_loader: "before".to_owned(),
                initial_url: "https://example.test/source".into(),
                expected: URL.to_owned(),
                scripted_route: ScriptedRoute::Unseen,
                direct_get: DirectGet::Waiting,
                anchor_requested: true,
                native_default_click: true,
                context: 1,
                binding: "binding".to_owned(),
                click_reports: 1,
                network_id: None,
                document: None,
                committed_loader: None,
                invalidated: false,
            };
            route.observe(&original);
            let mut ack = json!({"sessionId":"owned","result":{}});
            let mut abort = original.clone();
            abort["params"]["responseErrorReason"] = json!("Aborted");
            let mut stale = json!({"sessionId":"owned","error":{"code":-32602,"message":"Invalid InterceptionId."}});
            if let Some((field, value)) = disagreement.as_ref() {
                match *field {
                    "original_ack_session" => ack["sessionId"] = value.clone(),
                    "abort_reply_session" => stale["sessionId"] = value.clone(),
                    "abort_reply_error" => stale["error"]["message"] = value.clone(),
                    "/params/responseHeaders" => abort["params"]["responseHeaders"] = value.clone(),
                    "/params/redirectedRequestId" => {
                        abort["params"]["redirectedRequestId"] = value.clone()
                    }
                    pointer => *abort.pointer_mut(pointer).unwrap() = value.clone(),
                }
            }
            let command = |event| {
                PausedNetworkCommand::new(
                    FilterCommand::Required("Fetch.continueRequest"),
                    NetworkGuardRequest::from_paused(event, true),
                    event,
                )
            };
            route.observe_guard_reply(&command(&original), &ack);
            route.observe(&abort);
            route.observe_guard_reply(&command(&abort), &stale);
            assert_eq!(
                route.expired_aborted_document(),
                disagreement.is_none(),
                "{disagreement:?}"
            );
            assert!(!route.replacement_committed());
        }
    }

    #[test]
    fn unannounced_ping_needs_precommit_pause_source_headers_and_receipt() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let cases = [
            "wrong_source",
            "duplicate_header",
            "no_headers",
            "different_headers",
            "different_id",
            "other_session",
            "after_commit",
            "wrong_commit",
            "no_click",
            "no_receipt",
            "failed",
            "redirect",
            "xhr",
            "wrong_frame",
            "late_mismatch",
            "matched",
        ];
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(stream)?;
            for _ in cases {
                socket.read()?;
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.track_announcements = true;
        cdp.origin_filter = Some(("owned".into(), "https://example.test".into()));
        for case in cases {
            let mut route = link_witness(true);
            route.native_default_click = case != "no_click";
            route.anchor_requested = true;
            route.network_id = Some("dest".into());
            let source = "https://example.test/source";
            let commit = json!({"sessionId":"owned","method":"Page.frameNavigated","params":{
                "frame":{"id":route.frame,"url":route.expected,"loaderId":if case=="wrong_commit" {"other"} else {"dest"}}
            }});
            let mut pause = json!({"sessionId":"owned","method":"Fetch.requestPaused","params":{
                "requestId":"pause","networkId":"ping","frameId":route.frame,"resourceType":"Ping",
                "request":{"method":"POST","url":"https://example.test/event","headers":{"Referer":source}}
            }});
            match case {
                "duplicate_header" => {
                    pause["params"]["request"]["headers"]["referer"] = json!(source)
                }
                "wrong_source" => {
                    pause["params"]["request"]["headers"]["Referer"] =
                        json!("https://example.test/other")
                }
                "redirect" => pause["params"]["redirectedRequestId"] = json!("earlier"),
                "xhr" => pause["params"]["resourceType"] = json!("XHR"),
                "wrong_frame" => pause["params"]["frameId"] = json!("child"),
                _ => {}
            }
            cdp.route_navigation = Some(route);
            if case == "after_commit" {
                cdp.process_network_event(&commit, None)?;
            }
            cdp.process_network_event(&pause, None)?;
            if case != "after_commit" {
                cdp.process_network_event(&commit, None)?;
            }
            if case != "no_headers" {
                cdp.process_network_event(&json!({
                    "sessionId":if case=="other_session" {"other"} else {"owned"},
                    "method":"Network.requestWillBeSentExtraInfo","params":{
                        "requestId":if case=="different_id" {"other"} else {"ping"},
                        "headers":{"referer":if case=="different_headers" {"https://example.test/other"} else {source}}
                    }
                }), None)?;
            }
            if case == "late_mismatch" {
                cdp.process_network_event(
                    &json!({"sessionId":"owned","method":"Network.requestWillBeSent",
                    "params":{"requestId":"ping","type":"Ping","loaderId":"dest"}}),
                    None,
                )?;
            }
            if case != "no_receipt" {
                cdp.process_network_event(&json!({"sessionId":"owned","method":"Network.responseReceivedExtraInfo",
                    "params":{"requestId":"ping","statusCode":if case=="failed" {403} else {201},"headers":{}}}),None)?;
            }
            assert!(!cdp.drained_after_quiet_window(), "guard outstanding");
            cdp.process_network_event(
                &json!({"id":cdp.next_id,"sessionId":"owned","result":{}}),
                None,
            )?;
            cdp.pending_network
                .insert("write".into(), PendingNetwork::Loading);
            assert!(!cdp.drained_after_quiet_window());
            cdp.pending_network.remove("write");
            assert_eq!(
                cdp.drained_after_quiet_window(),
                case == "matched",
                "{case}"
            );
            cdp.pending_network.clear();
        }
        peer.join().unwrap()
    }

    #[test]
    fn only_answered_pings_from_the_departed_document_can_stop_blocking_observation()
    -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let cases = [
            "before_commit",
            "after_commit",
            "early",
            "early_interleaved",
            "cancelled",
            "cancelled_after_receipt",
            "early_wrong_url",
            "early_redirect",
            "early_wrong_loader",
            "early_finished",
            "checked",
            "xhr",
            "frame",
            "loader",
            "redirect",
            "status",
            "other_session",
            "other_id",
            "other_url",
            "duplicate",
            "no_click",
            "other_commit",
            "invalidated",
            "no_receipt",
            "normal_response",
        ];
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(stream)?;
            for _ in cases {
                socket.read()?;
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.track_announcements = true;
        cdp.origin_filter = Some(("owned".into(), "https://example.test".into()));
        for case in cases {
            let expected = "https://example.test/target";
            cdp.route_navigation = Some(RouteNavigation {
                unchecked: case != "checked",
                frame: "main".into(),
                initial_loader: "old".into(),
                initial_url: "https://example.test/source".into(),
                expected: expected.into(),
                native_default_click: case != "no_click",
                scripted_route: ScriptedRoute::Unseen,
                direct_get: DirectGet::Waiting,
                anchor_requested: true,
                context: 7,
                binding: "test".into(),
                click_reports: 1,
                network_id: Some("dest".into()),
                committed_loader: None,
                document: None,
                invalidated: case == "invalidated",
            });
            let request = json!({"method":"POST","url":"https://example.test/seen"});
            let kind = if case == "xhr" { "XHR" } else { "Ping" };
            let pause = json!({"sessionId":"owned","method":"Fetch.requestPaused","params":{
                "requestId":"paused","networkId":"ping","frameId":"main","resourceType":kind,"request":request
            }});
            let mut sent = json!({"requestId":"ping","type":kind,"request":request,"frameId":"main","loaderId":"old"});
            match case {
                "frame" => sent["frameId"] = json!("subframe"),
                "loader" | "early_wrong_loader" => sent["loaderId"] = json!("dest"),
                "redirect" | "early_redirect" => sent["redirectResponse"] = json!({}),
                "other_url" | "early_wrong_url" => {
                    sent["request"]["url"] = json!("https://example.test/different")
                }
                _ => {}
            }
            let announcement =
                json!({"sessionId":"owned","method":"Network.requestWillBeSent","params":sent});
            if case.starts_with("early") {
                cdp.process_network_event(&announcement, None)?;
                if case == "early_interleaved" {
                    let mut second = announcement.clone();
                    second["params"]["requestId"] = json!("second");
                    cdp.process_network_event(&second, None)?;
                }
                if case == "early_finished" {
                    cdp.process_network_event(&json!({"sessionId":"owned","method":"Network.loadingFinished","params":{"requestId":"ping"}}), None)?;
                }
                cdp.process_network_event(&pause, None)?;
            } else {
                cdp.process_network_event(&pause, None)?;
                cdp.process_network_event(&announcement, None)?;
            }
            let receipt = json!({
                "sessionId":if case=="other_session" {"other"} else {"owned"},
                "method":"Network.responseReceivedExtraInfo","params":{
                    "requestId":if case=="other_id" {"different"} else {"ping"},
                    "statusCode":if case=="status" {403} else {201},"headers":{}
                }
            });
            let commit = json!({"sessionId":"owned","method":"Page.frameNavigated","params":{
                "frame":{"id":"main","url":expected,"loaderId":if case=="other_commit" {"another"} else {"dest"}}
            }});
            if case == "after_commit" {
                cdp.process_network_event(&commit, None)?;
            }
            if !matches!(case, "no_receipt" | "cancelled") {
                cdp.process_network_event(&receipt, None)?;
            }
            if case.starts_with("cancelled") {
                cdp.process_network_event(
                    &json!({"sessionId":"owned","method":"Network.loadingFailed",
                    "params":{"requestId":"ping","canceled":true,"errorText":"net::ERR_ABORTED"}}),
                    None,
                )?;
                assert!(cdp.pending_network.is_empty());
                assert!(
                    !cdp.route_navigation
                        .as_ref()
                        .unwrap()
                        .left_source_document()
                );
                cdp.process_network_event(
                    &json!({"id":cdp.next_id,"sessionId":"owned","result":{}}),
                    None,
                )?;
                assert!(cdp.drained_after_quiet_window());
                continue;
            }
            if case == "duplicate" {
                cdp.process_network_event(&receipt, None)?;
            }
            if case == "normal_response" {
                cdp.process_network_event(&json!({"sessionId":"owned","method":"Network.responseReceived","params":{"requestId":"ping"}}),None)?;
            }
            assert!(!cdp.drained_after_quiet_window(), "guard reply outstanding");
            cdp.process_network_event(
                &json!({"id":cdp.next_id,"sessionId":"owned","result":{}}),
                None,
            )?;
            if case == "before_commit" {
                assert!(cdp.navigation_wait_extension(expected).is_none());
                cdp.pending_network.insert(
                    "dest".into(),
                    PendingNetwork::ReadOnlyDocument(expected.into()),
                );
                assert_eq!(
                    cdp.navigation_wait_extension(expected),
                    Some(NETWORK_SETTLE_TIMEOUT)
                );
                assert!(!cdp.has_only_pending_route(expected));
                assert!(
                    cdp.navigation_wait_extension("https://example.test/other")
                        .is_none()
                );
                cdp.pending_network
                    .insert("write".into(), PendingNetwork::SourcePing);
                assert!(cdp.navigation_wait_extension(expected).is_none());
                cdp.pending_network.remove("write");
                cdp.pending_network.remove("dest");
            }
            if case != "after_commit" {
                assert!(
                    !cdp.drained_after_quiet_window(),
                    "source document still active"
                );
                cdp.process_network_event(&commit, None)?;
            }
            cdp.pending_network
                .insert("other".into(), PendingNetwork::Loading);
            assert!(cdp.navigation_wait_extension(expected).is_none());
            assert!(!cdp.drained_after_quiet_window());
            assert!(cdp.pending_network.contains_key("ping"));
            cdp.pending_network.remove("other");
            if case == "early_interleaved" {
                assert!(
                    !cdp.drained_after_quiet_window(),
                    "second beacon has no terminal event"
                );
                cdp.process_network_event(&json!({"sessionId":"owned","method":"Network.loadingFinished","params":{"requestId":"second"}}), None)?;
            }
            let eligible = matches!(
                case,
                "before_commit" | "after_commit" | "early" | "early_interleaved"
            );
            // A matching commit can land too late for a full quiet window.
            // Permit time to drain, without skipping the window or consuming evidence.
            assert_eq!(
                cdp.navigation_wait_extension(expected),
                eligible.then_some(COMMITTED_ROUTE_GRACE),
                "{case}"
            );
            assert!(
                cdp.navigation_wait_extension("https://example.test/other")
                    .is_none()
            );
            assert!(cdp.pending_network.contains_key("ping"));
            assert_eq!(cdp.drained_after_quiet_window(), eligible, "{case}");
            if eligible {
                assert_eq!(
                    cdp.navigation_wait_extension(expected),
                    Some(COMMITTED_ROUTE_GRACE),
                    "completed GET with an empty queue"
                );
            }
            cdp.pending_network.clear();
        }
        let route = cdp.route_navigation.as_mut().unwrap();
        route.network_id = None;
        route.committed_loader = None;
        assert!(!cdp.network_idle());
        assert!(!cdp.drained_after_quiet_window());
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn resuming_settlement_drains_queued_writes_and_restarts_quiet_time() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let (connected, wait_connected) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut socket = tungstenite::accept(stream)?;
            wait_connected.recv_timeout(Duration::from_secs(3))?;
            socket.send(Message::Text(json!({"sessionId":"owned","method":"Network.requestWillBeSent",
                "params":{"requestId":"write","type":"XHR","request":{"method":"POST","url":"https://example.test/form"}}}).to_string().into()))?;
            thread::sleep(Duration::from_millis(60));
            socket.send(Message::Text(
                json!({"sessionId":"owned","method":"Fetch.requestPaused","params":{
                    "requestId":"interception","networkId":"write","resourceType":"XHR",
                    "request":{"method":"POST","url":"https://example.test/form"}
                }})
                .to_string()
                .into(),
            ))?;
            let command: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(command["method"], "Fetch.continueRequest");
            socket.send(Message::Text(
                json!({"id":command["id"],"result":{}}).to_string().into(),
            ))?;
            socket.send(Message::Text(json!({"sessionId":"owned","method":"Network.loadingFinished","params":{"requestId":"write"}}).to_string().into()))?;
            wait_finished.recv_timeout(Duration::from_secs(3))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.track_announcements = true;
        cdp.origin_filter = Some(("owned".into(), "https://example.test".into()));
        cdp.socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))?;
        for (session, kind, method, pending) in [
            ("other", "Document", "GET", false),
            ("owned", "Image", "GET", false),
            ("owned", "Document", "GET", true),
            ("owned", "XHR", "POST", true),
        ] {
            cdp.process_network_event(&json!({"sessionId":session,"method":"Network.requestWillBeSent",
                "params":{"requestId":"early","type":kind,"request":{"method":method,"url":"https://example.test/early"}}}),None)?;
            assert_eq!(!cdp.network_idle(), pending, "{session} {kind}");
            assert_eq!(!cdp.drained_after_quiet_window(), pending);
            cdp.process_network_event(&json!({"sessionId":session,"method":"Network.loadingFinished","params":{"requestId":"early"}}),None)?;
            assert!(cdp.network_idle());
        }
        connected.send(())?;
        assert_eq!(cdp.socket.get_ref().peek(&mut [0u8; 1])?, 1);
        let started = Instant::now();
        cdp.resume_network_settlement(&|| Ok(()))?;
        assert!(started.elapsed() >= Duration::from_millis(150));
        assert!(cdp.pending_network.is_empty());
        assert!(cdp.filter_commands.is_empty());
        finished.send(())?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn route_settlement_requires_one_exact_direct_read_only_document() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let cases = [
            ("GET", "Document", "example.test", false, true),
            ("HEAD", "Document", "example.test", false, true),
            ("POST", "Document", "example.test", false, false),
            ("GET", "Document", "example.test", true, false),
            ("GET", "Document", "foreign.test", false, false),
            ("GET", "Image", "example.test", false, false),
        ];
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            for _ in cases {
                socket.read()?;
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        let expected = "https://example.test/products/";
        for (method, kind, host, redirected, eligible) in cases {
            let mut params = json!({
                "requestId":"paused","networkId":"navigation","resourceType":kind,
                "request":{"url":format!("https://{host}/products/"),"method":method}
            });
            if redirected {
                params["redirectedRequestId"] = json!("redirect");
            }
            cdp.handle_paused_request(&json!({"sessionId":"owned","params":params}), None)?;
            assert!(
                !cdp.has_only_pending_route(expected),
                "waiting for the filter reply"
            );
            cdp.process_network_event(&json!({"id":cdp.next_id,"result":{}}), None)?;
            assert_eq!(
                cdp.has_only_pending_route(expected),
                eligible,
                "{method} {kind} {host} redirect={redirected}"
            );
            assert!(!cdp.has_only_pending_route("https://example.test/other/"));
            if eligible {
                cdp.pending_network
                    .insert("write".to_owned(), PendingNetwork::Loading);
                assert!(!cdp.has_only_pending_route(expected));
                cdp.pending_network.remove("write");
                cdp.process_network_event(&json!({"sessionId":"owned","method":"Network.requestWillBeSent","params":{
                    "requestId":"navigation","request":{"url":expected,"method":method},"redirectResponse":{}
                }}), None)?;
                assert!(!cdp.has_only_pending_route(expected));
            }
            cdp.pending_network.clear();
        }
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn unread_fetch_requires_a_complete_identity_body() {
        let url = "https://example.test/event";
        let headers = |fields| json!({"type":"Fetch","response":{"url":url,"status":200,"protocol":"http/1.1","headers":fields}});
        let data = |bytes| json!({"dataLength":bytes});
        let mut pending = PendingNetwork::FetchHeaders(url.to_owned());
        assert!(!pending.observes_completion(
            "Network.responseReceived",
            &headers(json!({"content-length":"11"}))
        ));
        assert!(!pending.observes_completion("Network.dataReceived", &data(9)));
        assert!(pending.observes_completion("Network.dataReceived", &data(2)));

        for protocol in [None, Some("http/1.0"), Some("h2"), Some("h3")] {
            let mut response = headers(json!({"Content-Length":"11"}));
            let fields = response["response"].as_object_mut().unwrap();
            if let Some(protocol) = protocol {
                fields.insert("protocol".to_owned(), json!(protocol));
            } else {
                fields.remove("protocol");
            }
            let mut pending = PendingNetwork::FetchHeaders(url.to_owned());
            assert!(!pending.observes_completion("Network.responseReceived", &response));
            assert!(!pending.observes_completion("Network.dataReceived", &data(11)));
            assert!(pending.observes_completion("Network.loadingFinished", &json!({})));
        }

        for fields in [
            json!({}),
            json!({"Content-Length":"0"}),
            json!({"Content-Length":"-1"}),
            json!({"content-length":"11,11"}),
            json!({"content-length":"11","Content-Length":"11"}),
            json!({"Content-Length":"11","CONTENT-ENCODING":"gzip"}),
            json!({"Content-Length":"11","Transfer-Encoding":"chunked"}),
            json!({"Content-Length":"11","Content-Range":"bytes 0-10/200"}),
        ] {
            let mut pending = PendingNetwork::FetchHeaders(url.to_owned());
            assert!(!pending.observes_completion("Network.responseReceived", &headers(fields)));
            assert!(!pending.observes_completion("Network.dataReceived", &data(11)));
            assert!(pending.observes_completion("Network.loadingFinished", &json!({})));
        }
        let mut pending = PendingNetwork::FetchHeaders(url.to_owned());
        pending.observes_completion(
            "Network.responseReceived",
            &headers(json!({"Content-Length":"11"})),
        );
        assert!(!pending.observes_completion("Network.dataReceived", &data(12)));
        assert!(!pending.observes_completion("Network.dataReceived", &data(11)));

        let mut redirected = PendingNetwork::FetchHeaders(url.to_owned());
        redirected.observes_completion(
            "Network.requestWillBeSent",
            &json!({"redirectResponse":{"status":302}}),
        );
        redirected.observes_completion(
            "Network.responseReceived",
            &headers(json!({"Content-Length":"11"})),
        );
        assert!(!redirected.observes_completion("Network.dataReceived", &data(11)));
    }

    fn assert_prompt_cancellation<T: std::fmt::Debug>(
        ready: std::sync::mpsc::Receiver<()>,
        limit: Duration,
        run: impl FnOnce(&dyn Fn() -> BrowserResult<()>) -> BrowserResult<T>,
    ) {
        use std::cell::Cell;

        let peer_ready = Cell::new(false);
        let cancelled_at = Cell::new(None);
        let error = run(&|| {
            if cancelled_at.get().is_some() {
                return Err(failure("cancelled"));
            }
            // Allow the preflight check to pass even if the peer is already
            // ready. Arm cancellation inside the loop, then require another
            // poll without a reply or any further WebSocket event.
            if peer_ready.get() {
                cancelled_at.set(Some(Instant::now()));
            } else if ready.try_recv().is_ok() {
                peer_ready.set(true);
            }
            Ok(())
        })
        .unwrap_err();
        let latency = cancelled_at
            .get()
            .expect("cancellation was never armed")
            .elapsed();
        assert_eq!(error.to_string(), "cancelled");
        assert!(
            latency < limit,
            "cancellation took {latency:?}, limit {limit:?}"
        );
    }

    #[test]
    fn guarded_network_settlement_cancels_with_an_incomplete_effect() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (connected, ready) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let _socket = tungstenite::accept(stream)?;
            connected.send(())?;
            wait.recv_timeout(Duration::from_secs(2))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.pending_network
            .insert("incomplete-post".to_owned(), PendingNetwork::BodyBytes(2));
        for (session, request, bytes) in [
            ("other", "incomplete-post", 2),
            ("owned", "other-request", 2),
            ("owned", "incomplete-post", 1),
        ] {
            cdp.process_network_event(&json!({"method":"Network.dataReceived","sessionId":session,"params":{"requestId":request,"dataLength":bytes}}), None)?;
        }
        assert!(matches!(
            cdp.pending_network["incomplete-post"],
            PendingNetwork::BodyBytes(1)
        ));
        assert_prompt_cancellation(ready, Duration::from_millis(100), |guard| {
            cdp.settle_network_guarded(guard)
        });
        release.send(())?;
        let timeout = cdp
            .wait_for_network(Instant::now(), &|| Ok(()), NetworkWait::Resume)
            .unwrap_err();
        assert_eq!(
            timeout
                .downcast_ref::<NetworkSettlementTimeout>()
                .unwrap()
                .0,
            "body_bytes"
        );
        assert!(cdp.pending_network.contains_key("incomplete-post"));
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn document_fulfillment_survives_the_ui_observation_cutoff() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (requested, wait_request) = std::sync::mpsc::channel();
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(request["method"], "Fetch.getResponseBody");
            requested.send(request["id"].as_u64().unwrap())?;
            let fulfillment: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(fulfillment["method"], "Fetch.fulfillRequest");
            assert_eq!(fulfillment["params"]["requestId"], "document-response");
            for response in [
                json!({"id":fulfillment["id"],"result":{}}),
                json!({"sessionId":"owned","method":"Network.loadingFinished",
                    "params":{"requestId":"routing-post"}}),
            ] {
                socket.send(Message::Text(response.to_string().into()))?;
            }
            wait_finished.recv_timeout(Duration::from_secs(2))?;
            socket.get_ref().set_nonblocking(true)?;
            let next = socket.read();
            assert!(
                matches!(next, Err(tungstenite::Error::Io(ref error))
                if error.kind() == io::ErrorKind::WouldBlock),
                "unexpected replay: {next:?}"
            );
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.process_network_event(&json!({
            "method":"Fetch.requestPaused", "sessionId":"owned", "params":{
                "requestId":"document-response", "networkId":"routing-post", "resourceType":"Document",
                "request":{"url":"https://example.test/notes","method":"POST"},
                "responseStatusCode":200,
                "responseHeaders":[{"name":"Content-Type","value":"text/html"}]
            }
        }), None)?;
        let response_id = wait_request.recv_timeout(Duration::from_secs(2))?;
        let observation_cutoff = Instant::now();
        cdp.socket.get_mut().deadline = Some(observation_cutoff);
        let guard = || Ok(());
        let limits = ProbeLimits {
            deadline: Instant::now() + Duration::from_secs(1),
            guard: &guard,
        };
        assert!(cdp.process_call_event(
            &json!({"id":response_id,"result":{
                "body":"<form><input name='note'></form>", "base64Encoded":false
            }}),
            Some(limits)
        )?);
        assert_eq!(cdp.socket.get_ref().deadline, Some(observation_cutoff));
        cdp.settle_network_guarded(&guard)?;
        assert!(cdp.document_responses.is_empty());
        assert!(cdp.filter_commands.is_empty());
        assert!(cdp.pending_network.is_empty());
        finished.send(())?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn document_fulfillment_preserves_cancellation_and_socket_cutoff() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let mut socket = tungstenite::accept(stream)?;
            wait_finished.recv_timeout(Duration::from_secs(2))?;
            socket.get_ref().set_nonblocking(true)?;
            let next = socket.read();
            assert!(
                matches!(next, Err(tungstenite::Error::Io(ref error))
                if error.kind() == io::ErrorKind::WouldBlock),
                "cancelled write was queued: {next:?}"
            );
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        cdp.document_responses.insert(
            7,
            json!({
                "requestId":"document-response", "responseCode":200, "responseHeaders":[]
            }),
        );
        cdp.filter_commands.insert(
            7,
            PausedNetworkCommand::new(
                FilterCommand::Required("Fetch.getResponseBody"),
                NetworkGuardRequest::from_paused(&Value::Null, true),
                &Value::Null,
            ),
        );
        let observation_cutoff = Instant::now();
        cdp.socket.get_mut().deadline = Some(observation_cutoff);
        let cancelled = || Err(failure("cancelled"));
        let limits = ProbeLimits {
            deadline: Instant::now() + Duration::from_secs(1),
            guard: &cancelled,
        };
        let error = cdp
            .process_call_event(
                &json!({"id":7,"result":{
                    "body":"<form></form>", "base64Encoded":false
                }}),
                Some(limits),
            )
            .unwrap_err();
        assert_eq!(error.to_string(), "cancelled");
        assert_eq!(cdp.socket.get_ref().deadline, Some(observation_cutoff));
        finished.send(())?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn short_probe_handles_guarded_network_events_before_its_response() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            socket.send(Message::Text(
                json!({
                    "method":"Fetch.requestPaused", "sessionId":"owned", "params":{
                        "requestId":"resource", "resourceType":"Image", "request":{
                            "url":"https://example.test/image.png", "method":"GET"
                        }
                    }
                })
                .to_string()
                .into(),
            ))?;
            let guard: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(guard["method"], "Fetch.continueRequest");
            assert_eq!(guard["sessionId"], "owned");
            assert_eq!(guard["params"]["requestId"], "resource");
            for response in [
                json!({"id":guard["id"],"result":{}}),
                json!({"id":request["id"],"result":{"value":true}}),
            ] {
                socket.send(Message::Text(response.to_string().into()))?;
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        let result = cdp.call_until(
            "Runtime.evaluate",
            json!({"expression":"true"}),
            Some("owned"),
            Instant::now() + Duration::from_millis(100),
            &|| Ok(()),
        )?;
        assert_eq!(result["value"], true);
        assert!(cdp.filter_commands.is_empty());
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn ui_probe_expiring_at_the_next_guard_keeps_the_session_usable() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut socket = tungstenite::accept(stream)?;
            for (expression, value) in [("poll", "late"), ("observe", "current")] {
                let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(request["params"]["expression"], expression);
                socket.send(Message::Text(
                    json!({"id":request["id"],"result":{"value":value}})
                        .to_string()
                        .into(),
                ))?;
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(4))?;
        let deadline = Instant::now() + Duration::from_millis(100);
        let calls = std::cell::Cell::new(0);
        let error = cdp
            .call_ui_probe(json!({"expression":"poll"}), "owned", deadline, &|| {
                calls.set(calls.get() + 1);
                // Entry and the pre-write check pass. Deschedule at the next check.
                if calls.get() == 3 {
                    thread::sleep(deadline.saturating_duration_since(Instant::now()));
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.is::<CdpProbeTimeout>(), "{error}");
        let next = cdp.call(
            "Runtime.evaluate",
            json!({"expression":"observe"}),
            Some("owned"),
        )?;
        assert_eq!(next["value"], "current");
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn short_probe_times_out_without_replaying_and_ignores_its_late_response() -> BrowserResult<()>
    {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            let first: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            let second: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(first["method"], "Runtime.evaluate");
            assert_eq!(second["method"], "Runtime.evaluate");
            assert_eq!(second["id"].as_u64(), first["id"].as_u64().map(|id| id + 1));
            for (request, value) in [(first, "late"), (second, "current")] {
                socket.send(Message::Text(
                    json!({"id":request["id"],"result":{"value":value}})
                        .to_string()
                        .into(),
                ))?;
            }
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        let started = Instant::now();
        let error = cdp
            .call_until(
                "Runtime.evaluate",
                json!({"expression":"1"}),
                None,
                started + Duration::from_millis(50),
                &|| Ok(()),
            )
            .unwrap_err();
        assert!(error.downcast_ref::<CdpProbeTimeout>().is_some());
        assert!(started.elapsed() < Duration::from_millis(150));
        assert_eq!(
            cdp.call("Runtime.evaluate", json!({"expression":"2"}), None)?["value"],
            "current"
        );
        peer.join().expect("test WebSocket peer panicked")
    }

    #[test]
    fn short_probe_observes_cancellation_while_the_peer_is_silent() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (received, request_seen) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let mut socket = tungstenite::accept(stream)?;
            let _request = socket.read()?;
            received.send(())?;
            wait.recv_timeout(Duration::from_secs(2))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        assert_prompt_cancellation(request_seen, Duration::from_millis(150), |guard| {
            cdp.call_until(
                "Runtime.evaluate",
                json!({"expression":"1"}),
                None,
                Instant::now() + Duration::from_secs(1),
                guard,
            )
        });
        release.send(())?;
        peer.join().expect("test WebSocket peer panicked")
    }

    #[cfg(unix)]
    fn set_socket_buffer(stream: &TcpStream, option: libc::c_int) -> BrowserResult<()> {
        use std::os::fd::AsRawFd;
        let size: libc::c_int = 4096;
        let result = unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of_val(&size) as libc::socklen_t,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error().into())
        }
    }

    #[cfg(unix)]
    #[test]
    fn decision_network_write_has_a_local_deadline() -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (release, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            let mut socket = tungstenite::accept(stream)?;
            set_socket_buffer(socket.get_ref(), libc::SO_RCVBUF)?;
            // We echo this ID in the guard command. Make the reply too
            // large to flush, then deliberately leave the socket unread.
            socket.send(Message::Text(
                json!({
                    "method":"Fetch.requestPaused", "sessionId":"owned", "params":{
                        "requestId":"x".repeat(1024 * 1024), "resourceType":"Image", "request":{
                            "url":"https://example.test/image.png", "method":"GET"
                        }
                    }
                })
                .to_string()
                .into(),
            ))?;
            wait.recv_timeout(Duration::from_secs(9))?;
            Ok(())
        });
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut cdp = Cdp::connect(&endpoint, deadline)?;
        set_socket_buffer(cdp.socket.get_ref(), libc::SO_SNDBUF)?;
        cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
        let error = cdp
            .wait_for_network(deadline, &|| Ok(()), NetworkWait::ServeUntil(&|| false))
            .unwrap_err();
        release.send(())?;
        peer.join().expect("test WebSocket peer panicked")?;
        assert_eq!(error.to_string(), "CDP probe write deadline exceeded");
        assert!(Instant::now() < deadline);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn short_probe_bounds_blocked_writes_and_preserves_uncertainty() -> BrowserResult<()> {
        check_blocked_probe(false)?;
        check_blocked_probe(true)
    }

    #[cfg(unix)]
    fn check_blocked_probe(ui: bool) -> BrowserResult<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (ready, wait_ready) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            set_socket_buffer(socket.get_ref(), libc::SO_RCVBUF)?;
            ready.send(())?;
            let queued = wait.recv_timeout(Duration::from_secs(2))?;
            for _ in 0..queued {
                assert!(matches!(socket.read()?, Message::Binary(_)));
            }
            let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(request["method"], "Runtime.evaluate");
            // Flushing the pending frame must not queue the request again.
            assert!(matches!(socket.read()?, Message::Close(_)));
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        wait_ready.recv_timeout(Duration::from_secs(2))?;
        set_socket_buffer(cdp.socket.get_ref(), libc::SO_SNDBUF)?;
        cdp.socket.get_ref().set_nonblocking(true)?;
        // Establish backpressure before starting the cutoff, rather than
        // spending the short probe budget serializing a large JSON request.
        let padding = Message::Binary(vec![0; 64 * 1024].into());
        let mut queued = 0;
        loop {
            queued += 1;
            match cdp.socket.write(padding.clone()) {
                Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                    break;
                }
                Ok(()) if queued < 16 => {}
                result => panic!("fixture did not establish write backpressure: {result:?}"),
            }
        }
        let params = json!({"expression":"true"});
        let started = Instant::now();
        let deadline = started + Duration::from_millis(50);
        let error = if ui {
            cdp.call_ui_probe(params, "owned", deadline, &|| Ok(()))
        } else {
            cdp.call_until("Runtime.evaluate", params, None, deadline, &|| Ok(()))
        }
        .unwrap_err();
        let elapsed = started.elapsed();
        release.send(queued)?;
        cdp.socket.flush()?;
        cdp.socket.close(None)?;
        assert!(error.downcast_ref::<CdpProbeTimeout>().is_none());
        assert_eq!(error.to_string(), "CDP probe write deadline exceeded");
        assert!(elapsed < Duration::from_millis(150));
        peer.join().expect("test WebSocket peer panicked")
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    use std::cell::Cell;

    #[cfg(unix)]
    #[test]
    fn process_inventory_requires_complete_unambiguous_liveness() {
        for (inventory, expected) in [
            (
                b"0 0 Ss\n2 -2 Ss\n123 501 S+\n123 501 Z\n".as_slice(),
                GroupInventory::Live,
            ),
            (b"0 0 Ss\n123 501 ?\n", GroupInventory::Live),
            (
                b"0 0 Ss\n123 501 Z+\n987 501 R<\n",
                GroupInventory::ZombiesOnly,
            ),
            (b"0 0 Ss\n-1 -2 ?\n987 - R>!\n", GroupInventory::Absent),
        ] {
            assert_eq!(
                inventory_group_state(inventory, 123, 501).unwrap(),
                expected
            );
        }
        for invalid in [
            b"".as_slice(),
            b"123 501\n",
            b"123 501 S extra\n",
            b"-2 0 S\n",
            b"123 999 S\n",
            b"oops 501 S\n",
            b"123 uid S\n",
            b"123 501 \x01\n",
        ] {
            assert!(inventory_group_state(invalid, 123, 501).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires permission to inspect native process inventory"]
    fn native_process_inventory_distinguishes_a_live_and_reaped_owned_group() -> BrowserResult<()> {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("/bin/sleep")
            .arg("20")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let group = i32::try_from(child.id())?;
        let result = (|| {
            assert_eq!(
                process_group_in_inventory(group, Instant::now() + Duration::from_secs(2))?,
                GroupInventory::Live
            );
            child.kill()?;
            child.wait()?;
            assert_eq!(
                process_group_in_inventory(group, Instant::now() + Duration::from_secs(2))?,
                GroupInventory::Absent
            );
            Ok(())
        })();
        if child.try_wait()?.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires permission to inspect native process inventory"]
    fn cleanup_preserves_a_slow_same_group_member_until_its_natural_exit() -> BrowserResult<()> {
        use std::os::unix::process::CommandExt;
        let mut chrome = OwnedChrome {
            child: None,
            cleanup_complete: false,
            profile: unique_profile()?,
        };
        let mut leader = Command::new("/bin/sh")
            .args(["-c", "(/bin/sleep 3 && printf exited) &"])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut output = leader
            .stdout
            .take()
            .ok_or_else(|| failure("slow group member output missing"))?;
        let group = i32::try_from(leader.id())?;
        chrome.child = Some(leader);
        let leader = chrome.child.as_mut().unwrap();
        assert!(wait_for_owned_child(leader, Duration::from_secs(1))?);
        assert_eq!(
            process_group_in_inventory(group, Instant::now() + Duration::from_secs(1))?,
            GroupInventory::Live
        );
        chrome.finish()?;
        let mut message = String::new();
        output.read_to_string(&mut message)?;
        assert_eq!(message, "exited");
        assert!(!chrome.profile.exists());
        Ok(())
    }

    #[test]
    fn finished_owner_leaves_a_replacement_at_the_profile_path_alone() -> BrowserResult<()> {
        let profile = unique_profile()?;
        let mut chrome = OwnedChrome {
            child: None,
            cleanup_complete: false,
            profile: profile.clone(),
        };
        chrome.finish()?;
        assert!(!profile.exists());
        fs::create_dir(&profile)?;
        let marker = profile.join("other-owner");
        fs::write(&marker, "keep")?;
        chrome.finish()?;
        drop(chrome);
        assert_eq!(fs::read_to_string(&marker)?, "keep");
        fs::remove_dir_all(profile)?;
        Ok(())
    }

    #[test]
    fn failed_profile_cleanup_still_retries_on_drop() -> BrowserResult<()> {
        let parent = unique_profile()?;
        let profile = parent.join("profile");
        fs::write(&profile, "not a directory")?;
        let mut chrome = OwnedChrome {
            child: None,
            profile: profile.clone(),
            cleanup_complete: false,
        };
        assert!(matches!(
            chrome.finish(),
            Err(OwnedChromeCleanupError::ProfileRemoveFailed)
        ));
        fs::remove_file(&profile)?;
        fs::create_dir(&profile)?;
        drop(chrome);
        assert!(!profile.exists());
        fs::remove_dir(parent)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn owned_child_timeout_keeps_a_live_child_available_for_cleanup() -> BrowserResult<()> {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("/bin/sleep")
            .arg("20")
            .process_group(0)
            .spawn()?;
        let result = wait_for_owned_child(&mut child, Duration::from_millis(10));
        let live = child.try_wait()?.is_none();
        if live {
            child.kill()?;
        }
        let reaped = wait_for_owned_child(&mut child, OWNED_CHILD_TERMINATION_GRACE)?;
        assert!(!result?);
        assert!(live && reaped);
        assert!(wait_for_owned_child(&mut child, Duration::ZERO)?);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn termination_requires_the_owned_child_to_be_group_leader() -> BrowserResult<()> {
        let mut child = Command::new("/bin/sleep")
            .arg("20")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let result = terminate_owned_group(&mut child);
        let stayed_live = child.try_wait()?.is_none();
        if stayed_live {
            child.kill()?;
            child.wait()?;
        }
        assert!(matches!(
            result,
            Err(OwnedChromeCleanupError::GroupIdentityChanged)
        ));
        assert!(stayed_live);
        Ok(())
    }

    #[test]
    fn waiting_for_devtools_checks_cancellation_before_the_endpoint_exists() -> BrowserResult<()> {
        let chrome = OwnedChrome {
            child: None,
            cleanup_complete: false,
            profile: unique_profile()?,
        };
        let polls = Cell::new(0);
        let result =
            chrome.debugging_endpoint_guarded(Instant::now() + Duration::from_secs(2), &|| {
                polls.set(polls.get() + 1);
                if polls.get() == 2 {
                    Err(failure("cancelled"))
                } else {
                    Ok(())
                }
            });
        assert_eq!(result.unwrap_err().to_string(), "cancelled");
        assert_eq!(polls.get(), 2);
        Ok(())
    }

    #[test]
    fn an_already_cancelled_counter_never_reaches_the_provider() {
        let invoked = Cell::new(false);
        let result = run_counter_guarded(
            |_, _| {
                invoked.set(true);
                Ok(())
            },
            || Err(failure("cancelled")),
        );
        assert!(!invoked.get());
        assert_eq!(result.err().unwrap().to_string(), "cancelled");
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn cancellation_during_provider_selection_stops_before_input_and_cleans_up() {
        let cancelled = Cell::new(false);
        let result = run_counter_guarded(
            |_, _| {
                cancelled.set(true);
                Ok(())
            },
            || {
                if cancelled.get() {
                    Err(failure("cancelled"))
                } else {
                    Ok(())
                }
            },
        );
        assert!(
            cancelled.get(),
            "counter did not reach provider selection: {:?}",
            result.as_ref().err()
        );
        let error = result
            .err()
            .expect("counter completed despite cancellation");
        assert_eq!(error.to_string(), "cancelled");
    }
}
