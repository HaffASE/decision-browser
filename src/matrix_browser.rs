use super::{
    BrowserResult, COMMAND_TIMEOUT, Cdp, CdpProbeTimeout, CdpProtocolError, ExtractionPolicy,
    InitialNavigation, NetworkGuardCommandError, NetworkSettlementTimeout, NetworkWait,
    OwnedChrome, OwnedChromeCleanupFailure, PageGrant, combine_owned_cleanup, failure,
    number_field, string_field,
};
use serde_json::{Value, json};
use std::error::Error;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "matrix_browser/batch_qualification.rs"]
pub(super) mod batch_qualification;
#[path = "matrix_browser/guarded_forms.rs"]
mod guarded_forms;
#[path = "action_readiness.rs"]
mod readiness;
use readiness::{InputWindow, PROBE as INPUT_PROBE};

const OBSERVE: &str = include_str!("../assets/matrix_observation.js");
const RETAINED_OBSERVE: &str = include_str!("../assets/input_observation.js");
const CHECK_PUBLIC: &str = include_str!("../assets/functional_observation.js");
const UI_SETTLEMENT: &str = include_str!("../assets/ui_settlement.js");
const VIEWPORT: &str = "({width:innerWidth,height:innerHeight})";
const STATE_POLL: Duration = Duration::from_millis(10);
const ORDINARY_SETTLE: Duration = Duration::from_millis(50);
const COMBOBOX_SETTLE: Duration = Duration::from_millis(200);
const OWNED_PAGE_ENABLE_TIMEOUT: Duration = Duration::from_secs(10);
const SOCKET_NOT_CONNECTED: &str = "net::ERR_SOCKET_NOT_CONNECTED";
const ROUTE_RECONCILIATION_TIMEOUT: Duration = Duration::from_secs(1);
const ROUTE_CHANGE_TIMEOUT: Duration = Duration::from_secs(2);
static APPROVAL_TARGET_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum RouteSettlementFailure {
    PendingDocument,
    AbortedInterception,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteReconciliationPrerequisite {
    SettlementWitness,
    OriginGuard,
    RouteWitness,
    RouteValid,
    AnchorRequest,
    ExpectedRoute,
    DifferentSourceRoute,
    NetworkCorrelation,
    NativeDefaultClick,
    PendingRouteRequest,
    OnlyPendingRoute,
    CommittedLoader,
    MainFrame,
    FrameLoader,
    FrameRoute,
    ReachableFrame,
    ReplacementCommit,
    OriginalDocumentNotAborted,
    RendererRoute,
    RendererReady,
    NetworkSettled,
    GuardCommandsSettled,
    DocumentResponsesSettled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteReconciliation {
    Confirmed,
    Unconfirmed(RouteReconciliationPrerequisite),
}

#[cfg(test)]
impl RouteReconciliation {
    fn is_confirmed(self) -> bool {
        self == Self::Confirmed
    }
}

impl RouteReconciliationPrerequisite {
    pub(crate) fn evidence(self) -> String {
        let prerequisite = match self {
            Self::SettlementWitness => "settlement_witness",
            Self::OriginGuard => "origin_guard",
            Self::RouteWitness => "route_witness",
            Self::RouteValid => "route_valid",
            Self::AnchorRequest => "anchor_request",
            Self::ExpectedRoute => "expected_route",
            Self::DifferentSourceRoute => "different_source_route",
            Self::NetworkCorrelation => "network_correlation",
            Self::NativeDefaultClick => "native_default_click",
            Self::PendingRouteRequest => "pending_route_request",
            Self::OnlyPendingRoute => "only_pending_route",
            Self::CommittedLoader => "committed_loader",
            Self::MainFrame => "main_frame",
            Self::FrameLoader => "frame_loader",
            Self::FrameRoute => "frame_route",
            Self::ReachableFrame => "reachable_frame",
            Self::ReplacementCommit => "replacement_commit",
            Self::OriginalDocumentNotAborted => "original_document_not_aborted",
            Self::RendererRoute => "renderer_route",
            Self::RendererReady => "renderer_ready",
            Self::NetworkSettled => "network_settled",
            Self::GuardCommandsSettled => "guard_commands_settled",
            Self::DocumentResponsesSettled => "document_responses_settled",
        };
        format!("browser:route_reconciliation_unmet prerequisite={prerequisite}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecoveryEvidence {
    pub(crate) input_phase: &'static str,
    pub(crate) input_completion: &'static str,
    pub(crate) released_controls: &'static str,
    pub(crate) cdp: &'static str,
    pub(crate) origin_guard: &'static str,
    pub(crate) effect_correlation: &'static str,
    pub(crate) route_basis: &'static str,
}

impl Default for RecoveryEvidence {
    fn default() -> Self {
        Self {
            input_phase: "unknown",
            input_completion: "unknown",
            released_controls: "unknown",
            cdp: "unknown",
            origin_guard: "unknown",
            effect_correlation: "unknown",
            route_basis: "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BrowserDiagnostic {
    pub(crate) stage: &'static str,
    pub(crate) code: &'static str,
}

#[derive(Clone, Debug)]
pub(crate) struct FormActionPrecondition {
    pub(crate) native_form_id: u64,
    pub(crate) select_target: String,
    pub(crate) options: Value,
    pub(crate) expected_value: String,
    pub(crate) checkbox_target: String,
}

#[derive(Clone, Debug)]
pub(crate) enum ActionPrecondition {
    Form(FormActionPrecondition),
    Controls(Vec<Value>),
    GeneratedFill(GeneratedFill),
    Batch {
        index: usize,
        activity: u64,
    },
    StrictSubmission {
        existing: Option<Box<ActionPrecondition>>,
        expiry: Option<Instant>,
    },
}

#[derive(Debug)]
struct DiagnosedBrowserError {
    diagnostic: BrowserDiagnostic,
    cause: Box<dyn Error + Send + Sync>,
}

impl std::fmt::Display for DiagnosedBrowserError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.cause, formatter)
    }
}

impl Error for DiagnosedBrowserError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

pub(crate) fn browser_diagnostics(error: &(dyn Error + 'static)) -> Vec<BrowserDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut current = Some(error);
    while let Some(error) = current {
        if let Some(error) = error.downcast_ref::<DiagnosedBrowserError>() {
            diagnostics.push(error.diagnostic);
        } else if let Some(error) = error.downcast_ref::<OwnedChromeCleanupFailure>() {
            diagnostics.extend(
                error
                    .during_run
                    .iter()
                    .flat_map(|run| browser_diagnostics(run.as_ref())),
            );
            diagnostics.push(error.cleanup.diagnostic());
            break;
        }
        current = error.source();
    }
    diagnostics
}

fn diagnosed_error(
    stage: &'static str,
    code: &'static str,
    cause: Box<dyn Error + Send + Sync>,
) -> Box<dyn Error + Send + Sync> {
    DiagnosedBrowserError {
        diagnostic: BrowserDiagnostic { stage, code },
        cause,
    }
    .into()
}

fn at_browser_stage(
    stage: &'static str,
    fallback: &'static str,
    cause: Box<dyn Error + Send + Sync>,
) -> Box<dyn Error + Send + Sync> {
    if cause.downcast_ref::<DiagnosedBrowserError>().is_some() {
        return cause;
    }
    let code = if cause.downcast_ref::<CdpProbeTimeout>().is_some() {
        "cdp_command_timeout"
    } else if cause.is::<NetworkSettlementTimeout>() {
        "network_settlement_timeout"
    } else if cause.downcast_ref::<CdpProtocolError>().is_some() {
        "cdp_protocol_error"
    } else if cause.downcast_ref::<tungstenite::Error>().is_some() {
        "cdp_transport_failed"
    } else {
        match cause.to_string().as_str() {
            "cancelled" => "cancelled",
            "budget_limit" | "CDP run deadline exceeded" => "budget_limit",
            "Chrome not found; set DECISION_BROWSER_CHROME to its executable"
            | "DECISION_BROWSER_CHROME must name a browser executable" => "executable_unavailable",
            "Chrome did not publish its CDP endpoint within 10 seconds" => "endpoint_timeout",
            "CDP WebSocket handshake timed out" => "handshake_timeout",
            "network guard command failed" => "network_guard_failed",
            "navigation escaped matrix origin" | "public navigation escaped Products scope" => {
                "origin_changed"
            }
            "document changed before input" | "document changed before final checks" => {
                "document_changed"
            }
            "target became stale, obscured or offscreen" => "target_unavailable",
            "target changed after hover" => "target_changed_after_hover",
            "target semantics changed after snapshot" => "target_semantics_changed",
            text if text.starts_with("CDP command timed out: ") => "cdp_command_timeout",
            _ => fallback,
        }
    };
    diagnosed_error(stage, code, cause)
}

fn destroyed_context(error: &(dyn Error + 'static)) -> bool {
    error
        .downcast_ref::<CdpProtocolError>()
        .is_some_and(|error| {
            error.code == Some(-32000)
                && matches!(
                    error.detail["message"].as_str(),
                    Some(
                        "Cannot find context with specified id"
                            | "Execution context was destroyed."
                    )
                )
        })
}

fn initial_navigation_error(error: &Value) -> Box<dyn Error + Send + Sync> {
    let code = match error.as_str() {
        Some(SOCKET_NOT_CONNECTED) => "socket_not_connected",
        Some("net::ERR_CONNECTION_REFUSED") => "connection_refused",
        Some("net::ERR_CONNECTION_RESET") => "connection_reset",
        Some("net::ERR_TIMED_OUT" | "net::ERR_CONNECTION_TIMED_OUT") => "network_timeout",
        Some("net::ERR_INTERNET_DISCONNECTED") => "offline",
        Some("net::ERR_ADDRESS_UNREACHABLE") => "address_unreachable",
        Some("net::ERR_PROXY_CONNECTION_FAILED") => "proxy_connection_failed",
        Some("net::ERR_TUNNEL_CONNECTION_FAILED") => "tunnel_connection_failed",
        Some("net::ERR_SSL_PROTOCOL_ERROR") => "tls_protocol_error",
        Some(text) if text.starts_with("net::ERR_CERT_") => "certificate_error",
        Some("net::ERR_NAME_NOT_RESOLVED") => "name_not_resolved",
        Some("net::ERR_ABORTED") => "aborted",
        Some("net::ERR_BLOCKED_BY_CLIENT") => "blocked_by_client",
        _ => "navigation_failed",
    };
    diagnosed_error(
        "initial_navigation",
        code,
        failure("initial navigation failed"),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExistingTabPresentation {
    Foreground,
    Background,
}

/// Monotonic browser phase totals for the deterministic benchmark runner.
#[derive(Clone, Copy, Debug, Default)]
pub struct MatrixPhaseTimings {
    pub dispatch: Duration,
    pub settle: Duration,
    pub observe: Duration,
    pub verify: Duration,
    pub ui_ready: u32,
    pub ui_window_elapsed: u32,
    pub ui_document_changed: u32,
}

#[derive(Clone, Copy, Debug)]
enum UiProbe {
    Ordinary,
    Combobox,
}

#[derive(Debug, PartialEq, Eq)]
enum UiSettlement {
    Ready,
    WindowElapsed,
    DocumentChanged,
}

#[derive(Clone, Copy)]
enum PageAccess<'a> {
    Interactive,
    Extraction(Option<&'a PageGrant>),
}

struct Navigation<'a> {
    goal: &'a str,
    simple: bool,
}

struct ExtractionCapture {
    frame: String,
    loader: String,
    context: i64,
    generation: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct GeneratedFill {
    text: String,
    choice: Value,
}

impl GeneratedFill {
    fn matches_choice(&self, current: &Value) -> bool {
        if current == &self.choice {
            return true;
        }
        // formOwner is numbered in visibility order in each snapshot.
        // The stable nativeFormId and original target resolver still bind
        // the field to the actual form.
        if current["id"] != self.choice["id"]
            || !self.choice["nativeFormId"].is_u64()
            || !current["formOwner"].is_u64()
        {
            return false;
        }
        let mut normalized = current.clone();
        normalized["formOwner"] = self.choice["formOwner"].clone();
        normalized == self.choice
    }
}

/// Renderer identity retained only by the driver while a human reviews a step.
#[derive(Clone)]
pub(crate) struct ActionApproval {
    frame: String,
    loader: String,
    context: i64,
    backend_node: u64,
    url: String,
    operation: String,
    target: String,
    value: Option<String>,
    choice: Value,
    targets_token: Option<String>,
}

#[derive(Default)]
struct DispatchChecks<'a> {
    probe: Option<UiProbe>,
    approval: Option<&'a ActionApproval>,
    precondition: Option<&'a ActionPrecondition>,
    navigation: bool,
}

pub struct MatrixPage {
    cdp: Cdp,
    session: String,
    origin: String,
    world: Option<i64>,
    world_loader: Option<String>,
    #[cfg(test)]
    sequential_input_ui: bool,
    watch_input: bool,
    input_window: Option<InputWindow>,
    observed_url: String,
    observed_choices: Vec<Value>,
    navigation_goal: String,
    task_scope: bool,
    background_focus_emulation_unavailable: bool,
    timings: MatrixPhaseTimings,
    input_started: bool,
    input_phase: &'static str,
    extraction_capture: Option<ExtractionCapture>,
    action_approval: Option<ActionApproval>,
    completed_route: bool,
    reconciled_route: Option<&'static str>,
    input_controls_used: bool,
    input_release_acknowledged: bool,
    strict_forms: bool,
    enter_targets: Vec<String>,
    submit_targets: Vec<String>,
}

pub fn run_scenario<T>(
    url: &str,
    timeout: Duration,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_page(url, timeout, false, &|| Ok(()), run)
}

/// Execute an admitted HTTP(S) task in an owned browser on its starting origin.
pub fn run_task_scenario<T>(
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_page(url, timeout, true, guard, run)
}

pub(crate) fn run_navigation_scenario<T>(
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    goal: &str,
    simple: bool,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_page_with_access(
        url,
        timeout,
        true,
        guard,
        PageAccess::Interactive,
        Some(Navigation { goal, simple }),
        run,
    )
}

// A stream can update the DOM between CDP calls, even when the URL, loader
// and execution context stay the same. Observe data and checks synchronously.
fn extraction_expression(mode: &str, checks: &[Value]) -> BrowserResult<String> {
    let verify = if checks.is_empty() {
        "null".to_owned()
    } else {
        format!("{CHECK_PUBLIC}({})", serde_json::to_string(checks)?)
    };
    Ok(format!(
        r#"(() => {{
            globalThis.__decisionExtractionDocument = document;
            try {{
                const data = ({})({});
                const checks = {verify};
                return {{data, checks, url: location.href, sameDocument: globalThis.__decisionExtractionDocument === document}};
            }} catch (error) {{
                return {{error: error.message === 'extract_capture_limit' ? 'budget_limit' : 'invalid_request'}};
            }}
        }})()"#,
        include_str!("../assets/page_extraction.js"),
        serde_json::to_string(mode)?
    ))
}

pub(crate) fn run_extraction_scenario<T>(
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    existing: Option<ExistingTabPresentation>,
    grant: Option<&PageGrant>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    let result = if let Some(presentation) = existing {
        let endpoint = read_devtools_file(&selected_devtools_file()?)?;
        run_existing_endpoint_with_access(
            &endpoint,
            url,
            timeout,
            guard,
            (presentation, PageAccess::Extraction(None)),
            enable_background_focus,
            run,
        )
    } else {
        run_page_with_access(
            url,
            timeout,
            true,
            guard,
            PageAccess::Extraction(grant),
            None,
            run,
        )
    };
    result.map_err(MatrixPage::extraction_error)
}

/// Attach to an explicitly selected local Chrome and own only an acknowledged tab.
pub fn run_existing_task_scenario<T>(
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_existing_task_scenario_with_presentation(
        url,
        timeout,
        guard,
        ExistingTabPresentation::Foreground,
        run,
    )
}

pub(crate) fn run_existing_task_scenario_with_presentation<T>(
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    presentation: ExistingTabPresentation,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    let path = selected_devtools_file()?;
    let endpoint = read_devtools_file(&path)?;
    run_existing_endpoint_with_presentation(&endpoint, url, timeout, guard, presentation, run)
}

pub fn existing_chrome_available() -> bool {
    selected_devtools_file()
        .and_then(|path| read_devtools_file(&path))
        .is_ok()
}

pub(crate) fn explicit_existing_chrome_available() -> bool {
    explicit_devtools_file()
        .is_some_and(|path| path.and_then(|path| read_devtools_file(&path)).is_ok())
}

fn explicit_devtools_file() -> Option<BrowserResult<std::path::PathBuf>> {
    std::env::var_os("DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT").map(|path| {
        let path = std::path::PathBuf::from(path);
        if !path.is_absolute() {
            return Err(failure("invalid_devtools_path"));
        }
        Ok(path)
    })
}

fn selected_devtools_file() -> BrowserResult<std::path::PathBuf> {
    use std::path::PathBuf;
    if let Some(path) = explicit_devtools_file() {
        return path;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| failure("devtools_port_unreadable"))?;
    let root = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Google/Chrome")
    } else if cfg!(target_os = "linux") {
        let config = std::env::var_os("CHROME_CONFIG_HOME")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        config.join("google-chrome")
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join("AppData/Local"))
            .join("Google/Chrome/User Data")
    } else {
        return Err(failure("existing_chrome_unsupported"));
    };
    Ok(root.join("DevToolsActivePort"))
}

fn parse_devtools_file(bytes: &[u8]) -> BrowserResult<String> {
    let text = std::str::from_utf8(bytes).map_err(|_| failure("devtools_port_malformed"))?;
    if bytes.len() > 4096 || !text.is_ascii() || text.contains('\r') {
        return Err(failure("devtools_port_malformed"));
    }
    let lines = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect::<Vec<_>>();
    if lines.len() != 2 {
        return Err(failure("devtools_port_malformed"));
    }
    let port = lines[0]
        .parse::<u16>()
        .map_err(|_| failure("devtools_port_malformed"))?;
    let token = lines[1]
        .strip_prefix("/devtools/browser/")
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .ok_or_else(|| failure("endpoint_rejected"))?;
    if port == 0 || lines[0] != port.to_string() {
        return Err(failure("devtools_port_malformed"));
    }
    Ok(format!("ws://127.0.0.1:{port}/devtools/browser/{token}"))
}

fn read_devtools_file(path: &std::path::Path) -> BrowserResult<String> {
    use std::io::Read;
    let before =
        std::fs::symlink_metadata(path).map_err(|_| failure("devtools_port_unreadable"))?;
    if !before.is_file() || before.file_type().is_symlink() || before.len() > 4096 {
        return Err(failure("devtools_port_unreadable"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.nlink() != 1 || before.mode() & 0o022 != 0 {
            return Err(failure("devtools_port_unreadable"));
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| failure("devtools_port_unreadable"))?;
    let opened = file.metadata()?;
    let after = std::fs::symlink_metadata(path)?;
    if after.file_type().is_symlink() || !opened.is_file() {
        return Err(failure("devtools_port_unreadable"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if before.dev() != opened.dev()
            || before.ino() != opened.ino()
            || after.dev() != opened.dev()
            || after.ino() != opened.ino()
            || opened.uid() != unsafe { libc::getuid() }
            || opened.nlink() != 1
            || opened.mode() & 0o022 != 0
        {
            return Err(failure("devtools_port_unreadable"));
        }
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    parse_devtools_file(&bytes)
}

fn target_inventory(cdp: &mut Cdp) -> BrowserResult<Vec<String>> {
    let result = cdp.call("Target.getTargets", json!({}), None)?;
    result["targetInfos"]
        .as_array()
        .ok_or_else(|| failure("target_inventory_failed"))?
        .iter()
        .filter(|info| info["type"] == "page")
        .map(|info| string_field(info, "targetId"))
        .collect()
}

fn close_existing_target(endpoint: &str, target: &str, before: &[String]) -> BrowserResult<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut cleanup = Cdp::connect(endpoint, deadline).map_err(|_| failure("cleanup_unknown"))?;
    let result = cleanup
        .call("Target.closeTarget", json!({"targetId":target}), None)
        .map_err(|_| failure("cleanup_unknown"))?;
    if result["success"] != true {
        return Err(failure("cleanup_unknown"));
    }
    loop {
        let after = target_inventory(&mut cleanup).map_err(|_| failure("cleanup_unknown"))?;
        if !after.iter().any(|id| id == target) {
            // An unowned new target may be a popup. Its ownership is unresolved.
            if after.iter().any(|id| !before.contains(id)) {
                return Err(failure("cleanup_unknown"));
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(failure("cleanup_unknown"));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
fn run_existing_endpoint<T>(
    endpoint: &str,
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_existing_endpoint_with_presentation(
        endpoint,
        url,
        timeout,
        guard,
        ExistingTabPresentation::Foreground,
        run,
    )
}

fn create_existing_target(
    cdp: &mut Cdp,
    presentation: ExistingTabPresentation,
    before: &[String],
) -> BrowserResult<String> {
    let mut params = json!({"url":"about:blank"});
    if presentation == ExistingTabPresentation::Background {
        params["background"] = json!(true);
    }
    let created = cdp
        .call("Target.createTarget", params, None)
        .map_err(|error| {
            if presentation == ExistingTabPresentation::Background
                && error
                    .downcast_ref::<CdpProtocolError>()
                    .is_some_and(|error| error.unsupported_command("Target.createTarget"))
            {
                failure("existing_chrome_background_unsupported")
            } else {
                failure("cleanup_unknown")
            }
        })?;
    let target = string_field(&created, "targetId").map_err(|_| failure("cleanup_unknown"))?;
    if before.contains(&target) {
        return Err(failure("cleanup_unknown"));
    }
    Ok(target)
}

fn enable_background_focus(cdp: &mut Cdp, session: &str) -> BrowserResult<bool> {
    match cdp.call(
        "Emulation.setFocusEmulationEnabled",
        json!({"enabled":true}),
        Some(session),
    ) {
        Ok(_) => Ok(true),
        Err(error)
            if error
                .downcast_ref::<CdpProtocolError>()
                .is_some_and(|error| {
                    error.unsupported_command("Emulation.setFocusEmulationEnabled")
                }) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn run_existing_endpoint_with_presentation<T>(
    endpoint: &str,
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    presentation: ExistingTabPresentation,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_existing_endpoint_with_focus(
        endpoint,
        url,
        timeout,
        guard,
        presentation,
        enable_background_focus,
        run,
    )
}

fn run_existing_endpoint_with_focus<T>(
    endpoint: &str,
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    presentation: ExistingTabPresentation,
    enable_focus: impl FnOnce(&mut Cdp, &str) -> BrowserResult<bool>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_existing_endpoint_with_access(
        endpoint,
        url,
        timeout,
        guard,
        (presentation, PageAccess::Interactive),
        enable_focus,
        run,
    )
}

fn run_existing_endpoint_with_access<T>(
    endpoint: &str,
    url: &str,
    timeout: Duration,
    guard: &dyn Fn() -> BrowserResult<()>,
    presentation_and_access: (ExistingTabPresentation, PageAccess),
    enable_focus: impl FnOnce(&mut Cdp, &str) -> BrowserResult<bool>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    let (presentation, access) = presentation_and_access;
    guard()?;
    // Parse again so every reconnect stays bound to a full browser endpoint.
    let parsed_endpoint = reqwest::Url::parse(endpoint)?;
    if parsed_endpoint.scheme() != "ws"
        || parsed_endpoint.host_str() != Some("127.0.0.1")
        || parsed_endpoint.port().is_none()
        || !parsed_endpoint.username().is_empty()
        || parsed_endpoint.password().is_some()
        || parsed_endpoint.query().is_some()
        || parsed_endpoint.fragment().is_some()
        || !parsed_endpoint.path().starts_with("/devtools/browser/")
    {
        return Err(failure("endpoint_rejected"));
    }
    let parsed = reqwest::Url::parse(url)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(failure("invalid_start_url"));
    }
    let deadline = Instant::now() + timeout;
    let mut cdp = Cdp::connect(endpoint, deadline)?;
    let before = target_inventory(&mut cdp)?;
    guard()?;
    let target = create_existing_target(&mut cdp, presentation, &before)?;
    let mut retained_extraction_page = None;
    let result = (|| {
        let attached = cdp.call(
            "Target.attachToTarget",
            json!({"targetId":target,"flatten":true}),
            None,
        )?;
        let session = string_field(&attached, "sessionId")?;
        cdp.call("Page.enable", json!({}), Some(&session))?;
        cdp.call("Runtime.enable", json!({}), Some(&session))?;
        let background_focus_emulation_unavailable = presentation
            == ExistingTabPresentation::Background
            && !enable_focus(&mut cdp, &session)?;
        match access {
            PageAccess::Interactive => {
                cdp.restrict_origin(&session, &parsed.origin().ascii_serialization(), false)?
            }
            PageAccess::Extraction(_) => {
                cdp.restrict_extraction(&session, &parsed, ExtractionPolicy::ExistingChrome, guard)?
            }
        }
        let mut page = MatrixPage {
            cdp,
            session,
            origin: parsed.origin().ascii_serialization(),
            world: None,
            world_loader: None,
            #[cfg(test)]
            sequential_input_ui: false,
            watch_input: false,
            input_window: None,
            observed_url: String::new(),
            observed_choices: Vec::new(),
            navigation_goal: String::new(),
            task_scope: true,
            background_focus_emulation_unavailable,
            timings: MatrixPhaseTimings::default(),
            input_started: false,
            input_phase: "before_input",
            extraction_capture: None,
            action_approval: None,
            completed_route: false,
            reconciled_route: None,
            input_controls_used: false,
            input_release_acknowledged: false,
            strict_forms: false,
            enter_targets: Vec::new(),
            submit_targets: Vec::new(),
        };
        let result = page
            .navigate_initial(url, access, guard, false)
            .and_then(|()| run(&mut page));
        if matches!(access, PageAccess::Extraction(_)) {
            // Detaching Fetch can release paused requests. Keep this session
            // attached until the separate cleanup connection closes its tab.
            retained_extraction_page = Some(page);
        }
        result
    })();
    let cleanup = close_existing_target(endpoint, &target, &before);
    drop(retained_extraction_page);
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (_, Err(_)) => Err(failure("cleanup_unknown")),
        (Err(error), Ok(())) => Err(error),
    }
}

fn run_page<T>(
    url: &str,
    timeout: Duration,
    task_scope: bool,
    guard: &dyn Fn() -> BrowserResult<()>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    run_page_with_access(
        url,
        timeout,
        task_scope,
        guard,
        PageAccess::Interactive,
        None,
        run,
    )
}

fn enable_owned_page_events(
    cdp: &mut Cdp,
    session: &str,
    guard: &dyn Fn() -> BrowserResult<()>,
) -> BrowserResult<()> {
    // The newly attached renderer may still be starting. Wait for this one
    // acknowledgement under the existing task deadline without resending it.
    let deadline = cdp.deadline.min(Instant::now() + OWNED_PAGE_ENABLE_TIMEOUT);
    cdp.call_until("Page.enable", json!({}), Some(session), deadline, guard)?;
    Ok(())
}

fn run_page_with_access<T>(
    url: &str,
    timeout: Duration,
    task_scope: bool,
    guard: &dyn Fn() -> BrowserResult<()>,
    access: PageAccess,
    navigation: Option<Navigation<'_>>,
    run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
) -> BrowserResult<T> {
    guard()?;
    let parsed = reqwest::Url::parse(url)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return Err(failure("invalid_start_url"));
    }
    let deadline = Instant::now() + timeout;
    // Prefer visible desktop navigation to opening a scripted menu. Choose
    // the window before loading the page, without resizing existing Chrome.
    let simple = navigation.as_ref().is_some_and(|nav| nav.simple);
    let mut chrome = if navigation.is_some() {
        OwnedChrome::launch_with_window(true, (1280, 900), simple)
    } else {
        OwnedChrome::launch()
    }
    .map_err(|error| at_browser_stage("chrome_launch", "launch_failed", error))?;
    let mut retained_page = None;
    let outcome = (|| {
        let endpoint = chrome
            .debugging_endpoint_guarded(deadline, guard)
            .map_err(|error| at_browser_stage("cdp_ready", "endpoint_unavailable", error))?;
        let mut cdp = Cdp::connect(&endpoint, deadline)
            .map_err(|error| at_browser_stage("cdp_ready", "connection_failed", error))?;
        if !task_scope
            && !(parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1")
                || url == crate::matrix_fixtures::PUBLIC_START_URL)
        {
            return Err(failure("matrix URL is outside the fixture boundary"));
        }
        let session = (|| -> BrowserResult<String> {
            guard()?;
            let context = cdp.call("Target.createBrowserContext", json!({}), None)?;
            let context_id = string_field(&context, "browserContextId")?;
            let target = cdp.call(
                "Target.createTarget",
                json!({"url":"about:blank", "browserContextId":context_id}),
                None,
            )?;
            let target_id = string_field(&target, "targetId")?;
            let attached = cdp.call(
                "Target.attachToTarget",
                json!({"targetId":target_id,"flatten":true}),
                None,
            )?;
            let session = string_field(&attached, "sessionId")?;
            if matches!(access, PageAccess::Interactive) {
                enable_owned_page_events(&mut cdp, &session, guard).map_err(|error| {
                    if error.is::<CdpProbeTimeout>() {
                        diagnosed_error("cdp_ready", "page_enable_timeout", error)
                    } else {
                        error
                    }
                })?;
            } else {
                cdp.call("Page.enable", json!({}), Some(&session))?;
            }
            cdp.call("Runtime.enable", json!({}), Some(&session))?;
            match access {
                PageAccess::Extraction(grant) => cdp.restrict_extraction(
                    &session,
                    &parsed,
                    ExtractionPolicy::Isolated(grant.cloned()),
                    guard,
                )?,
                PageAccess::Interactive if task_scope => {
                    // A new, disposable context is the only place a simple
                    // navigation may reuse fresh resources across documents.
                    cdp.restrict_origin(&session, &parsed.origin().ascii_serialization(), simple)?
                }
                PageAccess::Interactive => {}
            }
            Ok(session)
        })()
        .map_err(|error| at_browser_stage("cdp_ready", "session_setup_failed", error))?;
        let mut page = MatrixPage {
            cdp,
            session,
            origin: parsed.origin().ascii_serialization(),
            world: None,
            world_loader: None,
            #[cfg(test)]
            sequential_input_ui: false,
            watch_input: false,
            input_window: None,
            observed_url: String::new(),
            observed_choices: Vec::new(),
            navigation_goal: navigation.map_or_else(String::new, |nav| nav.goal.to_owned()),
            task_scope,
            background_focus_emulation_unavailable: false,
            timings: MatrixPhaseTimings::default(),
            input_started: false,
            input_phase: "before_input",
            extraction_capture: None,
            action_approval: None,
            completed_route: false,
            reconciled_route: None,
            input_controls_used: false,
            input_release_acknowledged: false,
            strict_forms: false,
            enter_targets: Vec::new(),
            submit_targets: Vec::new(),
        };
        if simple {
            page.track_navigation_announcements();
        }
        let result = page
            .navigate_initial(url, access, guard, true)
            .and_then(|()| run(&mut page));
        if guard().is_ok() {
            let _ = page.cdp.call("Browser.close", json!({}), None);
        }
        // A cancelled or timed-out command can leave Fetch requests paused.
        // Detaching releases them, so retain the session through owner cleanup.
        retained_page = Some(page);
        result
    })();
    let cleanup = chrome.finish();
    drop(chrome);
    drop(retained_page);
    combine_owned_cleanup(outcome, cleanup)
}

fn unique_enabled_option(select: &Value, value: &str) -> bool {
    let Some(options) = select["options"].as_array() else {
        return false;
    };
    let mut matches = options.iter().filter(|option| option["value"] == value);
    !value.is_empty()
        && matches
            .next()
            .is_some_and(|option| option["disabled"] == false)
        && matches.next().is_none()
}

impl MatrixPage {
    fn navigate_initial(
        &mut self,
        url: &str,
        access: PageAccess,
        guard: &dyn Fn() -> BrowserResult<()>,
        owned: bool,
    ) -> BrowserResult<()> {
        guard()?;
        let extracting = matches!(access, PageAccess::Extraction(_));
        if owned && !extracting && self.task_scope {
            self.cdp.initial_navigation = Some(InitialNavigation::BeforeDocumentHeaders);
        }
        let navigation = if owned || extracting {
            let deadline = if extracting {
                self.cdp.deadline
            } else {
                // First HTTPS navigation can include a cold connection and redirects.
                self.cdp.deadline.min(
                    Instant::now()
                        + if self.task_scope {
                            Duration::from_secs(10)
                        } else {
                            COMMAND_TIMEOUT
                        },
                )
            };
            let navigate = |cdp: &mut Cdp| {
                cdp.call_until(
                    "Page.navigate",
                    json!({"url":url}),
                    Some(&self.session),
                    deadline,
                    guard,
                )
            };
            navigate(&mut self.cdp).and_then(|first| {
                // Retry a failed initial HTTPS load only before any document
                // response or pending network effect. The guard stays attached.
                if self.origin.starts_with("https://")
                    && first["errorText"] == SOCKET_NOT_CONNECTED
                    && first["isDownload"] != true
                    && self.cdp.can_repeat_initial_navigation()
                    && Instant::now() < deadline
                {
                    self.cdp.initial_route = Default::default();
                    return navigate(&mut self.cdp);
                }
                Ok(first)
            })
        } else {
            self.cdp
                .call("Page.navigate", json!({"url":url}), Some(&self.session))
        };
        self.cdp.initial_navigation = None;
        let navigation = navigation
            .map_err(|error| at_browser_stage("initial_navigation", "navigation_failed", error))?;
        if let Some(error) = navigation.get("errorText") {
            // A blocked redirect invalidates the pinned document. A network
            // error can also commit Chrome's error page before this reply.
            if extracting
                && matches!(
                    error.as_str(),
                    Some("net::ERR_BLOCKED_BY_CLIENT" | "net::ERR_ABORTED")
                )
                && self
                    .cdp
                    .extraction
                    .as_ref()
                    .is_some_and(|doc| doc.invalidated)
            {
                return Err(failure("document_changed"));
            }
            return Err(initial_navigation_error(error));
        }
        if extracting {
            self.cdp.bind_extraction_navigation(&navigation)?;
            self.ready_for_extraction(guard)?;
        } else if !owned || !self.cdp.track_announcements {
            // Other callers can use the page directly. Simple tasks instead
            // start with a guarded snapshot, whose fresh network wait services
            // paused requests while the parser runs. That snapshot still checks
            // readiness, styles, URL and loader before a decision.
            self.ready_with_guard(guard).map_err(|error| {
                at_browser_stage("first_observation", "document_not_ready", error)
            })?;
        }
        guard()
    }

    fn extraction_error(
        error: Box<dyn std::error::Error + Send + Sync>,
    ) -> Box<dyn std::error::Error + Send + Sync> {
        if let Some(cleanup) = error.downcast_ref::<OwnedChromeCleanupFailure>() {
            let BrowserDiagnostic { stage, code } = cleanup.cleanup.diagnostic();
            return diagnosed_error(stage, code, failure("cleanup_unknown"));
        }
        // Retain only fixed diagnostics. Chrome's original error may contain a
        // private URL, a filesystem path or protocol data.
        let diagnostic = error.downcast_ref::<DiagnosedBrowserError>();
        let reason = match error.to_string().as_str() {
            "cancelled" => "cancelled",
            "budget_limit" | "extract_capture_limit" | "CDP run deadline exceeded" => {
                "budget_limit"
            }
            "cleanup_unknown" => "cleanup_unknown",
            "invalid_request" => "invalid_request",
            "privacy_blocked" => "privacy_blocked",
            "storage_limit" => "storage_limit",
            "devtools_port_unreadable" => "devtools_port_unreadable",
            "devtools_port_malformed" => "devtools_port_malformed",
            "endpoint_rejected" => "endpoint_rejected",
            _ if error.is::<CdpProbeTimeout>()
                || diagnostic.is_some_and(|d| d.cause.is::<CdpProbeTimeout>()) =>
            {
                "budget_limit"
            }
            _ => match diagnostic.map(|d| d.diagnostic.stage) {
                Some("initial_navigation") => "initial navigation failed",
                Some("chrome_launch" | "cdp_ready") => "browser startup failed",
                _ => "document_changed",
            },
        };
        match diagnostic {
            Some(d) => diagnosed_error(d.diagnostic.stage, d.diagnostic.code, failure(reason)),
            None => failure(reason),
        }
    }

    fn ready_for_extraction(&mut self, guard: &dyn Fn() -> BrowserResult<()>) -> BrowserResult<()> {
        loop {
            guard()?;
            self.cdp.extraction_generation()?;
            let reply = self.cdp.call_until("Runtime.evaluate", json!({
                "expression":"document.readyState !== 'loading' && location.href !== 'about:blank'",
                "returnByValue":true
            }), Some(&self.session), self.cdp.deadline, guard).map_err(Self::extraction_error)?;
            self.cdp.extraction_generation()?;
            if reply["result"]["value"] == true {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn extraction_frame(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<(String, String)> {
        guard()?;
        self.cdp.extraction_generation()?;
        let tree = self
            .cdp
            .call_until(
                "Page.getFrameTree",
                json!({}),
                Some(&self.session),
                self.cdp.deadline,
                guard,
            )
            .map_err(Self::extraction_error)?;
        let frame = &tree["frameTree"]["frame"];
        let document = self
            .cdp
            .extraction
            .as_ref()
            .ok_or_else(|| failure("document_changed"))?;
        let (initial_frame, initial_loader) = document
            .navigation
            .as_ref()
            .ok_or_else(|| failure("document_changed"))?;
        if Cdp::frame_document_url(frame).as_deref() != Some(document.expected_url.as_str())
            || frame["id"].as_str() != Some(initial_frame.as_str())
            || frame["loaderId"].as_str() != Some(initial_loader.as_str())
        {
            return Err(failure("document_changed"));
        }
        let id = frame["id"]
            .as_str()
            .ok_or_else(|| failure("document_changed"))?
            .to_owned();
        let loader = frame["loaderId"]
            .as_str()
            .ok_or_else(|| failure("document_changed"))?
            .to_owned();
        self.cdp.extraction_generation()?;
        Ok((id, loader))
    }

    pub(crate) fn capture_extraction(
        &mut self,
        mode: &str,
        checks: &[Value],
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<(Value, bool)> {
        guard()?;
        self.cdp
            .settle_extraction(guard)
            .map_err(Self::extraction_error)?;
        self.ready_for_extraction(guard)?;
        self.enter_world_with_guard(Some(guard))
            .map_err(Self::extraction_error)?;
        let (frame, loader) = self.extraction_frame(guard)?;
        let generation = self.cdp.extraction_generation()?;
        let expression = extraction_expression(mode, checks)?;
        let capture = self
            .eval_until(&expression, self.cdp.deadline, guard)
            .map_err(Self::extraction_error)?;
        if let Some(error) = capture["error"].as_str() {
            return Err(failure(error));
        }
        let expected = &self
            .cdp
            .extraction
            .as_ref()
            .ok_or_else(|| failure("document_changed"))?
            .expected_url;
        if capture["sameDocument"] != true
            || capture["url"].as_str() != Some(expected.as_str())
            || capture["data"]["url"].as_str() != Some(expected.as_str())
            || generation != self.cdp.extraction_generation()?
        {
            return Err(failure("document_changed"));
        }
        self.observed_url = expected.clone();
        self.extraction_capture = Some(ExtractionCapture {
            frame,
            loader,
            generation,
            context: self.world.ok_or_else(|| failure("document_changed"))?,
        });
        let verified = !checks.is_empty() && self.public_checks_pass(&capture["checks"], checks)?;
        self.check_extraction_document(guard)?;
        Ok((capture["data"].clone(), verified))
    }

    pub(crate) fn check_extraction_document(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        guard()?;
        let (frame, loader) = self.extraction_frame(guard)?;
        let captured = self
            .extraction_capture
            .as_ref()
            .ok_or_else(|| failure("document_changed"))?;
        if frame != captured.frame
            || loader != captured.loader
            || self.world != Some(captured.context)
            || self.cdp.extraction_generation()? != captured.generation
        {
            return Err(failure("document_changed"));
        }
        let reply = self.eval_until("({sameDocument:globalThis.__decisionExtractionDocument===document,url:location.href})",
            self.cdp.deadline, guard).map_err(Self::extraction_error)?;
        let captured = self.extraction_capture.as_ref().unwrap();
        if reply["sameDocument"] != true
            || reply["url"].as_str() != Some(self.observed_url.as_str())
            || self.cdp.extraction_generation()? != captured.generation
        {
            return Err(failure("document_changed"));
        }
        guard()
    }

    pub fn phase_timings(&self) -> MatrixPhaseTimings {
        self.timings
    }

    pub(crate) fn input_started(&self) -> bool {
        self.input_started
    }

    pub(crate) fn input_phase(&self) -> &'static str {
        self.input_phase
    }

    pub(crate) fn recovery_evidence(&self) -> RecoveryEvidence {
        let mut evidence = RecoveryEvidence {
            input_phase: self.input_phase,
            input_completion: if self.input_phase == "completed" {
                "acknowledged"
            } else if !self.input_started {
                "not_dispatched"
            } else {
                "unknown"
            },
            released_controls: if self.input_phase == "completed" && !self.input_controls_used {
                "not_used"
            } else if self.input_release_acknowledged {
                "acknowledged"
            } else {
                "unknown"
            },
            origin_guard: if self
                .cdp
                .origin_filter
                .as_ref()
                .is_some_and(|(session, origin)| session == &self.session && origin == &self.origin)
            {
                "configured"
            } else {
                "unknown"
            },
            ..RecoveryEvidence::default()
        };
        if let Some(basis) = self.reconciled_route {
            evidence.cdp = "responsive_at_reconciliation";
            evidence.origin_guard = "verified_at_reconciliation";
            evidence.effect_correlation = "exact_native_route";
            evidence.route_basis = basis;
        }
        evidence
    }

    fn route_settlement_failure(
        &self,
        error: &(dyn Error + 'static),
    ) -> Option<RouteSettlementFailure> {
        if !self.completed_route || self.input_phase != "completed" {
            return None;
        }
        let settlement = browser_diagnostics(error)
            .into_iter()
            .find(|entry| entry.stage == "action_settlement")?;
        let mut cause = Some(error);
        while let Some(error) = cause {
            if settlement.code == "network_settlement_timeout"
                && error.is::<NetworkSettlementTimeout>()
            {
                return Some(RouteSettlementFailure::PendingDocument);
            }
            if settlement.code == "network_guard_failed"
                && error
                    .downcast_ref::<NetworkGuardCommandError>()
                    .is_some_and(|error| {
                        error.command == "Fetch.continueRequest"
                            && error.code == "invalid_interception_id"
                            && error.request.phase == "response_aborted"
                    })
                && self
                    .cdp
                    .route_navigation
                    .as_ref()
                    .is_some_and(|route| route.expired_aborted_document())
            {
                return Some(RouteSettlementFailure::AbortedInterception);
            }
            cause = error.source();
        }
        None
    }

    pub(crate) fn can_reconcile_completed_route(&self, error: &(dyn Error + 'static)) -> bool {
        self.route_settlement_failure(error).is_some()
    }

    pub(crate) fn reconcile_completed_route(
        &mut self,
        error: &(dyn Error + 'static),
        expected: &str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<RouteReconciliation> {
        macro_rules! prerequisite {
            ($condition:expr, $name:ident) => {
                if !($condition) {
                    return Ok(RouteReconciliation::Unconfirmed(
                        RouteReconciliationPrerequisite::$name,
                    ));
                }
            };
        }
        let result = (|| {
            let settlement_failure = self.route_settlement_failure(error);
            self.completed_route = false;
            let Some(settlement_failure) = settlement_failure else {
                return Ok(RouteReconciliation::Unconfirmed(
                    RouteReconciliationPrerequisite::SettlementWitness,
                ));
            };
            let needs_replacement =
                settlement_failure == RouteSettlementFailure::AbortedInterception;
            guard()?;
            let guarded = self
                .cdp
                .origin_filter
                .as_ref()
                .is_some_and(|(session, origin)| {
                    session == &self.session && origin == &self.origin
                });
            prerequisite!(guarded, OriginGuard);
            let Some(route) = self.cdp.route_navigation.as_ref() else {
                return Ok(RouteReconciliation::Unconfirmed(
                    RouteReconciliationPrerequisite::RouteWitness,
                ));
            };
            prerequisite!(!route.invalidated, RouteValid);
            prerequisite!(route.anchor_requested, AnchorRequest);
            prerequisite!(route.expected == expected, ExpectedRoute);
            prerequisite!(route.expected != self.observed_url, DifferentSourceRoute);
            prerequisite!(route.network_id.is_some(), NetworkCorrelation);
            if !needs_replacement {
                prerequisite!(route.native_default_click, NativeDefaultClick);
                prerequisite!(
                    route
                        .network_id
                        .as_ref()
                        .is_some_and(|id| self.cdp.pending_network.contains_key(id)),
                    PendingRouteRequest
                );
                prerequisite!(self.cdp.has_only_pending_route(expected), OnlyPendingRoute);
            }
            let deadline = self
                .cdp
                .deadline
                .min(Instant::now() + ROUTE_RECONCILIATION_TIMEOUT);
            loop {
                self.cdp.settle_network_until(deadline, guard)?;
                let route = self
                    .cdp
                    .route_navigation
                    .as_ref()
                    .ok_or_else(|| failure("route witness missing"))?;
                prerequisite!(!route.invalidated, RouteValid);
                if !needs_replacement || route.replacement_committed() {
                    break;
                }
            }
            loop {
                let tree = self.cdp.call_route_probe(
                    "Page.getFrameTree",
                    json!({}),
                    &self.session,
                    deadline,
                    guard,
                )?;
                let frame = tree
                    .pointer("/frameTree/frame")
                    .ok_or_else(|| failure("main frame missing"))?;
                let observed = self.cdp.call_route_probe(
                    "Runtime.evaluate",
                    json!({
                        "expression": "({url:location.href,ready:document.readyState})",
                        "returnByValue": true,
                    }),
                    &self.session,
                    deadline,
                    guard,
                )?;
                let observed = Self::eval_result(observed)?;
                guard()?;
                let Some(route) = self.cdp.route_navigation.as_ref() else {
                    return Ok(RouteReconciliation::Unconfirmed(
                        RouteReconciliationPrerequisite::RouteWitness,
                    ));
                };
                prerequisite!(!route.invalidated, RouteValid);
                prerequisite!(route.native_default_click, NativeDefaultClick);
                prerequisite!(route.committed_loader.is_some(), CommittedLoader);
                prerequisite!(frame["id"] == route.frame, MainFrame);
                prerequisite!(
                    frame["loaderId"].as_str() == route.committed_loader.as_deref(),
                    FrameLoader
                );
                prerequisite!(
                    Cdp::frame_document_url(frame).as_deref() == Some(expected),
                    FrameRoute
                );
                prerequisite!(frame.get("unreachableUrl").is_none(), ReachableFrame);
                if needs_replacement {
                    prerequisite!(route.replacement_committed(), ReplacementCommit);
                } else {
                    prerequisite!(!route.document_aborted(), OriginalDocumentNotAborted);
                }
                prerequisite!(observed["url"] == expected, RendererRoute);
                let ready = observed["ready"].as_str();
                let can_wait = needs_replacement && ready == Some("loading");
                prerequisite!(
                    can_wait || matches!(ready, Some("interactive" | "complete")),
                    RendererReady
                );
                prerequisite!(self.cdp.pending_network.is_empty(), NetworkSettled);
                prerequisite!(self.cdp.filter_commands.is_empty(), GuardCommandsSettled);
                prerequisite!(
                    self.cdp.document_responses.is_empty(),
                    DocumentResponsesSettled
                );
                if can_wait {
                    // The guarded replacement can commit before its parser finishes.
                    prerequisite!(
                        deadline.saturating_duration_since(Instant::now()) > STATE_POLL,
                        RendererReady
                    );
                    thread::sleep(STATE_POLL);
                    guard()?;
                    prerequisite!(Instant::now() < deadline, RendererReady);
                    continue;
                }
                self.reconciled_route = Some(if needs_replacement {
                    "aborted_document_replacement"
                } else {
                    "pending_document_commit"
                });
                return Ok(RouteReconciliation::Confirmed);
            }
        })();
        result.map_err(|error| {
            at_browser_stage(
                "action_reconciliation",
                "route_reconciliation_failed",
                error,
            )
        })
    }

    pub(crate) fn background_focus_emulation_unavailable(&self) -> bool {
        self.background_focus_emulation_unavailable
    }

    fn ready(&mut self) -> BrowserResult<()> {
        self.ready_with_guard(&|| Ok(()))
    }

    fn ready_with_guard(&mut self, guard: &dyn Fn() -> BrowserResult<()>) -> BrowserResult<()> {
        loop {
            guard()?;
            let state = if self.task_scope {
                "document.readyState !== 'loading' && location.href !== 'about:blank'"
            } else {
                "document.readyState === 'complete' && location.href !== 'about:blank'"
            };
            let observed = self.cdp.call_with_guard(
                "Runtime.evaluate",
                json!({"expression":state,"returnByValue":true}),
                Some(&self.session),
                Some(guard),
            )?;
            if Self::eval_result(observed)? == true {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn enter_world(&mut self) -> BrowserResult<()> {
        self.enter_world_with_guard(None)
    }

    fn enter_world_with_guard(
        &mut self,
        guard: Option<&dyn Fn() -> BrowserResult<()>>,
    ) -> BrowserResult<()> {
        let tree =
            self.cdp
                .call_with_guard("Page.getFrameTree", json!({}), Some(&self.session), guard)?;
        let frame = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("main frame missing"))?;
        let created = self.cdp.call_with_guard(
            "Page.createIsolatedWorld",
            json!({"frameId":frame,"worldName":"decision-browser-matrix"}),
            Some(&self.session),
            guard,
        )?;
        self.world = created["executionContextId"].as_i64();
        self.world_loader = tree
            .pointer("/frameTree/frame/loaderId")
            .and_then(Value::as_str)
            .filter(|loader| !loader.is_empty())
            .map(str::to_owned);
        if self.world.is_none() {
            return Err(failure("isolated world missing"));
        }
        Ok(())
    }

    fn eval(&mut self, expression: &str) -> BrowserResult<Value> {
        let result = self.cdp.call(
            "Runtime.evaluate",
            self.eval_params(expression)?,
            Some(&self.session),
        )?;
        Self::eval_result(result)
    }

    fn eval_params(&self, expression: &str) -> BrowserResult<Value> {
        let context = self
            .world
            .ok_or_else(|| failure("snapshot required before action"))?;
        Ok(json!({"expression":expression,"contextId":context,"returnByValue":true}))
    }

    fn eval_result(result: Value) -> BrowserResult<Value> {
        if result.get("exceptionDetails").is_some() {
            return Err(failure("matrix evaluation failed"));
        }
        result
            .pointer("/result/value")
            .cloned()
            .ok_or_else(|| failure("matrix evaluation returned no value"))
    }

    fn eval_until(
        &mut self,
        expression: &str,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        let result = self.cdp.call_until(
            "Runtime.evaluate",
            self.eval_params(expression)?,
            Some(&self.session),
            deadline,
            guard,
        )?;
        Self::eval_result(result)
    }

    fn eval_ui_probe(
        &mut self,
        expression: &str,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        let params = self.eval_params(expression)?;
        let result = self
            .cdp
            .call_ui_probe(params, &self.session, deadline, guard)?;
        Self::eval_result(result)
    }

    fn prepare_ui_probe(
        &mut self,
        operation: &str,
        target: &str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<UiProbe>> {
        if operation == "wait" || self.world.is_none() {
            return Ok(None);
        }
        let element = self.element_expression(target)?;
        let operation = serde_json::to_string(operation)?;
        let url = serde_json::to_string(&self.observed_url)?;
        let deadline = Instant::now() + ORDINARY_SETTLE;
        match self.eval_ui_probe(
            &format!("{UI_SETTLEMENT}({element},{operation},{url})"),
            deadline,
            guard,
        ) {
            Ok(value) => match value.as_str() {
                Some("ordinary") => Ok(Some(UiProbe::Ordinary)),
                Some("combobox") => Ok(Some(UiProbe::Combobox)),
                Some("document_changed") => Err(failure("document changed before input")),
                _ => Err(failure("invalid UI probe")),
            },
            Err(error) if error.downcast_ref::<CdpProbeTimeout>().is_some() => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn wait_for_ui(
        &mut self,
        probe: UiProbe,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<UiSettlement> {
        let window = match probe {
            UiProbe::Ordinary => ORDINARY_SETTLE,
            UiProbe::Combobox => COMBOBOX_SETTLE,
        };
        let deadline = self.cdp.deadline.min(Instant::now() + window);
        loop {
            guard()?;
            if deadline.saturating_duration_since(Instant::now()) < STATE_POLL {
                return Ok(UiSettlement::WindowElapsed);
            }
            match self.eval_ui_probe(
                "globalThis.__matrixSettle?.poll() ?? 'document_changed'",
                deadline,
                guard,
            ) {
                Ok(value) => match value.as_str() {
                    Some("ready") => return Ok(UiSettlement::Ready),
                    Some("document_changed") => return Ok(UiSettlement::DocumentChanged),
                    Some("pending") => {}
                    _ => return Err(failure("invalid UI probe state")),
                },
                Err(error) if error.downcast_ref::<CdpProbeTimeout>().is_some() => {
                    guard()?;
                    return Ok(UiSettlement::WindowElapsed);
                }
                Err(error)
                    if error
                        .downcast_ref::<CdpProtocolError>()
                        .is_some_and(|error| {
                            error.code == Some(-32000)
                                && matches!(
                                    error.detail["message"].as_str(),
                                    Some(
                                        "Cannot find context with specified id"
                                            | "Execution context was destroyed."
                                    )
                                )
                        }) =>
                {
                    return Ok(UiSettlement::DocumentChanged);
                }
                Err(error) => return Err(error),
            }
            thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(STATE_POLL),
            );
        }
    }

    pub(crate) fn track_navigation_announcements(&mut self) {
        self.cdp.track_announcements = true;
    }

    // The browser pauses requests until we reply on its CDP session. Keep
    // that single owner responsive while waiting for the provider or a timer.
    pub(crate) fn service_during_decision(
        &mut self,
        done: &dyn Fn() -> bool,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        debug_assert!(self.cdp.track_announcements);
        self.cdp
            .wait_for_network(self.cdp.deadline, guard, NetworkWait::ServeUntil(done))
            .map_err(|error| {
                at_browser_stage(self.observation_stage(), "network_settlement_failed", error)
            })
    }

    pub(crate) fn finish_document_wait(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        if let Some(until) = self.cdp.confirm_snapshot_after.take()
            && Instant::now() < until
        {
            self.service_during_decision(&|| Instant::now() >= until, guard)?;
        }
        Ok(())
    }

    // HTML parsing can finish before a timer updates the destination. Do
    // not act on an early decision until the original interval has elapsed.
    // Inspect without replacing the original target resolver or node IDs.
    pub(crate) fn confirm_document_snapshot(
        &mut self,
        snapshot: &Value,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        if self.cdp.confirm_snapshot_after.is_none() {
            return Ok(true);
        }
        self.finish_document_wait(guard)?;
        self.revalidate_navigation_guarded(guard)?;
        let revision = self.cdp.navigation_activity;
        let goal = serde_json::to_string(&self.navigation_goal)?;
        let current = self.eval_until(
            &format!("{OBSERVE}({goal}, true)"),
            self.cdp.deadline,
            guard,
        )?;
        self.revalidate_navigation_guarded(guard)?;
        Ok(self.cdp.navigation_activity == revision && &current == snapshot)
    }

    pub(crate) fn native_navigation(&self) -> bool {
        self.cdp
            .route_navigation
            .as_ref()
            .is_some_and(super::RouteNavigation::native_navigation)
    }

    pub(crate) fn saw_same_document_destination(&self) -> bool {
        self.cdp
            .route_navigation
            .as_ref()
            .is_some_and(|route| route.scripted_route != super::ScriptedRoute::Unseen)
    }

    fn same_document_destination(&self) -> bool {
        self.cdp
            .route_navigation
            .as_ref()
            .is_some_and(|route| route.scripted_route.is_current())
    }

    pub(crate) fn navigation_committed(&self) -> bool {
        self.cdp
            .route_navigation
            .as_ref()
            .is_some_and(super::RouteNavigation::left_source_document)
    }

    // A script can acknowledge an input and finish its fetch before pushState.
    // Poll only the main frame. A change still needs a fresh snapshot and checks.
    pub(crate) fn wait_for_route_change(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let deadline = self.cdp.deadline.min(Instant::now() + ROUTE_CHANGE_TIMEOUT);
        (|| {
            loop {
                guard()?;
                if Instant::now() >= deadline {
                    return Err(failure("route unchanged after click"));
                }
                let tree = self.cdp.call_route_probe(
                    "Page.getFrameTree",
                    json!({}),
                    &self.session,
                    deadline,
                    guard,
                )?;
                let url = tree
                    .pointer("/frameTree/frame")
                    .and_then(Cdp::frame_document_url)
                    .ok_or_else(|| failure("main frame URL missing"))?;
                if url != self.observed_url {
                    return guard();
                }
                thread::sleep(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(ORDINARY_SETTLE),
                );
            }
        })()
        .map_err(|error| at_browser_stage("action_observation", "route_unconfirmed", error))
    }

    #[cfg(test)]
    fn set_navigation_goal(&mut self, goal: &str) {
        self.navigation_goal = goal.to_owned();
    }

    pub fn snapshot(&mut self) -> BrowserResult<Value> {
        self.snapshot_guarded(&|| Ok(()))
    }

    pub(crate) fn snapshot_guarded(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        self.snapshot_with_settlement(guard, false)
    }

    // The caller uses this once, immediately after a successful ordinary action
    // in the isolated navigation workflow. CDP still drains queued network work.
    pub(crate) fn snapshot_after_action_guarded(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        // A History API event alone does not establish a render wait. The
        // shared route deadline can cut that wait short. In that case, or
        // after a transient visit, keep the fresh quiet window.
        self.snapshot_with_settlement(guard, self.can_resume_navigation_settlement())
    }

    fn can_resume_navigation_settlement(&self) -> bool {
        self.task_scope
            && !self.navigation_goal.is_empty()
            && !self.observed_url.is_empty()
            && self.input_phase == "completed"
            && self.cdp.route_navigation.as_ref().is_none_or(|route| {
                matches!(
                    route.scripted_route,
                    super::ScriptedRoute::Unseen | super::ScriptedRoute::RenderWindowElapsed
                )
            })
    }

    fn snapshot_with_settlement(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
        resume: bool,
    ) -> BrowserResult<Value> {
        let stage = self.observation_stage();
        if let Some(window) = self.input_window.take() {
            let result = self.input_snapshot(window, guard);
            self.cdp.action_reads = None;
            return result.map_err(|error| at_browser_stage(stage, "snapshot_failed", error));
        }
        (|| {
            if resume {
                let started = Instant::now();
                let result = self.cdp.resume_network_settlement(guard);
                self.timings.settle += started.elapsed();
                result?;
            } else {
                self.settle_network(Some(guard), None)?;
            }
            // The simple path has no predicates. Validate its snapshot under
            // the task guard before exposing it to the provider. A write that
            // raced the read can change the page without changing the URL.
            let mut retried = false;
            loop {
                let revision = self.cdp.navigation_activity;
                let started = Instant::now();
                let state = self.observe_with_guard(guard);
                self.timings.observe += started.elapsed();
                let state = state?;
                #[cfg(test)]
                if let Some(witness) = super::BATCH_WITNESS.get() {
                    witness(super::QualificationEvent::Snapshot);
                }
                if !self.cdp.track_announcements {
                    return Ok(state);
                }
                self.revalidate_navigation_guarded(guard)?;
                if revision == self.cdp.navigation_activity {
                    return Ok(state);
                }
                if retried {
                    return Err(failure("document changed during observation"));
                }
                retried = true;
            }
        })()
        .map_err(|error| at_browser_stage(stage, "snapshot_failed", error))
    }

    pub(crate) fn generated_fill_binding(snapshot: &Value, choice: &Value) -> GeneratedFill {
        GeneratedFill {
            text: snapshot["text"].as_str().unwrap_or_default().to_owned(),
            choice: choice.clone(),
        }
    }

    pub(crate) fn revalidate_generated_choice(
        &mut self,
        fill: &GeneratedFill,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let stage = self.observation_stage();
        self.generated_fill_matches(fill, false, guard)
            .map_err(|error| at_browser_stage(stage, "snapshot_failed", error))
    }

    fn generated_fill_matches(
        &mut self,
        fill: &GeneratedFill,
        focused: bool,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let deadline = self
            .cdp
            .deadline
            .min(Instant::now() + super::NETWORK_SETTLE_TIMEOUT);
        self.cdp
            .wait_for_network(deadline, guard, NetworkWait::Resume)?;
        // Check the frame before using a possibly destroyed execution context.
        if !self.navigation_frame_matches(deadline, guard)? {
            return Ok(false);
        }
        let goal = serde_json::to_string(&self.navigation_goal)?;
        let id = serde_json::to_string(&fill.choice["id"])?;
        let check = format!(
            r#"(() => {{
                const original = globalThis.__matrixTarget?.({id});
                if (!original || ({focused} && !globalThis.__matrixHasFocus(original))) return null;
                return {OBSERVE}({goal}, true);
            }})()"#
        );
        let current = match self.eval_until(&check, deadline, guard) {
            Err(error) if destroyed_context(error.as_ref()) => return Ok(false),
            result => result?,
        };
        Ok(current["url"] == self.observed_url
            && current["oversized"] == false
            && current["text"] == fill.text
            && current["choices"]
                .as_array()
                .is_some_and(|choices| choices.iter().any(|choice| fill.matches_choice(choice)))
            && self.navigation_frame_matches(deadline, guard)?
            && self.cdp.still_settled())
    }

    fn observation_stage(&self) -> &'static str {
        if self.observed_url.is_empty() {
            "first_observation"
        } else if self.input_started {
            "action_observation"
        } else {
            "observation"
        }
    }

    pub(crate) fn observation_context(&self) -> Option<(i64, &str)> {
        // Chrome may reuse numeric isolated-world IDs when the renderer changes.
        self.world.zip(self.world_loader.as_deref())
    }

    pub(crate) fn observed_initial_redirect(
        &mut self,
        source: &str,
        destination: &str,
        permitted: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let allowed = self.cdp.initial_route.redirect.as_ref().is_some_and(|hop| {
            hop.from == source
                && hop.to == destination
                && self.world_loader.as_ref() == Some(&hop.loader)
                && (permitted == Some(destination)
                    || super::permanent_slash_removal(source, destination, hop.status))
        });
        // The frame can reload between reading its loader and creating the
        // snapshot world. Bind the approved hop to the live document too.
        let deadline = self.cdp.deadline.min(Instant::now() + COMMAND_TIMEOUT);
        Ok(allowed && self.navigation_frame_matches(deadline, guard)?)
    }

    #[cfg(test)]
    pub(crate) fn capture_action_approval(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<ActionApproval>> {
        self.capture_action_approval_with_precondition(operation, target, value, None, guard)
    }

    pub(crate) fn capture_action_approval_with_precondition(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        precondition: Option<&ActionPrecondition>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<ActionApproval>> {
        self.action_approval = None;
        guard()?;
        if matches!(operation, "wait" | "scroll") {
            return Ok(None);
        }
        let choice = self
            .observed_choices
            .iter()
            .find(|choice| choice["id"] == target)
            .cloned()
            .ok_or_else(|| failure("target was not offered in the snapshot"))?;
        let (context, loader) = self
            .observation_context()
            .map(|(context, loader)| (context, loader.to_owned()))
            .ok_or_else(|| failure("document changed before input"))?;
        let (frame, live_loader) = self.main_frame_identity(guard)?;
        if loader != live_loader {
            return Err(failure("document changed before input"));
        }
        let backend_node = self.target_backend_node(target, guard)?;
        // Keep the original target resolver through the approval refresh. Its
        // descriptors retain each supporting control's document and lineage.
        let targets_token = if matches!(
            precondition.and_then(ActionPrecondition::inner),
            Some(ActionPrecondition::Controls(_))
        ) {
            let token = APPROVAL_TARGET_TOKEN
                .fetch_add(1, Ordering::Relaxed)
                .to_string();
            self.eval_until(
                &format!(
                    "(globalThis.__matrixApprovalTargets = {{token:{}, target:globalThis.__matrixTarget}}, true)",
                    serde_json::to_string(&token)?
                ),
                self.cdp.deadline,
                guard,
            )?;
            Some(token)
        } else {
            None
        };
        Ok(Some(ActionApproval {
            frame,
            loader,
            context,
            backend_node,
            url: self.observed_url.clone(),
            operation: operation.to_owned(),
            target: target.to_owned(),
            value: value.map(str::to_owned),
            choice,
            targets_token,
        }))
    }

    pub(crate) fn revalidate_action_approval(
        &mut self,
        approval: &ActionApproval,
        precondition: Option<&ActionPrecondition>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.action_approval = None;
        (|| {
            guard()?;
            if let Some(ActionPrecondition::GeneratedFill(fill)) = precondition {
                if !self.generated_fill_matches(fill, false, guard)? {
                    return Err(failure("target semantics changed after snapshot"));
                }
            } else {
                self.settle_network(Some(guard), None)?;
                let started = Instant::now();
                let observed = self.observe_with_guard(guard);
                self.timings.observe += started.elapsed();
                observed?;
            }
            self.validate_action_identity(approval, guard)?;
            self.action_approval = Some(approval.clone());
            Ok(())
        })()
        .map_err(|error| at_browser_stage("action_approval", "approval_target_changed", error))
    }

    fn main_frame_identity(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<(String, String)> {
        let tree = self.cdp.call_with_guard(
            "Page.getFrameTree",
            json!({}),
            Some(&self.session),
            Some(guard),
        )?;
        let frame = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("main frame missing"))?;
        let loader = tree
            .pointer("/frameTree/frame/loaderId")
            .and_then(Value::as_str)
            .filter(|loader| !loader.is_empty())
            .ok_or_else(|| failure("document changed before input"))?;
        Ok((frame.to_owned(), loader.to_owned()))
    }

    fn target_backend_node(
        &mut self,
        target: &str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<u64> {
        let context = self.world.ok_or_else(|| failure("snapshot required"))?;
        let evaluated = self.cdp.call_with_guard(
            "Runtime.evaluate",
            json!({"expression":self.element_expression(target)?,"contextId":context}),
            Some(&self.session),
            Some(guard),
        )?;
        let object = evaluated
            .pointer("/result/objectId")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("target became stale, obscured or offscreen"))?;
        let node = self.cdp.call_with_guard(
            "DOM.describeNode",
            json!({"objectId":object}),
            Some(&self.session),
            Some(guard),
        );
        let released = self.cdp.call_with_guard(
            "Runtime.releaseObject",
            json!({"objectId":object}),
            Some(&self.session),
            Some(guard),
        );
        let node = node?;
        released?;
        node.pointer("/node/backendNodeId")
            .and_then(Value::as_u64)
            .ok_or_else(|| failure("focus node missing"))
    }

    fn validate_action_identity(
        &mut self,
        approval: &ActionApproval,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        guard()?;
        let (frame, loader) = self.main_frame_identity(guard)?;
        if frame != approval.frame
            || loader != approval.loader
            || self.observation_context() != Some((approval.context, approval.loader.as_str()))
            || self.observed_url != approval.url
            || self.eval_until("location.href", self.cdp.deadline, guard)? != approval.url
        {
            return Err(failure("document changed before input"));
        }
        let choice = self
            .observed_choices
            .iter()
            .find(|choice| choice["id"] == approval.target);
        if choice != Some(&approval.choice)
            || self.target_backend_node(&approval.target, guard)? != approval.backend_node
        {
            return Err(failure("target semantics changed after snapshot"));
        }
        let element = self.element_expression(&approval.target)?;
        let geometry = self.eval_until(
            &self.geometry_expression(&element)?,
            self.cdp.deadline,
            guard,
        )?;
        if !Self::choice_matches_geometry(&approval.choice, &geometry) {
            return Err(failure("target semantics changed after snapshot"));
        }
        guard()
    }

    fn choice_matches_geometry(choice: &Value, geometry: &Value) -> bool {
        !geometry.is_null()
            && choice["label"] == geometry["label"]
            && choice["tag"] == geometry["tag"]
            && choice["inputType"] == geometry["type"]
            && choice["role"] == geometry["role"]
            && choice["editable"] == geometry["editable"]
            && choice["effect"] == geometry["effect"]
            && choice
                .get("current")
                .is_none_or(|current| current == &geometry["current"])
    }

    fn settle_network(
        &mut self,
        guard: Option<&dyn Fn() -> BrowserResult<()>>,
        link: Option<super::LinkWait<'_>>,
    ) -> BrowserResult<()> {
        let started = Instant::now();
        let result = match guard {
            Some(guard) => self.cdp.settle_network_for_route(link, guard),
            None => self.cdp.settle_network(),
        };
        self.timings.settle += started.elapsed();
        result
    }

    // An input snapshot reads the page twice, with a document check between
    // reads. Reuse the script for both live scans. A new
    // isolated world can lack the resolver. Only that miss permits fallback.
    fn eval_observation(
        &mut self,
        arguments: &str,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        if self.cdp.action_reads.is_some() {
            let state =
                self.eval_until(&format!("{RETAINED_OBSERVE}({arguments})"), deadline, guard)?;
            if !state.is_null() {
                return Ok(state);
            }
        }
        self.eval_until(&format!("{OBSERVE}({arguments})"), deadline, guard)
    }

    fn observe_with_guard(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Value> {
        self.ready_with_guard(guard)?;
        let previous_loader = self.world_loader.clone();
        self.enter_world_with_guard(Some(guard))?;
        if !self.navigation_goal.is_empty() && self.world_loader != previous_loader {
            // A parsed document can still be an unstyled stack of desktop and
            // mobile menus. Only consider applicable sheets while loading.
            let until = Instant::now() + Duration::from_secs(2);
            let pending = r#"document.readyState === 'interactive'
                && Array.prototype.some.call(document.querySelectorAll('link[rel~="stylesheet"]'),
                    link => !link.sheet && !link.disabled && (!link.media || matchMedia(link.media).matches))"#;
            while Instant::now() < until
                && self.eval_until(pending, self.cdp.deadline, guard)? == true
            {
                thread::sleep(Duration::from_millis(40));
            }
        }
        let goal = serde_json::to_string(&self.navigation_goal)?;
        let state = if self.strict_forms {
            let expression = format!(
                "((observe, goal, guards) => {}(observe(goal, false, guards), {{...guards, inspect: () => observe(goal, true)}}))({OBSERVE}, {goal}, {{}})",
                guarded_forms::CAPTURE_FORMS
            );
            let mut state = self.eval_until(&expression, self.cdp.deadline, guard)?;
            self.submit_targets = serde_json::from_value(
                state
                    .as_object_mut()
                    .and_then(|map| map.remove("submitTargets"))
                    .ok_or_else(|| failure("snapshot choices missing"))?,
            )?;
            self.enter_targets = serde_json::from_value(
                state
                    .as_object_mut()
                    .and_then(|map| map.remove("enterTargets"))
                    .ok_or_else(|| failure("snapshot choices missing"))?,
            )?;
            state
        } else {
            self.eval_observation(&goal, self.cdp.deadline, guard)?
        };
        let url = string_field(&state, "url")?;
        self.check_url(&url)?;
        self.observed_url = url;
        self.observed_choices = state["choices"]
            .as_array()
            .ok_or_else(|| failure("snapshot choices missing"))?
            .clone();
        Ok(state)
    }

    fn check_url(&self, url: &str) -> BrowserResult<()> {
        let parsed = reqwest::Url::parse(url)?;
        if parsed.origin().ascii_serialization() != self.origin {
            return Err(failure("navigation escaped matrix origin"));
        }
        if !self.task_scope
            && self.origin == "https://about.google"
            && ![
                crate::matrix_fixtures::PUBLIC_START_URL,
                crate::matrix_fixtures::PUBLIC_DESTINATION_URL,
            ]
            .contains(&url)
        {
            return Err(failure("public navigation escaped Products scope"));
        }
        Ok(())
    }

    fn element_expression(&self, target: &str) -> BrowserResult<String> {
        Ok(format!(
            "globalThis.__matrixTarget({})",
            serde_json::to_string(target)?
        ))
    }

    fn geometry_expression(&self, element: &str) -> BrowserResult<String> {
        let expected_url = serde_json::to_string(&self.observed_url)?;
        Ok(format!(
            "(location.href === {expected_url} ? globalThis.__matrixControlGeometry({element}) : null)"
        ))
    }

    fn form_precondition_expression(
        &self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        precondition: &FormActionPrecondition,
    ) -> BrowserResult<String> {
        let select = self
            .observed_choices
            .iter()
            .find(|choice| choice["id"] == precondition.select_target)
            .ok_or_else(|| failure("target semantics changed after snapshot"))?;
        let checkbox = self
            .observed_choices
            .iter()
            .find(|choice| choice["id"] == precondition.checkbox_target)
            .ok_or_else(|| failure("target semantics changed after snapshot"))?;
        let selecting = operation == "select";
        if !matches!(operation, "select" | "submit" | "enter")
            || selecting
                && (target != precondition.select_target
                    || value != Some(precondition.expected_value.as_str()))
            || select["tag"] != "SELECT"
            || select["multiple"] == true
            || select["options"] != precondition.options
            || !select["formOwner"].is_u64()
            || select["formOwner"] != checkbox["formOwner"]
            || select["nativeFormId"] != precondition.native_form_id
            || checkbox["nativeFormId"] != precondition.native_form_id
            || checkbox["tag"] != "INPUT"
            || checkbox["inputType"] != "checkbox"
            || !unique_enabled_option(select, &precondition.expected_value)
        {
            return Err(failure("target semantics changed after snapshot"));
        }
        let select_target = serde_json::to_string(&precondition.select_target)?;
        let checkbox_target = serde_json::to_string(&precondition.checkbox_target)?;
        let action_target = serde_json::to_string(target)?;
        let options = serde_json::to_string(&precondition.options)?;
        let expected = serde_json::to_string(&precondition.expected_value)?;
        let current = serde_json::to_string(&select["current"])?;
        let url = serde_json::to_string(&self.observed_url)?;
        Ok(format!(
            r#"(() => {{
                if (location.href !== {url}) return false;
                const select = globalThis.__matrixTarget({select_target});
                const checkbox = globalThis.__matrixTarget({checkbox_target});
                const action = globalThis.__matrixTarget({action_target});
                if (!(select instanceof HTMLSelectElement) || select.multiple
                    || !(checkbox instanceof HTMLInputElement) || checkbox.type !== 'checkbox'
                    || !action || !(select.form instanceof HTMLFormElement)
                    || checkbox.form !== select.form || action.form !== select.form
                    || !globalThis.__matrixControlGeometry(select)
                    || !globalThis.__matrixControlGeometry(checkbox)
                    || !globalThis.__matrixControlGeometry(action)) return false;
                const actualOptions = globalThis.__matrixSelectOptions(select);
                const expectedOptions = {options};
                if (!Array.isArray(actualOptions) || actualOptions.length !== expectedOptions.length
                    || actualOptions.some((option, index) => option.value !== expectedOptions[index].value
                        || option.label !== expectedOptions[index].label
                        || option.disabled !== expectedOptions[index].disabled)) return false;
                return {selecting} ? select.value === {current}
                    : select.value === {expected} && checkbox.checked;
            }})()"#
        ))
    }

    fn controls_precondition_expression(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        controls: &[Value],
        approval: Option<&ActionApproval>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<String> {
        let mut ids = std::collections::HashSet::new();
        let target_choice = controls.iter().find(|choice| choice["id"] == target);
        let supported_operation = match (operation, target_choice) {
            ("click", _) => value.is_none(),
            ("submit", Some(choice)) => {
                value.is_none()
                    && choice["operation"] == "click"
                    && matches!(choice["tag"].as_str(), Some("BUTTON" | "INPUT"))
                    && matches!(choice["inputType"].as_str(), Some("submit" | "image"))
                    && choice["effect"]["destination"].is_array()
            }
            ("select", Some(choice)) => {
                choice["tag"] == "SELECT"
                    && choice["operation"] == "select"
                    && choice["multiple"] != true
                    && value.is_some_and(|value| unique_enabled_option(choice, value))
            }
            _ => false,
        };
        if !supported_operation
            || controls.is_empty()
            || controls.len() > 4096
            || controls.iter().any(|choice| {
                choice["id"].as_str().is_none_or(|id| {
                    !ids.insert(id)
                        || !self
                            .observed_choices
                            .iter()
                            .any(|current| current == choice)
                })
            })
            || !ids.contains(target)
        {
            return Err(failure("target semantics changed after snapshot"));
        }
        let (_, loader) = self.main_frame_identity(guard)?;
        if self.world.is_none() || self.world_loader.as_deref() != Some(loader.as_str()) {
            return Err(failure("document changed before input"));
        }
        let url = serde_json::to_string(&self.observed_url)?;
        let controls = serde_json::to_string(controls)?;
        let approved_targets = match approval {
            Some(approval) => format!(
                "globalThis.__matrixApprovalTargets?.token === {} ? globalThis.__matrixApprovalTargets.target : null",
                serde_json::to_string(
                    approval
                        .targets_token
                        .as_deref()
                        .ok_or_else(|| failure("target semantics changed after snapshot"))?
                )?
            ),
            None => "globalThis.__matrixTarget".to_owned(),
        };
        Ok(format!(
            r#"(() => {{
                if (location.href !== {url}) return false;
                const originalTarget = {approved_targets};
                if (typeof originalTarget !== 'function') return false;
                const same = (expected, actual) => expected === actual || !!expected && !!actual
                    && typeof expected === 'object' && typeof actual === 'object'
                    && Array.isArray(expected) === Array.isArray(actual)
                    && Object.keys(expected).length === Object.keys(actual).length
                    && Object.keys(expected).every(key => Object.hasOwn(actual, key) && same(expected[key], actual[key]));
                return {controls}.every(choice => {{
                    const element = globalThis.__matrixTarget(choice.id);
                    if (!element || originalTarget(choice.id) !== element) return false;
                    const geometry = globalThis.__matrixControlGeometry(element);
                    if (!geometry || choice.label !== geometry.label || choice.tag !== geometry.tag
                        || choice.inputType !== geometry.type || choice.role !== geometry.role
                        || choice.editable !== geometry.editable
                        || !same(choice.effect, geometry.effect)
                        || Object.hasOwn(choice, 'current') && choice.current !== geometry.current) return false;
                    const nativeEditable = ((element.tagName === 'INPUT'
                        && !['button', 'submit', 'checkbox', 'radio', 'range', 'file'].includes(element.type))
                        || element.tagName === 'TEXTAREA') && !element.readOnly;
                    const operation = element.tagName === 'SELECT' ? 'select'
                        : nativeEditable || geometry.editable ? 'fill' : 'click';
                    if (choice.operation !== operation) return false;
                    if (choice.tag === 'SELECT') {{
                        const options = globalThis.__matrixSelectOptions(element);
                        if (Boolean(choice.multiple) !== element.multiple
                            || !same(choice.options, options)) return false;
                    }}
                    return true;
                }});
            }})()"#
        ))
    }

    fn check_action_precondition(
        &mut self,
        expression: Option<&str>,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        if let Some(expression) = expression
            && self.eval_until(expression, deadline, guard)? != true
        {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(())
    }

    fn install_native_submit_guard(
        &mut self,
        operation: &str,
        target: &str,
        expression: Option<&str>,
        precondition: Option<&ActionPrecondition>,
    ) -> BrowserResult<bool> {
        // Even type=button can become a native submitter inside a click handler.
        // A non-submit input never grants permission for that default action.
        let deny_submit = self.strict_forms && matches!(operation, "click" | "fill" | "select");
        let expression = match (deny_submit, operation, expression) {
            (true, _, _) => "true",
            (false, "submit" | "enter", Some(check)) => check,
            _ => return Ok(false),
        };
        let target = serde_json::to_string(target)?;
        let entering = operation == "enter";
        let strict = self.strict_forms;
        let mut deadline = self.cdp.deadline;
        if let Some(ActionPrecondition::StrictSubmission {
            expiry: Some(expiry),
            ..
        }) = precondition
        {
            deadline = deadline.min(*expiry);
        }
        // Sample renderer time before measuring the remaining permit. Neither
        // the return trip nor the installation command can extend the deadline.
        let renderer_now = if strict && !deny_submit {
            Some(
                self.eval("performance.now()")?
                    .as_f64()
                    .ok_or_else(|| failure("renderer clock unavailable"))?,
            )
        } else {
            None
        };
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        let expires = match renderer_now {
            Some(now) => (now + remaining as f64).to_string(),
            None => format!("performance.now() + {remaining}"),
        };
        let installed = self.eval(&format!(
            r#"(() => {{
                globalThis.__matrixNativeSubmitGuard?.stop();
                const action = globalThis.__matrixTarget({target});
                const owner = action?.form;
                if (!action || (!{deny_submit} && (!(owner instanceof HTMLFormElement) || !({expression})))) return false;
                const state = {{blocked:false, expired:false, seen:false}};
                const expected = {strict} && !{deny_submit} ? globalThis.__matrixSubmission.submitter : action;
                const root = {strict} ? action.getRootNode() : document;
                const expires = {expires};
                if ({strict} && !{deny_submit} && performance.now() >= expires) return false;
                const listener = event => {{
                    if (!(event instanceof SubmitEvent) || !event.isTrusted) return;
                    const relevant = {entering}
                        ? event.target === owner || event.target === action.form
                        : event.submitter === action;
                    if (!{strict} && !relevant) return;
                    let valid = false;
                    try {{
                        valid = !{deny_submit} && event.target === owner && !state.blocked && !state.expired
                            && (!{strict} || (!state.seen && event.submitter === expected))
                            && performance.now() < expires && ({expression});
                    }} catch (_) {{}}
                    state.seen = true;
                    if (!valid) {{
                        event.preventDefault();
                        state.blocked = true;
                    }}
                }};
                const timer = setTimeout(() => {{ state.expired = true; }}, {remaining});
                state.stop = () => {{
                    document.removeEventListener('submit', listener, true);
                    if (root !== document) root.removeEventListener('submit', listener, true);
                    clearTimeout(timer);
                }};
                document.addEventListener('submit', listener, true);
                if (root !== document) root.addEventListener('submit', listener, true);
                globalThis.__matrixNativeSubmitGuard = state;
                return true;
            }})()"#
        ))?;
        if installed != true {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(true)
    }

    fn remove_native_submit_guard(&mut self) -> BrowserResult<bool> {
        let removed = self.eval(
            "(() => {const state=globalThis.__matrixNativeSubmitGuard;state?.stop();delete globalThis.__matrixNativeSubmitGuard;return state?.blocked===true;})()",
        );
        match removed {
            Ok(value) => Ok(value == true),
            // A successful native navigation destroys the isolated world and
            // its listener. A blocked native default cannot cause that navigation.
            Err(error) if destroyed_context(error.as_ref()) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn focus_check(&self, element: &str) -> String {
        let focused = format!("globalThis.__matrixHasFocus({element})");
        if self.strict_forms {
            format!("{focused} && globalThis.__matrixNativeSubmitGuard?.blocked === false")
        } else {
            focused
        }
    }

    fn check_editable_focus(
        &mut self,
        element: &str,
        geometry_expression: &str,
        approved: &Value,
        generated: bool,
    ) -> BrowserResult<()> {
        let focus_check = self.focus_check(element);
        let mut current = self.eval(&format!("({focus_check} ? {geometry_expression} : null)"))?;
        // Native fields may move or resize on focus. The geometry helper
        // already hit-tested the new center.
        if approved["editable"] == false && current.is_object() {
            for coordinate in ["x", "y"] {
                current[coordinate] = approved[coordinate].clone();
            }
            // Focusing a combobox can open its list without changing the
            // field. Keep all other comparisons and generated-text checks.
            if !generated
                && approved["role"] == "combobox"
                && current["effect"]["ariaState"]["expanded"] == "true"
            {
                current["effect"]["ariaState"]["expanded"] =
                    approved["effect"]["ariaState"]["expanded"].clone();
            }
        }
        // The last focus probe can itself receive a pending write.
        if current != *approved || (generated && !self.cdp.still_settled()) {
            return Err(failure(
                "editable focus or target changed before text input",
            ));
        }
        Ok(())
    }

    fn activate_background_control(
        &mut self,
        element: &str,
        geometry_expression: &str,
        expected_geometry: &Value,
        action_precondition: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        // Compare the renderer's own serialized observation and activate in one
        // evaluation so page script cannot replace the checked target in between.
        let action_check = action_precondition.unwrap_or("true");
        let expression = format!(
            r#"(() => {{
                if (JSON.stringify({geometry_expression}) !== {expected_geometry}) return false;
                if (!({action_check})) return false;
                const e = {element};
                if (e.matches(':disabled') || e.closest('[hidden],[inert]')) return false;
                const link = e instanceof HTMLAnchorElement && e.hasAttribute('href');
                const submitter = (e instanceof HTMLButtonElement || e instanceof HTMLInputElement)
                    && e.type === 'submit' && e.form;
                const toggle = e instanceof HTMLInputElement && ['checkbox', 'radio'].includes(e.type);
                if (!link && !submitter && !toggle) return false;
                if (link || submitter) {{
                    const explicitTarget = link ? e.target : e.hasAttribute('formtarget') ? e.formTarget : e.form.target;
                    const target = explicitTarget || document.querySelector('base[target]')?.target;
                    if (target && target.toLowerCase() !== '_self') return false;
                }}
                if (e.hasAttribute('download')) return false;
                HTMLElement.prototype.click.call(e);
                return true;
            }})()"#
        );
        self.begin_input("before_native_activation", guard)?;
        if self.eval(&expression)? != true {
            self.input_started = false;
            return Err(failure(if action_precondition.is_some() {
                "target semantics changed after snapshot"
            } else {
                "background activation target became stale or unsupported"
            }));
        }
        Ok(())
    }

    fn begin_input(
        &mut self,
        phase: &'static str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        guard()?;
        #[cfg(test)]
        if let Some(witness) = super::BATCH_WITNESS.get() {
            witness(super::QualificationEvent::Input(phase));
        }
        self.input_started = true;
        self.input_phase = phase;
        if matches!(phase, "before_mouse_press" | "before_key_down") {
            self.input_release_acknowledged = false;
        }
        Ok(())
    }

    fn focus(
        &mut self,
        target: &str,
        precondition: Option<&ActionPrecondition>,
        expression: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let context = self.world.ok_or_else(|| failure("snapshot required"))?;
        let result = self.cdp.call(
            "Runtime.evaluate",
            json!({"expression":self.element_expression(target)?,"contextId":context}),
            Some(&self.session),
        )?;
        let object = result
            .pointer("/result/objectId")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("stale focus target"))?;
        let focus = (|| -> BrowserResult<()> {
            let node = self.cdp.call(
                "DOM.describeNode",
                json!({"objectId":object}),
                Some(&self.session),
            )?;
            let backend = node
                .pointer("/node/backendNodeId")
                .and_then(Value::as_u64)
                .ok_or_else(|| failure("focus node missing"))?;
            if matches!(precondition, Some(ActionPrecondition::Batch { .. })) {
                self.check_batch_activity(precondition)?;
                self.check_action_precondition(
                    expression,
                    Instant::now() + COMMAND_TIMEOUT,
                    guard,
                )?;
                self.check_batch_activity(precondition)?;
            }
            self.begin_input("before_focus", guard)?;
            self.cdp.call(
                "DOM.focus",
                json!({"backendNodeId":backend}),
                Some(&self.session),
            )?;
            Ok(())
        })();
        let release = self.cdp.call(
            "Runtime.releaseObject",
            json!({"objectId":object}),
            Some(&self.session),
        );
        focus.and(release.map(|_| ()))
    }

    pub fn act(&mut self, operation: &str, target: &str, value: Option<&str>) -> BrowserResult<()> {
        self.act_guarded(operation, target, value, &|| Ok(()))
    }

    fn watch_route_click(
        &mut self,
        target: &str,
        expected: &str,
        unchecked: bool,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let (frame, loader) = self.main_frame_identity(guard)?;
        let context = self.world.ok_or_else(|| failure("snapshot required"))?;
        let binding = format!("__decision_route_click_{}", self.cdp.next_id + 1);
        let added = self.cdp.call_with_guard(
            "Runtime.addBinding",
            json!({"name":binding,"executionContextName":"decision-browser-matrix"}),
            Some(&self.session),
            Some(guard),
        );
        match added {
            Err(error)
                if error
                    .downcast_ref::<CdpProtocolError>()
                    .is_some_and(|error| error.unsupported_command("Runtime.addBinding")) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
        self.cdp.route_navigation = Some(super::RouteNavigation {
            unchecked,
            frame,
            initial_loader: loader,
            initial_url: self.observed_url.clone(),
            expected: expected.to_owned(),
            scripted_route: super::ScriptedRoute::Unseen,
            direct_get: if unchecked && self.cdp.track_announcements {
                super::DirectGet::Waiting
            } else {
                super::DirectGet::Disabled
            },
            anchor_requested: false,
            native_default_click: false,
            context,
            binding: binding.clone(),
            click_reports: 0,
            network_id: None,
            document: None,
            committed_loader: None,
            invalidated: false,
        });
        let element = self.element_expression(target)?;
        let binding = serde_json::to_string(&binding)?;
        let installed = self.eval_until(&format!(r#"(() => {{
            globalThis.__decisionRouteClick?.stop();
            const control = {element};
            if (!control) return false;
            let count = 0;
            let timer = null;
            const stop = () => {{
                if (timer !== null) clearTimeout(timer);
                document.removeEventListener('click', listener, true);
                delete globalThis.__decisionRouteClick;
            }};
            const listener = event => {{
                if (event.isTrusted && event.button === 0 && event.composedPath().includes(control)) {{
                    count = Math.min(count + 1, 2);
                    timer = setTimeout(() => {{
                        const valid = count === 1 && event.eventPhase === 0 && !event.defaultPrevented
                            && control.isConnected && control.ownerDocument === document;
                        globalThis[{binding}](valid ? 'native_default_click' : 'invalid_click');
                        stop();
                    }}, 0);
                }}
            }};
            globalThis.__decisionRouteClick = {{stop}};
            document.addEventListener('click', listener, true);
            return true;
        }})()"#), self.cdp.deadline, guard);
        match installed {
            Ok(value) if value == true => {}
            Ok(_) => self.cdp.route_navigation.as_mut().unwrap().invalidated = true,
            Err(error)
                if matches!(
                    error.to_string().as_str(),
                    "matrix evaluation failed" | "matrix evaluation returned no value"
                ) || error
                    .downcast_ref::<CdpProtocolError>()
                    .is_some_and(|error| {
                        error.code == Some(-32000)
                            && matches!(
                                error.detail["message"].as_str(),
                                Some(
                                    "Cannot find context with specified id"
                                        | "Execution context was destroyed."
                                )
                            )
                    }) =>
            {
                self.cdp.route_navigation.as_mut().unwrap().invalidated = true
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    pub fn act_guarded(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.act_guarded_for_route(operation, target, value, None, guard)
    }

    pub(crate) fn act_guarded_for_route(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        expected_route: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.act_guarded_with_precondition(
            operation,
            target,
            value,
            expected_route.map(super::LinkWait::Checked),
            None,
            guard,
        )
    }

    pub(crate) fn act_guarded_with_precondition(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        link: Option<super::LinkWait<'_>>,
        precondition: Option<&ActionPrecondition>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let watch = std::mem::take(&mut self.watch_input);
        self.input_window = None;
        self.cdp.action_reads = None;
        let expected_route = link.map(|route| match route {
            super::LinkWait::Checked(url) | super::LinkWait::Navigation(url) => url,
        });
        self.input_started = false;
        self.input_phase = "before_input";
        self.completed_route = false;
        self.reconciled_route = None;
        self.input_release_acknowledged = false;
        self.input_controls_used = matches!(operation, "fill" | "enter")
            || matches!(operation, "click" | "submit")
                && !self.background_focus_emulation_unavailable;
        if let Some(previous) = self.cdp.route_navigation.take() {
            self.cdp.call_with_guard(
                "Runtime.removeBinding",
                json!({"name":previous.binding}),
                Some(&self.session),
                Some(guard),
            )?;
        }
        let approval = self.action_approval.take();
        let started = Instant::now();
        let result = (|| -> BrowserResult<_> {
            if let Some(approval) = &approval {
                if approval.operation != operation
                    || approval.target != target
                    || approval.value.as_deref() != value
                {
                    return Err(failure("target semantics changed after snapshot"));
                }
                self.validate_action_identity(approval, guard)?;
            }
            let navigation = matches!(link, Some(super::LinkWait::Navigation(_)));
            if self.cdp.track_announcements
                && !navigation
                && matches!(operation, "click" | "fill" | "select" | "enter" | "submit")
            {
                // Decision-time servicing can leave a write unfinished. Drain
                // it and check the document before sampling the input target.
                self.revalidate_navigation_at("action_dispatch", guard)?;
            }
            // Navigation scrolls sample their position just before input.
            let probe = if operation == "scroll" && self.cdp.track_announcements {
                None
            } else {
                self.prepare_ui_probe(operation, target, guard)?
            };
            if watch && approval.is_none() && probe.is_some() && link.is_none() {
                self.prepare_input_window(operation, target, guard)?;
            }
            // The page can enqueue effects while the model is deciding.
            // Finish those with the source document still alive, before
            // installing the click witness or sending any input.
            if navigation {
                self.cdp.resume_network_settlement(guard)?;
            }
            if operation == "click"
                && let Some(expected) = expected_route.filter(|route| *route != self.observed_url)
                && self.observed_choices.iter().any(|choice| {
                    let signals = choice["effect"]["signals"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    choice["id"] == target
                        && choice["tag"] == "A"
                        && choice["effect"]["href"] == expected
                        && crate::native_policy::classify(expected, &signals, false)
                            == crate::native_policy::Classification::Ordinary
                })
                && !self.background_focus_emulation_unavailable
                && self.cdp.network_idle()
            {
                self.watch_route_click(target, expected, navigation, guard)?;
            }
            let probe = self.dispatch_guarded(
                operation,
                target,
                value,
                DispatchChecks {
                    probe,
                    approval: approval.as_ref(),
                    precondition,
                    navigation,
                },
                guard,
            )?;
            self.input_phase = "completed";
            self.completed_route = self.cdp.route_navigation.is_some();

            // Only skip the old renderer once a navigation is witnessed.
            // A cancelled click may still schedule a delayed History API update.
            Ok(probe.filter(|_| !self.native_navigation() && !self.same_document_destination()))
        })();
        self.timings.dispatch += started.elapsed();
        let dispatched = Instant::now();
        // Only a successfully completed dispatch can leave an observation pending.
        let window = self.input_window.take();
        if result.is_err() {
            self.cdp.action_reads = None;
        }
        if let Some(probe) =
            result.map_err(|error| at_browser_stage("action_dispatch", "dispatch_failed", error))?
        {
            let started = Instant::now();
            let settlement = self.wait_for_ui(probe, guard);
            self.timings.settle += started.elapsed();
            match settlement.map_err(|error| {
                self.cdp.action_reads = None;
                at_browser_stage("action_settlement", "ui_settlement_failed", error)
            })? {
                UiSettlement::Ready => self.timings.ui_ready += 1,
                UiSettlement::WindowElapsed => self.timings.ui_window_elapsed += 1,
                UiSettlement::DocumentChanged => {
                    self.timings.ui_document_changed += 1;
                    self.world = None;
                    self.observed_choices.clear();
                }
            }
        }
        (|| {
            guard()?;
            if let Some(mut window) = window {
                let started = Instant::now();
                let result = self.settle_input(&mut window, dispatched, guard);
                self.timings.settle += started.elapsed();
                result?;
                guard()?;
                self.input_window = Some(window);
                return Ok(());
            }
            let link = link.filter(|_| {
                operation == "click" && expected_route != Some(self.observed_url.as_str())
            });
            self.settle_network(Some(guard), link)?;
            guard()
        })()
        .map_err(|error| {
            self.cdp.action_reads = None;
            at_browser_stage("action_settlement", "network_settlement_failed", error)
        })
    }

    // A probe or hover can reveal a write after the initial drain. Wait
    // before input, then recheck the target because the page could have changed.
    fn settle_before_pointer(
        &mut self,
        expression: &str,
        geometry: &Value,
        precondition: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let deadline = self
            .cdp
            .deadline
            .min(Instant::now() + super::NETWORK_SETTLE_TIMEOUT);
        loop {
            self.cdp
                .wait_for_network(deadline, guard, NetworkWait::Resume)?;
            if self.eval_until(expression, deadline, guard)? != *geometry {
                return Err(failure("target semantics changed after snapshot"));
            }
            self.check_action_precondition(precondition, deadline, guard)?;
            guard()?;
            if Instant::now() >= deadline {
                return Err(NetworkSettlementTimeout("pointer_recheck").into());
            }
            if self.cdp.still_settled() {
                return Ok(());
            }
        }
    }

    fn prepare_navigation_scroll(
        &mut self,
        target: &str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<UiProbe>> {
        let deadline = self
            .cdp
            .deadline
            .min(Instant::now() + super::NETWORK_SETTLE_TIMEOUT);
        loop {
            self.cdp
                .wait_for_network(deadline, guard, NetworkWait::Resume)?;
            // Check the loader before touching a possibly destroyed world.
            if !self.navigation_frame_matches(deadline, guard)? {
                return Err(failure("document changed before input"));
            }
            if !self.cdp.still_settled() {
                continue;
            }
            let probe = self.prepare_ui_probe("scroll", target, guard)?;
            if !self.navigation_frame_matches(deadline, guard)? {
                return Err(failure("document changed before input"));
            }
            // A write observed during either probe may move the page. Drain it
            // and resample the position within the same deadline, before input.
            if self.cdp.still_settled() {
                return Ok(probe);
            }
        }
    }

    fn dispatch_guarded(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        checks: DispatchChecks<'_>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<Option<UiProbe>> {
        let DispatchChecks {
            mut probe,
            approval,
            precondition,
            navigation,
        } = checks;
        guard()?;
        let navigation_scroll = operation == "scroll" && self.cdp.track_announcements;
        let url = if navigation_scroll {
            // Only simple isolated scrolls defer their UI probe. Their first
            // read must still guard Fetch follow-ups while the renderer replies.
            Self::eval_result(self.cdp.call_until(
                "Runtime.evaluate",
                json!({"expression":"location.href","returnByValue":true}),
                Some(&self.session),
                Instant::now() + COMMAND_TIMEOUT,
                guard,
            )?)?
        } else {
            self.cdp.evaluate("location.href", &self.session)?
        };
        self.check_url(url.as_str().ok_or_else(|| failure("page URL missing"))?)?;
        self.check_batch_activity(precondition)?;
        let mut action_precondition = match precondition.and_then(ActionPrecondition::inner) {
            Some(ActionPrecondition::Batch { index, .. }) => {
                Some(self.prepare_batch_step(*index, operation, target, value, guard)?)
            }
            Some(ActionPrecondition::StrictSubmission { .. }) => {
                return Err(failure("target semantics changed after snapshot"));
            }
            Some(ActionPrecondition::Form(condition)) => {
                Some(self.form_precondition_expression(operation, target, value, condition)?)
            }
            Some(ActionPrecondition::Controls(controls)) => {
                Some(self.controls_precondition_expression(
                    operation, target, value, controls, approval, guard,
                )?)
            }
            Some(ActionPrecondition::GeneratedFill(fill)) => {
                if operation != "fill"
                    || fill.choice["id"] != target
                    || !self.generated_fill_matches(fill, false, guard)?
                {
                    return Err(failure("target semantics changed after snapshot"));
                }
                None
            }
            None => None,
        };
        let strict_submit = matches!(
            precondition,
            Some(ActionPrecondition::StrictSubmission { .. })
        );
        if strict_submit != (self.strict_forms && matches!(operation, "submit" | "enter")) {
            return Err(failure("target semantics changed after snapshot"));
        }
        if strict_submit {
            let original = action_precondition.as_deref().unwrap_or("true");
            action_precondition = Some(format!(
                "(globalThis.__matrixSubmission?.id === {} && globalThis.__matrixSubmission.entering === {} && globalThis.__matrixSubmission.check() && ({original}))",
                serde_json::to_string(target)?,
                operation == "enter"
            ));
        }
        self.check_action_precondition(
            action_precondition.as_deref(),
            Instant::now() + COMMAND_TIMEOUT,
            guard,
        )?;
        if navigation_scroll {
            probe = self.prepare_navigation_scroll(target, guard)?;
        }
        let native_submit_guard = self.install_native_submit_guard(
            operation,
            target,
            action_precondition.as_deref(),
            precondition,
        )?;
        // A handler can attempt submission without changing geometry, form
        // state or network activity. Fold that veto into every subsequent
        // live check, leaving key/mouse release and guard cleanup unconditional.
        if self.strict_forms && native_submit_guard {
            let original = action_precondition.as_deref().unwrap_or("true");
            action_precondition = Some(format!(
                "(({original}) && globalThis.__matrixNativeSubmitGuard?.blocked === false)"
            ));
        }
        let result = (|| {
            match operation {
                "wait" => {
                    let until = self
                        .cdp
                        .deadline
                        .min(Instant::now() + Duration::from_millis(300));
                    loop {
                        guard()?;
                        let left = until.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        thread::sleep(left.min(STATE_POLL));
                    }
                }
                "scroll" if value == Some("reveal") => {
                    if !self
                        .observed_choices
                        .iter()
                        .any(|choice| choice["id"] == target && choice["operation"] == "scroll")
                    {
                        return Err(failure("target was not offered in the snapshot"));
                    }
                    let id = serde_json::to_string(target)?;
                    self.begin_input("before_scroll", guard)?;
                    match self.eval(&format!("globalThis.__matrixReveal({id})"))? {
                        Value::Bool(true) => {}
                        Value::Bool(false) => {
                            // Explicit refusal from the isolated world precedes scrolling.
                            self.input_started = false;
                            self.input_phase = "before_input";
                            return Err(failure("target semantics changed after snapshot"));
                        }
                        _ => return Err(failure("scroll outcome unknown")),
                    }
                }
                "scroll" => {
                    let delta = if value == Some("up") || target == "up" {
                        -500
                    } else {
                        500
                    };
                    self.begin_input("before_scroll", guard)?;
                    self.cdp.call(
                        "Input.dispatchMouseEvent",
                        json!({"type":"mouseWheel","x":450,"y":300,"deltaX":0,"deltaY":delta}),
                        Some(&self.session),
                    )?;
                }
                "click" | "submit" | "fill" | "select" | "enter" => {
                    let element = self.element_expression(target)?;
                    let geometry_expression = self.geometry_expression(&element)?;
                    let background_activation = self.background_focus_emulation_unavailable
                        && matches!(operation, "click" | "submit");
                    let observed_geometry;
                    let geometry =
                        if background_activation {
                            observed_geometry =
                                self.eval(&format!("JSON.stringify({geometry_expression})"))?;
                            serde_json::from_str(observed_geometry.as_str().ok_or_else(|| {
                                failure("background activation geometry missing")
                            })?)?
                        } else {
                            observed_geometry = Value::Null;
                            self.eval(&geometry_expression)?
                        };
                    if geometry.is_null() {
                        return Err(failure("target became stale, obscured or offscreen"));
                    }
                    let choice = self
                        .observed_choices
                        .iter()
                        .find(|choice| choice["id"] == target)
                        .ok_or_else(|| failure("target was not offered in the snapshot"))?;
                    let offered = choice["operation"].as_str();
                    let compatible = offered == Some(operation)
                        || operation == "submit" && offered == Some("click")
                        || operation == "enter" && offered == Some("fill");
                    if !compatible || !Self::choice_matches_geometry(choice, &geometry) {
                        return Err(failure("target semantics changed after snapshot"));
                    }
                    if let Some(href) = geometry["effect"]["href"].as_str() {
                        self.check_url(href)?;
                    }
                    if self.task_scope {
                        if let Some(action) = geometry["effect"]["destination"][0].as_str() {
                            self.check_url(action)?;
                        }
                        for target in [
                            &geometry["effect"]["linkTarget"],
                            &geometry["effect"]["destination"][2],
                        ] {
                            if target.as_str().is_some_and(|name| {
                                !name.is_empty() && !name.eq_ignore_ascii_case("_self")
                            }) {
                                return Err(failure(
                                    "target would navigate another browsing context",
                                ));
                            }
                        }
                    }
                    match operation {
                        "fill" => {
                            let editable = geometry["editable"] == true;
                            if !editable
                                && geometry["tag"] != "INPUT"
                                && geometry["tag"] != "TEXTAREA"
                            {
                                return Err(failure("fill target is not editable"));
                            }
                            let check_field = |page: &mut Self,
                                               final_check: bool|
                             -> BrowserResult<()> {
                                if let Some(ActionPrecondition::GeneratedFill(fill)) = precondition
                                    && !page.generated_fill_matches(fill, true, guard)?
                                {
                                    return Err(failure("target semantics changed after snapshot"));
                                }
                                // Focus can move while the frame check is in flight.
                                let generated = matches!(
                                    precondition,
                                    Some(ActionPrecondition::GeneratedFill(_))
                                );
                                let armed;
                                let expression = if final_check && page.input_window.is_some() {
                                    let expected = serde_json::to_string(&value)?;
                                    armed = format!(
                                        "({INPUT_PROBE}?.before({expected}), {geometry_expression})"
                                    );
                                    &armed
                                } else {
                                    &geometry_expression
                                };
                                page.check_action_precondition(
                                    action_precondition.as_deref(),
                                    Instant::now() + COMMAND_TIMEOUT,
                                    guard,
                                )?;
                                page.check_editable_focus(
                                    &element, expression, &geometry, generated,
                                )?;
                                page.check_batch_activity(precondition)
                            };
                            self.check_batch_activity(precondition)?;
                            self.focus(
                                target,
                                precondition,
                                action_precondition.as_deref(),
                                guard,
                            )?;
                            if let Some(approval) = approval {
                                self.validate_action_identity(approval, guard)?;
                            }
                            check_field(self, false)?;
                            self.begin_input("before_key_down", guard)?;
                            self.cdp.call("Input.dispatchKeyEvent", json!({"type":"keyDown","key":"a","code":"KeyA","modifiers":if cfg!(target_os="macos"){4}else{2},"commands":["selectAll"]}), Some(&self.session))?;
                            self.begin_input("before_key_up", guard)?;
                            self.cdp.call(
                                "Input.dispatchKeyEvent",
                                json!({"type":"keyUp","key":"a","code":"KeyA"}),
                                Some(&self.session),
                            )?;
                            self.input_release_acknowledged = true;
                            check_field(self, true)?;
                            self.begin_input("before_insert_text", guard)?;
                            self.cdp.call(
                                "Input.insertText",
                                json!({"text":value.ok_or_else(|| failure("fill value missing"))?}),
                                Some(&self.session),
                            )?;
                        }
                        "select" => {
                            if geometry["tag"] != "SELECT" {
                                return Err(failure("select target is not a select"));
                            }
                            let element = self.element_expression(target)?;
                            let desired = serde_json::to_string(
                                value.ok_or_else(|| failure("select value missing"))?,
                            )?;
                            let form_check = action_precondition.as_deref().unwrap_or("true");
                            let strict = self.strict_forms;
                            let option_match = if precondition.is_some() {
                                "o.value===v"
                            } else {
                                "o.value===v||o.label.trim()===v"
                            };
                            let arm = if self.input_window.is_some() {
                                format!("{INPUT_PROBE}?.before(matches[0].value);")
                            } else {
                                String::new()
                            };
                            self.check_batch_activity(precondition)?;
                            self.begin_input("before_select", guard)?;
                            if self.eval(&format!(
                            r#"(() => {{
                                if (!({form_check})) return false;
                                const e = {element};
                                const v = {desired};
                                const matches = Array.from(e.options).filter(
                                    o => !o.matches(':disabled') && ({option_match})
                                );
                                if (matches.length !== 1 || Array.from(e.options).some(
                                    o => o !== matches[0] && o.value === matches[0].value
                                )) return false;
                                {arm}
                                Reflect.apply(
                                    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set,
                                    e, [matches[0].value]
                                );
                                e.dispatchEvent(new Event('input', {{bubbles:true}}));
                                // The value was already applied. Cleanup reports the veto.
                                if ({strict} && globalThis.__matrixNativeSubmitGuard?.blocked !== false) return true;
                                e.dispatchEvent(new Event('change', {{bubbles:true}}));
                                return true;
                            }})()"#
                        ))? != true
                        {
                            self.input_started = false;
                            return Err(failure(if action_precondition.is_some() {
                                "target semantics changed after snapshot"
                            } else {
                                "select option is absent or ambiguous"
                            }));
                        }
                        }
                        "enter" => {
                            self.check_batch_activity(precondition)?;
                            self.focus(
                                target,
                                precondition,
                                action_precondition.as_deref(),
                                guard,
                            )?;
                            if let Some(approval) = approval {
                                self.validate_action_identity(approval, guard)?;
                            }
                            self.check_action_precondition(
                                action_precondition.as_deref(),
                                Instant::now() + COMMAND_TIMEOUT,
                                guard,
                            )?;
                            if self.strict_forms {
                                self.check_action_precondition(
                                    Some(&self.focus_check(&element)),
                                    Instant::now() + COMMAND_TIMEOUT,
                                    guard,
                                )?;
                            }
                            for kind in ["keyDown", "keyUp"] {
                                self.begin_input(
                                    if kind == "keyDown" {
                                        "before_key_down"
                                    } else {
                                        "before_key_up"
                                    },
                                    guard,
                                )?;
                                let mut event = json!({"type":kind,"key":"Enter","code":"Enter","windowsVirtualKeyCode":13,"nativeVirtualKeyCode":13});
                                if kind == "keyDown" {
                                    event["text"] = json!("\r");
                                    event["unmodifiedText"] = json!("\r");
                                }
                                self.cdp.call(
                                    "Input.dispatchKeyEvent",
                                    event,
                                    Some(&self.session),
                                )?;
                                if kind == "keyUp" {
                                    self.input_release_acknowledged = true;
                                }
                            }
                        }
                        _ if background_activation => {
                            self.check_batch_activity(precondition)?;
                            self.activate_background_control(
                                &element,
                                &geometry_expression,
                                &observed_geometry,
                                action_precondition.as_deref(),
                                guard,
                            )?;
                        }
                        _ => {
                            let x = number_field(&geometry, "x")?;
                            let y = number_field(&geometry, "y")?;
                            let check_pointer = |page: &mut Self| {
                                if navigation {
                                    page.settle_before_pointer(
                                        &geometry_expression,
                                        &geometry,
                                        action_precondition.as_deref(),
                                        guard,
                                    )
                                } else {
                                    page.check_action_precondition(
                                        action_precondition.as_deref(),
                                        Instant::now() + COMMAND_TIMEOUT,
                                        guard,
                                    )
                                }
                            };
                            check_pointer(self)?;
                            self.check_batch_activity(precondition)?;
                            self.begin_input("before_mouse_move", guard)?;
                            self.cdp.call(
                                "Input.dispatchMouseEvent",
                                json!({"type":"mouseMoved","x":x,"y":y}),
                                Some(&self.session),
                            )?;
                            if self.eval(&geometry_expression)? != geometry {
                                return Err(failure("target changed after hover"));
                            }
                            if let Some(approval) = approval {
                                self.validate_action_identity(approval, guard)?;
                            }
                            check_pointer(self)?;
                            self.check_batch_activity(precondition)?;
                            for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
                                self.begin_input(
                                    if kind == "mousePressed" {
                                        "before_mouse_press"
                                    } else {
                                        "before_mouse_release"
                                    },
                                    guard,
                                )?;
                                self.cdp.call("Input.dispatchMouseEvent", json!({"type":kind,"x":x,"y":y,"button":"left","buttons":buttons,"clickCount":1}), Some(&self.session)).map_err(|error| {
                                if kind == "mouseReleased" && error.to_string() == "CDP command timed out: Input.dispatchMouseEvent" {
                                    diagnosed_error("action_dispatch", "mouse_release_ack_timeout", error)
                                } else {
                                    error
                                }
                            })?;
                                if kind == "mouseReleased" {
                                    self.input_release_acknowledged = true;
                                }
                            }
                        }
                    }
                }
                _ => return Err(failure("unsupported matrix operation")),
            }
            Ok(())
        })();
        let blocked = if native_submit_guard {
            self.remove_native_submit_guard()
        } else {
            Ok(false)
        };
        result?;
        if blocked? {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(probe)
    }

    /// Record bounded local geometry without sending browser pixels to a model.
    pub fn inspect_geometry(&mut self, width: u64, height: u64) -> BrowserResult<Value> {
        if !(100..=4096).contains(&width) || !(100..=4096).contains(&height) {
            return Err(failure("viewport_invalid"));
        }
        self.ready()?;
        self.enter_world()?;
        let original = self.eval(VIEWPORT)?;
        let requested = json!({"width":width,"height":height});
        let changed = self.cdp.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":height,"deviceScaleFactor":1,"mobile":false}),
            Some(&self.session),
        );
        let result = changed.and_then(|_| {
            self.wait_for_viewport(&requested)?;
            self.eval(include_str!("../assets/geometry_observation.js"))
        });
        let restored = self.cdp.call(
            "Emulation.clearDeviceMetricsOverride",
            json!({}),
            Some(&self.session),
        );
        if restored
            .and_then(|_| self.wait_for_viewport(&original))
            .is_err()
        {
            return Err(failure("viewport_restore_failed"));
        }
        let mut report = result?;
        report["viewport"] = requested;
        Ok(report)
    }

    fn wait_for_viewport(&mut self, expected: &Value) -> BrowserResult<()> {
        // CDP acknowledges the metrics command before the renderer has
        // necessarily applied the resize.
        let deadline = self
            .cdp
            .deadline
            .min(Instant::now() + Duration::from_secs(2));
        loop {
            if self.eval(VIEWPORT)? == *expected {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(failure("viewport_change_unverified"));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn screenshot(&mut self) -> BrowserResult<Vec<u8>> {
        use base64::Engine;
        let shot = self.cdp.call(
            "Page.captureScreenshot",
            json!({"format":"png"}),
            Some(&self.session),
        )?;
        let png = base64::engine::general_purpose::STANDARD.decode(string_field(&shot, "data")?)?;
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(failure("invalid browser PNG"));
        }
        Ok(png)
    }

    // A pending write or navigation can surface while the provider decides,
    // or while we read the live URL. Reuse the snapshot's isolated world and
    // bound the whole drain/probe loop by one settlement budget.
    pub(crate) fn revalidate_navigation_guarded(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        self.revalidate_navigation_at(self.observation_stage(), guard)
    }

    fn revalidate_navigation_at(
        &mut self,
        stage: &'static str,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let deadline = self
            .cdp
            .deadline
            .min(Instant::now() + super::NETWORK_SETTLE_TIMEOUT);
        loop {
            let started = Instant::now();
            let drained = self
                .cdp
                .wait_for_network(deadline, guard, NetworkWait::Resume);
            self.timings.settle += started.elapsed();
            drained.map_err(|error| at_browser_stage(stage, "network_settlement_failed", error))?;
            let started = Instant::now();
            let live = self.check_navigation_document(deadline, guard);
            self.timings.verify += started.elapsed();
            live.map_err(|error| {
                if stage == "action_dispatch" && destroyed_context(error.as_ref()) {
                    return failure("document changed before input");
                }
                at_browser_stage(stage, "public_checks_failed", error)
            })?;
            if self.cdp.still_settled() {
                return guard();
            }
        }
    }

    fn check_navigation_document(
        &mut self,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        let url = self.eval_until(
            "document.readyState !== 'loading' && location.href",
            deadline,
            guard,
        )?;
        if url.as_str() != Some(&self.observed_url) {
            return Err(failure("document changed before final checks"));
        }
        if self.cdp.still_settled() && !self.navigation_frame_matches(deadline, guard)? {
            return Err(failure("document changed before final checks"));
        }
        Ok(())
    }

    // Numeric execution context IDs can be reused on a renderer swap.
    fn navigation_frame_matches(
        &mut self,
        deadline: Instant,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let tree = self.cdp.call_until(
            "Page.getFrameTree",
            json!({}),
            Some(&self.session),
            deadline,
            guard,
        )?;
        let frame = &tree["frameTree"]["frame"];
        Ok(self.world_loader.is_some()
            && self
                .cdp
                .action_reads
                .as_ref()
                .is_none_or(|r| r.matches_frame(frame))
            && frame["loaderId"].as_str() == self.world_loader.as_deref()
            && Cdp::frame_document_url(frame).as_deref() == Some(self.observed_url.as_str()))
    }

    /// Evaluate the entire public check list in one synchronous document observation.
    pub fn read_public_checks(&mut self, checks: &[Value]) -> BrowserResult<bool> {
        let stage = self.observation_stage();
        // A model observation already waited for quiet. With no predicates to
        // evaluate, still confirm the same live URL and execution context.
        if !checks.is_empty() || self.navigation_goal.is_empty() || !self.cdp.network_idle() {
            self.settle_network(None, None)
                .map_err(|error| at_browser_stage(stage, "network_settlement_failed", error))?;
        }
        let started = Instant::now();
        let result = self.verify_public_checks(checks);
        self.timings.verify += started.elapsed();
        if self.cdp.extraction.is_some() {
            result.map_err(Self::extraction_error)
        } else {
            result.map_err(|error| at_browser_stage(stage, "public_checks_failed", error))
        }
    }

    fn verify_public_checks(&mut self, checks: &[Value]) -> BrowserResult<bool> {
        self.ready()?;
        let encoded = serde_json::to_string(checks)?;
        // Keep the execution context from the approved snapshot. A replaced
        // document invalidates it, even when the replacement keeps the URL.
        let raw = self.eval(&format!("{CHECK_PUBLIC}({encoded})"))?;
        self.public_checks_pass(&raw, checks)
    }

    fn public_checks_pass(&self, raw: &Value, checks: &[Value]) -> BrowserResult<bool> {
        if raw["url"].as_str() != Some(&self.observed_url) {
            return Err(failure("document changed before final checks"));
        }
        let results = raw["results"]
            .as_array()
            .ok_or_else(|| failure("check observation failed"))?;
        Ok(!checks.is_empty()
            && results.len() == checks.len()
            && results.iter().all(|value| value == true))
    }

    pub fn read_check(&mut self, check: &Value) -> BrowserResult<bool> {
        self.ready()?;
        self.enter_world()?;
        let url = self.eval("location.href")?;
        self.check_url(url.as_str().ok_or_else(|| failure("page URL missing"))?)?;
        let kind = check["type"]
            .as_str()
            .ok_or_else(|| failure("check type missing"))?;
        let observed = if kind == "url_equals" {
            self.eval("location.href")?
        } else {
            let selector = serde_json::to_string(
                check["target"]
                    .as_str()
                    .ok_or_else(|| failure("check target missing"))?,
            )?;
            match kind {
                "text_equals" => self.eval(&format!(
                    "document.querySelector({selector})?.textContent?.trim() ?? null"
                ))?,
                "value_equals" => self.eval(&format!(
                    "document.querySelector({selector})?.value ?? null"
                ))?,
"count_equals" => self.eval(&format!("document.querySelectorAll({selector}).length"))?,
"visible_equals" => self.eval(&format!("(() => {{const e=document.querySelector({selector}); if(!e)return false;const r=e.getBoundingClientRect(),s=getComputedStyle(e);return s.visibility!=='hidden'&&s.display!=='none'&&r.width>0&&r.height>0;}})()"))?,
_ => return Err(failure("unsupported matrix check")),
            }
        };
        Ok(observed == check["value"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::CounterServer;
    include!("action_readiness_tests.rs");
    include!("action_timing_tests.rs");

    fn stub_existing_run(
        presentation: ExistingTabPresentation,
        focus_error: Option<Value>,
        completion_error: Option<&str>,
    ) -> BrowserResult<(BrowserResult<bool>, Vec<Value>)> {
        stub_existing_navigation(presentation, focus_error, json!({}), |page| {
            if let Some(reason) = completion_error {
                return Err(failure(reason));
            }
            Ok(page.background_focus_emulation_unavailable())
        })
    }

    fn stub_existing_navigation<T>(
        presentation: ExistingTabPresentation,
        focus_error: Option<Value>,
        navigation: Value,
        run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
    ) -> BrowserResult<(BrowserResult<T>, Vec<Value>)> {
        stub_navigation_with_events(presentation, focus_error, navigation, None, |_| None, run)
    }

    fn stub_navigation_with_events<T>(
        presentation: ExistingTabPresentation,
        focus_error: Option<Value>,
        navigation: Value,
        paused_batch_sent: Option<std::sync::mpsc::Sender<()>>,
        mut events: impl FnMut(&Value) -> Option<Vec<Value>> + Send + 'static,
        run: impl FnOnce(&mut MatrixPage) -> BrowserResult<T>,
    ) -> BrowserResult<(BrowserResult<T>, Vec<Value>)> {
        use std::net::TcpListener;
        use tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<Vec<Value>> {
            let mut requests = Vec::new();
            for connection in 0..2 {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(3)))?;
                let mut socket = tungstenite::accept(stream)?;
                loop {
                    let message = match socket.read() {
                        Ok(Message::Text(text)) => text,
                        Ok(_) => continue,
                        Err(_) => break,
                    };
                    let request: Value = serde_json::from_str(&message)?;
                    let method = request["method"].as_str().unwrap();
                    requests.push(request.clone());
                    if let Some(messages) = events(&request) {
                        // Earlier replies (geometry, frame tree, etc.) must not
                        // unblock a client waiting for the cancellation batch.
                        let paused = messages
                            .iter()
                            .any(|m| m["method"] == "Fetch.requestPaused");
                        // Queue each scripted batch before releasing its reply.
                        // A trailing event must be available to the next drain.
                        for message in messages {
                            socket.write(Message::Text(message.to_string().into()))?;
                        }
                        socket.flush()?;
                        if paused && let Some(sent) = &paused_batch_sent {
                            sent.send(())?;
                        }
                        continue;
                    }
                    let mut reply = json!({"id":request["id"]});
                    if method == "Emulation.setFocusEmulationEnabled"
                        && let Some(error) = focus_error.as_ref()
                    {
                        reply["error"] = error.clone();
                    } else {
                        reply["result"] = match method {
                            "Target.getTargets" => json!({"targetInfos":[
                                {"targetId":"foreign-a","type":"page"},
                                {"targetId":"foreign-b","type":"page"}
                            ]}),
                            "Target.createTarget" => json!({"targetId":"owned-task"}),
                            "Target.attachToTarget" => json!({"sessionId":"owned-session"}),
                            "Page.navigate" => navigation.clone(),
                            "Runtime.evaluate" => json!({"result":{"value":true}}),
                            "Target.closeTarget" => json!({"success":true}),
                            _ => json!({}),
                        };
                    }
                    socket.send(Message::Text(reply.to_string().into()))?;
                    if connection == 1 && method == "Target.getTargets" {
                        break;
                    }
                }
            }
            Ok(requests)
        });
        let result = run_existing_endpoint_with_presentation(
            &endpoint,
            "http://127.0.0.1:8080/counter/",
            Duration::from_secs(5),
            &|| Ok(()),
            presentation,
            run,
        );
        let requests = peer.join().expect("test browser peer panicked")?;
        Ok((result, requests))
    }

    #[test]
    fn initial_navigation_failure_is_fixed_and_stops_before_observation() -> BrowserResult<()> {
        for (error_text, code) in [
            ("net::ERR_SOCKET_NOT_CONNECTED", "socket_not_connected"),
            ("untrusted navigation token", "navigation_failed"),
        ] {
            let (result, requests) = stub_existing_navigation(
                ExistingTabPresentation::Foreground,
                None,
                json!({"errorText":error_text}),
                |_| -> BrowserResult<()> { panic!("a failed initial navigation must stop") },
            )?;
            let error = result.unwrap_err();
            assert_eq!(error.to_string(), "initial navigation failed");
            assert_eq!(
                browser_diagnostics(error.as_ref()),
                [BrowserDiagnostic {
                    stage: "initial_navigation",
                    code
                }]
            );
            assert_owned_tab_commands(&requests, ExistingTabPresentation::Foreground);
            assert!(
                requests
                    .iter()
                    .all(|request| request["method"] != "Runtime.evaluate")
            );
        }
        Ok(())
    }

    #[test]
    fn extraction_retains_the_navigation_deadline_diagnostic() {
        let error = at_browser_stage(
            "initial_navigation",
            "navigation_failed",
            CdpProbeTimeout.into(),
        );
        let mapped = MatrixPage::extraction_error(error);
        assert_eq!(mapped.to_string(), "budget_limit");
        assert_eq!(
            browser_diagnostics(mapped.as_ref()),
            [BrowserDiagnostic {
                stage: "initial_navigation",
                code: "cdp_command_timeout"
            }]
        );
    }

    #[test]
    fn extraction_retains_cleanup_uncertainty_without_exposing_the_cause() {
        let result: BrowserResult<()> = combine_owned_cleanup(
            Err(failure("sensitive detail")),
            Err(crate::browser::OwnedChromeCleanupError::ProfileRemoveFailed),
        );
        let mapped = MatrixPage::extraction_error(result.unwrap_err());
        assert_eq!(mapped.to_string(), "cleanup_unknown");
        assert_eq!(
            browser_diagnostics(mapped.as_ref()),
            [BrowserDiagnostic {
                stage: "cleanup_profile",
                code: "remove_failed"
            }]
        );
    }

    #[test]
    fn extraction_reports_navigation_failures_without_echoing_chrome_text() -> BrowserResult<()> {
        const URL: &str = "http://127.0.0.1:8080/read";
        for (text, code) in [
            ("net::ERR_NAME_NOT_RESOLVED", "name_not_resolved"),
            ("net::ERR_CONNECTION_TIMED_OUT", "network_timeout"),
            ("net::ERR_TIMED_OUT", "network_timeout"),
            ("net::ERR_CONNECTION_RESET", "connection_reset"),
            ("net::ERR_SOCKET_NOT_CONNECTED", "socket_not_connected"),
            ("net::ERR_CERT_AUTHORITY_INVALID", "certificate_error"),
            ("unknown error with private URL", "navigation_failed"),
        ] {
            let (result, requests) = stub_navigation_with_events(
                ExistingTabPresentation::Foreground,
                None,
                json!({}),
                None,
                move |request| {
                    (request["method"] == "Page.navigate" && request["params"]["url"] == URL)
                        .then(|| vec![json!({"id":request["id"],"result":{"errorText":text}})])
                },
                |page| page.navigate_initial(URL, PageAccess::Extraction(None), &|| Ok(()), true),
            )?;
            let error = result.map_err(MatrixPage::extraction_error).unwrap_err();
            assert_eq!(error.to_string(), "initial navigation failed");
            assert_eq!(
                browser_diagnostics(error.as_ref()),
                [BrowserDiagnostic {
                    stage: "initial_navigation",
                    code
                }]
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|r| r["params"]["url"] == URL)
                    .count(),
                1
            );
        }
        Ok(())
    }

    #[test]
    fn simple_initial_navigation_leaves_readiness_to_the_first_snapshot() -> BrowserResult<()> {
        for simple in [false, true] {
            let (result, requests) = stub_existing_navigation(
                ExistingTabPresentation::Foreground,
                None,
                json!({}),
                |page| {
                    if simple {
                        page.track_navigation_announcements();
                    }
                    page.navigate_initial(
                        "http://127.0.0.1:8080/next",
                        PageAccess::Interactive,
                        &|| Ok(()),
                        true,
                    )
                },
            )?;
            result?;
            let next = requests
                .iter()
                .rposition(|r| r["method"] == "Page.navigate")
                .unwrap();
            assert_eq!(
                requests[next + 1..]
                    .iter()
                    .any(|r| r["method"] == "Runtime.evaluate"),
                !simple
            );
        }
        Ok(())
    }

    #[test]
    fn owned_initial_navigation_retries_only_a_socket_failure_before_headers() -> BrowserResult<()>
    {
        use std::net::TcpListener;
        use tungstenite::Message;

        const URL: &str = "https://example.test/";
        for (error_text, redirect, network_done, second_result, expected_code) in [
            (SOCKET_NOT_CONNECTED, false, true, Some(json!({})), None),
            (
                SOCKET_NOT_CONNECTED,
                false,
                true,
                Some(json!({"errorText":SOCKET_NOT_CONNECTED})),
                Some("socket_not_connected"),
            ),
            (
                SOCKET_NOT_CONNECTED,
                true,
                true,
                None,
                Some("socket_not_connected"),
            ),
            (
                SOCKET_NOT_CONNECTED,
                false,
                false,
                None,
                Some("socket_not_connected"),
            ),
            ("net::ERR_ABORTED", false, true, None, Some("aborted")),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
            let peer = thread::spawn(move || -> BrowserResult<()> {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut socket = tungstenite::accept(stream)?;
                let receive =
                    |socket: &mut tungstenite::WebSocket<_>, method| -> BrowserResult<Value> {
                        let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                        assert_eq!(request["method"], method);
                        Ok(request)
                    };
                let send = |socket: &mut tungstenite::WebSocket<_>, value: Value| {
                    socket.send(Message::Text(value.to_string().into()))
                };
                let first = receive(&mut socket, "Page.navigate")?;
                assert_eq!(first["params"]["url"], URL);
                let mut paused = json!({
                    "method":"Fetch.requestPaused", "sessionId":"owned",
                    "params":{
                        "requestId":"doc", "networkId":"navigation", "resourceType":"Document",
                        "request":{"url":URL,"method":"GET"}
                    }
                });
                send(&mut socket, paused.clone())?;
                let command = receive(&mut socket, "Fetch.continueRequest")?;
                assert_eq!(command["params"]["interceptResponse"], true);
                send(&mut socket, json!({"id":command["id"],"result":{}}))?;
                let response_method = if redirect {
                    paused["params"]["responseStatusCode"] = json!(302);
                    "Fetch.continueResponse"
                } else {
                    paused["params"]["responseErrorReason"] = json!("Failed");
                    "Fetch.continueRequest"
                };
                send(&mut socket, paused)?;
                let command = receive(&mut socket, response_method)?;
                send(&mut socket, json!({"id":command["id"],"result":{}}))?;
                if network_done {
                    send(
                        &mut socket,
                        json!({
                            "method":"Network.loadingFailed", "sessionId":"owned",
                            "params":{"requestId":"navigation","type":"Document","errorText":error_text}
                        }),
                    )?;
                }
                send(
                    &mut socket,
                    json!({"id":first["id"],"result":{"errorText":error_text}}),
                )?;
                if let Some(result) = second_result {
                    let second = receive(&mut socket, "Page.navigate")?;
                    assert_eq!(second["sessionId"], first["sessionId"]);
                    assert_eq!(second["params"], first["params"]);
                    let succeeded = result.get("errorText").is_none();
                    send(&mut socket, json!({"id":second["id"],"result":result}))?;
                    if succeeded {
                        let observation = receive(&mut socket, "Runtime.evaluate")?;
                        send(
                            &mut socket,
                            json!({
                                "id":observation["id"],"result":{"result":{"value":true}}
                            }),
                        )?;
                    }
                }
                assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
                Ok(())
            });
            let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(4))?;
            cdp.origin_filter = Some(("owned".to_owned(), "https://example.test".to_owned()));
            let mut page = MatrixPage {
                cdp,
                session: "owned".to_owned(),
                origin: "https://example.test".to_owned(),
                world: None,
                world_loader: None,
                #[cfg(test)]
                sequential_input_ui: false,
                watch_input: false,
                input_window: None,
                observed_url: String::new(),
                observed_choices: Vec::new(),
                navigation_goal: String::new(),
                task_scope: true,
                background_focus_emulation_unavailable: false,
                timings: MatrixPhaseTimings::default(),
                input_started: false,
                input_phase: "before_input",
                extraction_capture: None,
                action_approval: None,
                completed_route: false,
                reconciled_route: None,
                input_controls_used: false,
                input_release_acknowledged: false,
                strict_forms: false,
                enter_targets: Vec::new(),
                submit_targets: Vec::new(),
            };
            let result = page.navigate_initial(URL, PageAccess::Interactive, &|| Ok(()), true);
            drop(page);
            let peer_result = peer.join().expect("test browser peer panicked");
            match expected_code {
                Some(code) => assert_eq!(
                    browser_diagnostics(result.unwrap_err().as_ref()),
                    [BrowserDiagnostic {
                        stage: "initial_navigation",
                        code
                    }],
                ),
                None => result?,
            }
            peer_result?;
        }
        Ok(())
    }

    #[test]
    fn route_reconciliation_checks_the_replacement_of_an_aborted_document() -> BrowserResult<()> {
        for case in [
            AbortedRouteCase::Replacement,
            AbortedRouteCase::Cancelled,
            AbortedRouteCase::NoReplacement,
            AbortedRouteCase::ContinueAckWithoutSession,
            AbortedRouteCase::WrongBodySession,
            AbortedRouteCase::BodyWithoutSession,
            AbortedRouteCase::FulfillAckWithoutSession,
            AbortedRouteCase::WrongLoader,
            AbortedRouteCase::SecondReplacement,
            AbortedRouteCase::WrongFrameProbeSession,
            AbortedRouteCase::ReadyProbeWithoutSession,
        ] {
            check_aborted_route_replacement(case)?;
        }
        Ok(())
    }

    #[test]
    fn route_reconciliation_reports_first_unmet_guard_without_accepting_visible_destination()
    -> BrowserResult<()> {
        for case in [
            AbortedRouteCase::FrameProbeLoaderMismatch,
            AbortedRouteCase::FrameAndReadyMismatch,
        ] {
            check_aborted_route_replacement(case)?;
        }
        Ok(())
    }

    #[test]
    fn aborted_route_waits_for_the_same_renderer_within_the_reconciliation_window()
    -> BrowserResult<()> {
        for case in [
            AbortedRouteCase::ReadyProbeBecomesInteractive,
            AbortedRouteCase::ReadyProbeLoading,
            AbortedRouteCase::ReadyProbeDeadline,
            AbortedRouteCase::LoaderChangesWhileLoading,
            AbortedRouteCase::CancelledWhileLoading,
        ] {
            check_aborted_route_replacement(case)?;
        }
        Ok(())
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum AbortedRouteCase {
        Replacement,
        Cancelled,
        NoReplacement,
        ContinueAckWithoutSession,
        WrongBodySession,
        BodyWithoutSession,
        FulfillAckWithoutSession,
        WrongLoader,
        SecondReplacement,
        WrongFrameProbeSession,
        ReadyProbeWithoutSession,
        FrameProbeLoaderMismatch,
        ReadyProbeLoading,
        ReadyProbeDeadline,
        ReadyProbeBecomesInteractive,
        LoaderChangesWhileLoading,
        CancelledWhileLoading,
        FrameAndReadyMismatch,
    }

    fn check_aborted_route_replacement(case: AbortedRouteCase) -> BrowserResult<()> {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use tungstenite::Message;

        const ORIGIN: &str = "https://example.test";
        const EXPECTED: &str = "https://example.test/products/";
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let pause = |id| {
            json!({"method":"Fetch.requestPaused","sessionId":"owned","params":{
                "requestId":id,"networkId":"navigation","resourceType":"Document","frameId":"main",
                "request":{"url":EXPECTED,"method":"GET"}
            }})
        };
        let frame = json!({"id":"main","url":EXPECTED,"loaderId":"loaded"});
        let committed = frame.clone();
        let retry_cancelled = Arc::new(AtomicBool::new(false));
        let peer_cancelled = Arc::clone(&retry_cancelled);
        let ready_probes = Arc::new(AtomicUsize::new(0));
        let peer_ready_probes = Arc::clone(&ready_probes);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut socket = tungstenite::accept(stream)?;
            macro_rules! send {
                ($value:expr) => {
                    socket.send(Message::Text($value.to_string().into()))?
                };
            }
            macro_rules! receive {
                ($method:literal, $may_close:expr) => {{
                    let text = match socket.read() {
                        Ok(Message::Text(text)) => text,
                        Ok(Message::Close(_)) | Err(_) if $may_close => return Ok(()),
                        other => panic!("expected {} after the original click: {other:?}", $method),
                    };
                    let command: Value = serde_json::from_str(&text)?;
                    assert_eq!(command["sessionId"], "owned");
                    assert_eq!(command["method"], $method);
                    command
                }};
                ($method:literal) => {{ receive!($method, false) }};
            }
            for (request_id, intercept_response) in [("original", true), ("original", false)] {
                let request = receive!("Fetch.continueRequest");
                assert_eq!(request["params"]["requestId"], request_id);
                assert_eq!(
                    request["params"]["interceptResponse"] == true,
                    intercept_response
                );
            }
            if matches!(
                case,
                AbortedRouteCase::Cancelled | AbortedRouteCase::NoReplacement
            ) {
                assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
                return Ok(());
            }
            send!(pause("replacement"));
            let replacement = receive!("Fetch.continueRequest");
            assert_eq!(replacement["params"]["requestId"], "replacement");
            assert_eq!(replacement["params"]["interceptResponse"], true);
            let mut reply = json!({"sessionId":"owned","id":replacement["id"],"result":{}});
            if case == AbortedRouteCase::ContinueAckWithoutSession {
                reply.as_object_mut().unwrap().remove("sessionId");
            }
            send!(reply);
            let mut headers = pause("replacement");
            headers["params"]["responseStatusCode"] = json!(200);
            headers["params"]["responseHeaders"] =
                json!([{"name":"Content-Type","value":"text/html"}]);
            send!(headers);
            let body = receive!("Fetch.getResponseBody");
            assert_eq!(body["params"]["requestId"], "replacement");
            let mut reply = json!({
                "sessionId":"owned", "id":body["id"],
                "result":{"body":"<p>Products</p>","base64Encoded":false}
            });
            match case {
                AbortedRouteCase::WrongBodySession => reply["sessionId"] = json!("foreign"),
                AbortedRouteCase::BodyWithoutSession => {
                    reply.as_object_mut().unwrap().remove("sessionId");
                }
                _ => {}
            }
            send!(reply);
            if matches!(
                case,
                AbortedRouteCase::WrongBodySession | AbortedRouteCase::BodyWithoutSession
            ) {
                assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
                return Ok(());
            }
            let fulfilled = receive!("Fetch.fulfillRequest");
            assert_eq!(fulfilled["params"]["requestId"], "replacement");
            assert!(
                fulfilled["params"]["responseHeaders"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|header| header["name"] == "Content-Security-Policy")
            );
            let mut reply = json!({"sessionId":"owned","id":fulfilled["id"],"result":{}});
            if case == AbortedRouteCase::FulfillAckWithoutSession {
                reply.as_object_mut().unwrap().remove("sessionId");
            }
            send!(reply);
            let loader = if case == AbortedRouteCase::WrongLoader {
                "other"
            } else {
                "loaded"
            };
            send!(
                json!({"sessionId":"owned","method":"Network.responseReceived","params":{
                    "requestId":"navigation","loaderId":loader,"type":"Document","frameId":"main",
                    "response":{"url":EXPECTED,"status":200}
                }})
            );
            send!(
                json!({"sessionId":"owned","method":"Page.frameNavigated","params":{"frame":committed}})
            );
            send!(
                json!({"sessionId":"owned","method":"Network.loadingFinished","params":{"requestId":"navigation"}})
            );
            if case == AbortedRouteCase::SecondReplacement {
                send!(pause("second-replacement"));
                let resumed = receive!("Fetch.continueRequest");
                assert_eq!(resumed["params"]["requestId"], "second-replacement");
                assert_eq!(resumed["params"]["interceptResponse"], true);
                send!(json!({"sessionId":"owned","id":resumed["id"],"result":{}}));
                send!(
                    json!({"sessionId":"owned","method":"Network.loadingFinished","params":{
                        "requestId":"navigation"
                    }})
                );
            }
            if matches!(
                case,
                AbortedRouteCase::ContinueAckWithoutSession
                    | AbortedRouteCase::FulfillAckWithoutSession
                    | AbortedRouteCase::WrongLoader
                    | AbortedRouteCase::SecondReplacement
            ) {
                assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
                return Ok(());
            }
            let always_loading = case == AbortedRouteCase::ReadyProbeLoading;
            let retry_loading = matches!(
                case,
                AbortedRouteCase::ReadyProbeBecomesInteractive
                    | AbortedRouteCase::LoaderChangesWhileLoading
                    | AbortedRouteCase::CancelledWhileLoading
            );
            let mut probes = 0;
            loop {
                let retry = probes > 0;
                let may_expire = always_loading && probes >= 2;
                let tree = receive!("Page.getFrameTree", may_expire);
                if case == AbortedRouteCase::ReadyProbeDeadline {
                    thread::sleep(ROUTE_RECONCILIATION_TIMEOUT + Duration::from_millis(100));
                    assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
                    return Ok(());
                }
                if retry && case == AbortedRouteCase::CancelledWhileLoading {
                    peer_cancelled.store(true, Ordering::Release);
                    break;
                }
                let wrong_loader = matches!(
                    case,
                    AbortedRouteCase::FrameProbeLoaderMismatch
                        | AbortedRouteCase::FrameAndReadyMismatch
                ) || (retry
                    && case == AbortedRouteCase::LoaderChangesWhileLoading);
                let mut reply = json!({"sessionId":"owned","id":tree["id"],"result":{"frameTree":{"frame":frame}}});
                if wrong_loader {
                    reply["result"]["frameTree"]["frame"]["loaderId"] =
                        json!("private-conflicting-loader");
                }
                if case == AbortedRouteCase::WrongFrameProbeSession {
                    reply["sessionId"] = json!("foreign");
                }
                send!(reply);
                if case == AbortedRouteCase::WrongFrameProbeSession {
                    break;
                }
                let ready = receive!("Runtime.evaluate", may_expire || wrong_loader);
                let state = if always_loading
                    || (retry_loading && !retry)
                    || case == AbortedRouteCase::FrameAndReadyMismatch
                {
                    "loading"
                } else if case == AbortedRouteCase::ReadyProbeBecomesInteractive {
                    "interactive"
                } else {
                    "complete"
                };
                let mut reply = json!({"sessionId":"owned","id":ready["id"],"result":{"result":{
                    "value":{"url":EXPECTED,"ready":state}
                }}});
                if case == AbortedRouteCase::ReadyProbeWithoutSession {
                    reply.as_object_mut().unwrap().remove("sessionId");
                }
                send!(reply);
                peer_ready_probes.fetch_add(1, Ordering::SeqCst);
                probes += 1;
                if !always_loading && (!retry_loading || retry) {
                    break;
                }
            }
            assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.origin_filter = Some(("owned".to_owned(), ORIGIN.to_owned()));
        cdp.route_navigation = Some(super::super::RouteNavigation {
            unchecked: false,
            frame: "main".to_owned(),
            initial_loader: "initial".to_owned(),
            initial_url: "https://example.test/source".into(),
            expected: EXPECTED.to_owned(),
            scripted_route: super::super::ScriptedRoute::Unseen,
            direct_get: super::super::DirectGet::Waiting,
            anchor_requested: true,
            native_default_click: true,
            context: 1,
            binding: "binding".to_owned(),
            click_reports: 1,
            network_id: None,
            document: None,
            committed_loader: None,
            invalidated: false,
        });
        cdp.process_network_event(&pause("original"), None)?;
        cdp.process_network_event(
            &json!({"sessionId":"owned","id":cdp.next_id,"result":{}}),
            None,
        )?;
        let mut aborted = pause("original");
        aborted["params"]["responseErrorReason"] = json!("Aborted");
        cdp.process_network_event(&aborted, None)?;
        let error = cdp
            .process_network_event(
                &json!({"sessionId":"owned","id":cdp.next_id,
                        "error":{"code":-32602,"message":"Invalid InterceptionId."}}),
                None,
            )
            .unwrap_err();
        let error = at_browser_stage("action_settlement", "network_settlement_failed", error);
        let mut page = MatrixPage {
            cdp,
            session: "owned".to_owned(),
            origin: ORIGIN.to_owned(),
            world: None,
            world_loader: None,
            #[cfg(test)]
            sequential_input_ui: false,
            watch_input: false,
            input_window: None,
            observed_url: format!("{ORIGIN}/"),
            observed_choices: Vec::new(),
            navigation_goal: String::new(),
            task_scope: true,
            background_focus_emulation_unavailable: false,
            timings: MatrixPhaseTimings::default(),
            input_started: true,
            input_phase: "mouse_released",
            extraction_capture: None,
            action_approval: None,
            completed_route: true,
            reconciled_route: None,
            input_controls_used: true,
            input_release_acknowledged: false,
            strict_forms: false,
            enter_targets: Vec::new(),
            submit_targets: Vec::new(),
        };
        assert!(!page.can_reconcile_completed_route(error.as_ref()));
        assert_eq!(page.recovery_evidence().released_controls, "unknown");
        page.input_phase = "completed";
        page.input_release_acknowledged = true;
        assert!(page.can_reconcile_completed_route(error.as_ref()));
        let started = Instant::now();
        let actual = page.reconcile_completed_route(error.as_ref(), EXPECTED, &|| {
            if case == AbortedRouteCase::Cancelled || retry_cancelled.load(Ordering::Acquire) {
                Err(failure("cancelled"))
            } else {
                Ok(())
            }
        });
        if matches!(
            case,
            AbortedRouteCase::ReadyProbeLoading | AbortedRouteCase::ReadyProbeDeadline
        ) {
            let elapsed = started.elapsed();
            assert!(
                elapsed >= ROUTE_RECONCILIATION_TIMEOUT.saturating_sub(STATE_POLL * 2)
                    && elapsed < ROUTE_RECONCILIATION_TIMEOUT + Duration::from_millis(500),
                "reconciliation elapsed {elapsed:?}"
            );
        }
        if case == AbortedRouteCase::ReadyProbeLoading {
            assert!(
                ready_probes.load(Ordering::SeqCst) >= 2,
                "still-loading renderer was not observed twice: {actual:?}"
            );
        }
        let renderer_probe_timed_out = actual.as_ref().err().is_some_and(|error| {
            error
                .downcast_ref::<DiagnosedBrowserError>()
                .is_some_and(|error| {
                    error.diagnostic
                        == (BrowserDiagnostic {
                            stage: "action_reconciliation",
                            code: "cdp_command_timeout",
                        })
                        && error.cause.is::<CdpProbeTimeout>()
                })
        });
        if case == AbortedRouteCase::ReadyProbeDeadline {
            assert!(renderer_probe_timed_out, "{actual:?}");
        }
        let unmet = match actual.as_ref() {
            Ok(RouteReconciliation::Unconfirmed(prerequisite)) => Some(*prerequisite),
            _ => None,
        };
        let expected_unmet = match case {
            AbortedRouteCase::SecondReplacement => {
                Some(RouteReconciliationPrerequisite::RouteValid)
            }
            AbortedRouteCase::FrameProbeLoaderMismatch
            | AbortedRouteCase::FrameAndReadyMismatch
            | AbortedRouteCase::LoaderChangesWhileLoading => {
                Some(RouteReconciliationPrerequisite::FrameLoader)
            }
            AbortedRouteCase::ReadyProbeLoading | AbortedRouteCase::ReadyProbeDeadline
                if !renderer_probe_timed_out =>
            {
                Some(RouteReconciliationPrerequisite::RendererReady)
            }
            _ => None,
        };
        assert_eq!(unmet, expected_unmet, "{case:?}");
        if let Some(prerequisite) = unmet {
            let evidence = prerequisite.evidence();
            assert!(evidence.starts_with("browser:route_reconciliation_unmet prerequisite="));
            assert!(!evidence.contains("private"));
            assert!(!evidence.contains(ORIGIN));
            assert!(!evidence.contains(EXPECTED));
            assert_eq!(evidence.matches("prerequisite=").count(), 1);
        }
        let proof = page.recovery_evidence();
        if matches!(
            case,
            AbortedRouteCase::Replacement | AbortedRouteCase::ReadyProbeBecomesInteractive
        ) {
            assert_eq!(proof.input_completion, "acknowledged");
            assert_eq!(proof.released_controls, "acknowledged");
            assert_eq!(proof.cdp, "responsive_at_reconciliation");
            assert_eq!(proof.origin_guard, "verified_at_reconciliation");
            assert_eq!(proof.effect_correlation, "exact_native_route");
            assert_eq!(proof.route_basis, "aborted_document_replacement");
        } else {
            assert_eq!(proof.cdp, "unknown");
            assert_eq!(proof.origin_guard, "configured");
            assert_eq!(proof.effect_correlation, "unknown");
            assert_eq!(proof.route_basis, "none");
        }
        assert_eq!(
            page.reconcile_completed_route(error.as_ref(), EXPECTED, &|| Ok(()))?,
            RouteReconciliation::Unconfirmed(RouteReconciliationPrerequisite::SettlementWitness)
        );
        drop(page);
        peer.join().expect("test browser peer panicked")?;
        let expected = match case {
            AbortedRouteCase::Replacement | AbortedRouteCase::ReadyProbeBecomesInteractive => {
                Ok(true)
            }
            AbortedRouteCase::ReadyProbeLoading | AbortedRouteCase::ReadyProbeDeadline
                if renderer_probe_timed_out =>
            {
                Err("CDP probe deadline exceeded")
            }
            AbortedRouteCase::SecondReplacement
            | AbortedRouteCase::FrameProbeLoaderMismatch
            | AbortedRouteCase::ReadyProbeLoading
            | AbortedRouteCase::ReadyProbeDeadline
            | AbortedRouteCase::LoaderChangesWhileLoading
            | AbortedRouteCase::FrameAndReadyMismatch => Ok(false),
            AbortedRouteCase::Cancelled | AbortedRouteCase::CancelledWhileLoading => {
                Err("cancelled")
            }
            AbortedRouteCase::WrongBodySession | AbortedRouteCase::BodyWithoutSession => {
                Err("document response session mismatch")
            }
            AbortedRouteCase::WrongFrameProbeSession
            | AbortedRouteCase::ReadyProbeWithoutSession => Err("CDP reply session mismatch"),
            _ => Err("network settlement deadline exceeded"),
        };
        assert_eq!(
            actual
                .map(RouteReconciliation::is_confirmed)
                .map_err(|error| error.to_string()),
            expected.map_err(str::to_owned),
            "{case:?}"
        );
        Ok(())
    }

    #[test]
    fn owned_page_enable_accepts_late_ack_and_honors_cancel_and_deadline() -> BrowserResult<()> {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tungstenite::Message;

        #[derive(Clone, Copy)]
        enum Exchange {
            LateAck,
            Cancel,
            Deadline,
        }

        for exchange in [Exchange::LateAck, Exchange::Cancel, Exchange::Deadline] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
            let cancelled = Arc::new(AtomicBool::new(false));
            let trigger = Arc::clone(&cancelled);
            let peer = thread::spawn(move || -> BrowserResult<()> {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut socket = tungstenite::accept(stream)?;
                let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(request["method"], "Page.enable");
                assert_eq!(request["sessionId"], "owned");
                match exchange {
                    Exchange::LateAck => {
                        thread::sleep(COMMAND_TIMEOUT + Duration::from_millis(500));
                        socket.send(Message::Text(
                            json!({"id":request["id"],"result":{}}).to_string().into(),
                        ))?;
                    }
                    Exchange::Cancel => trigger.store(true, Ordering::Release),
                    Exchange::Deadline => {}
                }
                assert!(matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
                Ok(())
            });
            let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(9))?;
            if matches!(exchange, Exchange::Deadline) {
                cdp.deadline = Instant::now() + Duration::from_millis(200);
            }
            let result = enable_owned_page_events(&mut cdp, "owned", &|| {
                if cancelled.load(Ordering::Acquire) {
                    return Err(failure("cancelled"));
                }
                Ok(())
            });
            drop(cdp);
            let peer_result = peer.join().expect("test WebSocket peer panicked");
            match exchange {
                Exchange::LateAck => result?,
                Exchange::Cancel => assert_eq!(result.unwrap_err().to_string(), "cancelled"),
                Exchange::Deadline => assert!(result.unwrap_err().is::<CdpProbeTimeout>()),
            }
            peer_result?;
        }
        Ok(())
    }

    #[test]
    fn first_snapshot_failure_preserves_the_error_and_identifies_the_observation()
    -> BrowserResult<()> {
        let (result, requests) = stub_existing_navigation(
            ExistingTabPresentation::Foreground,
            None,
            json!({}),
            |page| page.snapshot(),
        )?;
        let error = result.unwrap_err();
        assert_eq!(error.to_string(), "main frame missing");
        assert_eq!(
            browser_diagnostics(error.as_ref()),
            [BrowserDiagnostic {
                stage: "first_observation",
                code: "snapshot_failed"
            }]
        );
        assert_owned_tab_commands(&requests, ExistingTabPresentation::Foreground);
        assert!(
            requests
                .iter()
                .any(|request| request["method"] == "Page.getFrameTree")
        );
        assert!(
            requests
                .iter()
                .all(|request| request["method"] != "Input.dispatchMouseEvent")
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn cancelled_owned_initial_navigation_stops_before_observation() -> BrowserResult<()> {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc::channel;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/initial", listener.local_addr()?);
        let received = Arc::new(AtomicBool::new(false));
        let requested = Arc::clone(&received);
        let (stop, stopped) = channel();
        let server = thread::spawn(move || -> BrowserResult<()> {
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                if stopped.try_recv().is_ok() {
                    return Ok(());
                }
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(STATE_POLL);
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                };
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut stream = BufReader::new(stream);
                let mut request = String::new();
                stream.read_line(&mut request)?;
                if request.starts_with("GET /initial ") {
                    requested.store(true, Ordering::Release);
                    let _ = stopped.recv_timeout(Duration::from_secs(8));
                    return Ok(());
                }
            }
            Err(failure("no initial request"))
        });
        let result = run_task_scenario(
            &url,
            Duration::from_secs(8),
            &|| {
                if received.load(Ordering::Acquire) {
                    return Err(failure("cancelled"));
                }
                Ok(())
            },
            |_| -> BrowserResult<()> { panic!("a cancelled initial navigation must stop") },
        );
        let _ = stop.send(());
        server.join().expect("test HTTP listener panicked")?;
        let error = result.unwrap_err();
        assert_eq!(error.to_string(), "cancelled");
        assert_eq!(
            browser_diagnostics(error.as_ref()),
            [BrowserDiagnostic {
                stage: "initial_navigation",
                code: "cancelled"
            }]
        );
        Ok(())
    }

    fn assert_owned_tab_commands(requests: &[Value], presentation: ExistingTabPresentation) {
        let creates = requests
            .iter()
            .filter(|request| request["method"] == "Target.createTarget")
            .collect::<Vec<_>>();
        assert_eq!(creates.len(), 1);
        let expected = if presentation == ExistingTabPresentation::Background {
            json!({"url":"about:blank","background":true})
        } else {
            json!({"url":"about:blank"})
        };
        assert_eq!(creates[0]["params"], expected);
        let closes = requests
            .iter()
            .filter(|request| request["method"] == "Target.closeTarget")
            .collect::<Vec<_>>();
        assert_eq!(closes.len(), 1);
        assert_eq!(closes[0]["params"]["targetId"], "owned-task");
        assert!(requests.iter().all(|request| !matches!(
            request["method"].as_str(),
            Some("Target.activateTarget" | "Browser.close")
        )));
        for request in requests {
            if request.get("sessionId").is_some() {
                assert_eq!(request["sessionId"], "owned-session");
            }
        }
    }

    #[test]
    fn background_existing_tab_scopes_focus_and_cleanup_to_its_owned_session() -> BrowserResult<()>
    {
        let (result, requests) =
            stub_existing_run(ExistingTabPresentation::Background, None, None)?;
        assert!(!result?);
        assert_owned_tab_commands(&requests, ExistingTabPresentation::Background);
        let focus = requests
            .iter()
            .filter(|request| request["method"] == "Emulation.setFocusEmulationEnabled")
            .collect::<Vec<_>>();
        assert_eq!(focus.len(), 1);
        assert_eq!(focus[0]["sessionId"], "owned-session");
        assert_eq!(focus[0]["params"], json!({"enabled":true}));
        Ok(())
    }

    #[test]
    fn foreground_existing_tab_keeps_the_original_protocol() -> BrowserResult<()> {
        let (result, requests) =
            stub_existing_run(ExistingTabPresentation::Foreground, None, None)?;
        assert!(!result?);
        assert_owned_tab_commands(&requests, ExistingTabPresentation::Foreground);
        assert!(
            requests
                .iter()
                .all(|request| { request["method"] != "Emulation.setFocusEmulationEnabled" })
        );
        Ok(())
    }

    #[test]
    fn unsupported_focus_emulation_uses_background_without_activating_tabs() -> BrowserResult<()> {
        for code in [-32601, -32602] {
            let (result, requests) = stub_existing_run(
                ExistingTabPresentation::Background,
                Some(json!({"code":code,"message":"Synthetic unsupported command"})),
                None,
            )?;
            assert!(result?);
            assert_owned_tab_commands(&requests, ExistingTabPresentation::Background);
        }
        Ok(())
    }

    #[test]
    fn transport_failure_never_becomes_focus_emulation_fallback() -> BrowserResult<()> {
        use std::net::TcpListener;
        use tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut socket = tungstenite::accept(stream)?;
            let Message::Text(text) = socket.read()? else {
                return Err(failure("expected focus command"));
            };
            let request: Value = serde_json::from_str(&text)?;
            assert_eq!(request["method"], "Emulation.setFocusEmulationEnabled");
            assert_eq!(request["sessionId"], "owned-session");
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
        assert!(enable_background_focus(&mut cdp, "owned-session").is_err());
        drop(cdp);
        peer.join().expect("test browser peer panicked")
    }

    #[test]
    fn background_setup_and_execution_failures_still_close_only_the_task_tab() -> BrowserResult<()>
    {
        let (result, requests) = stub_existing_run(
            ExistingTabPresentation::Background,
            Some(json!({"code":-32000,"message":"Synthetic session failure"})),
            None,
        )?;
        assert!(
            result
                .err()
                .unwrap()
                .downcast_ref::<CdpProtocolError>()
                .is_some()
        );
        assert_owned_tab_commands(&requests, ExistingTabPresentation::Background);
        assert!(
            requests
                .iter()
                .all(|request| request["method"] != "Page.navigate")
        );
        for reason in ["cancelled", "budget_limit"] {
            let (result, requests) =
                stub_existing_run(ExistingTabPresentation::Background, None, Some(reason))?;
            assert_eq!(result.err().unwrap().to_string(), reason);
            assert_owned_tab_commands(&requests, ExistingTabPresentation::Background);
        }
        Ok(())
    }

    #[test]
    fn ambiguous_background_creation_is_never_retried() -> BrowserResult<()> {
        use std::net::TcpListener;
        use tungstenite::Message;

        for code in [None, Some(-32602), Some(-32000)] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
            let peer = thread::spawn(move || -> BrowserResult<Value> {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut socket = tungstenite::accept(stream)?;
                let Message::Text(text) = socket.read()? else {
                    return Err(failure("expected creation command"));
                };
                let request: Value = serde_json::from_str(&text)?;
                if let Some(code) = code {
                    socket.send(Message::Text(
                        json!({
                            "id":request["id"],
                            "error":{"code":code,"message":"Synthetic creation failure"}
                        })
                        .to_string()
                        .into(),
                    ))?;
                    assert!(socket.read().is_err(), "creation was unexpectedly retried");
                }
                Ok(request)
            });
            let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
            let result = create_existing_target(
                &mut cdp,
                ExistingTabPresentation::Background,
                &["foreign-a".to_owned()],
            );
            let expected = if code == Some(-32602) {
                "existing_chrome_background_unsupported"
            } else {
                "cleanup_unknown"
            };
            assert_eq!(result.err().unwrap().to_string(), expected);
            drop(cdp);
            let request = peer.join().expect("test browser peer panicked")?;
            assert_eq!(request["method"], "Target.createTarget");
            assert_eq!(
                request["params"],
                json!({"url":"about:blank","background":true})
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn hides_private_controls_and_refuses_a_retargeted_form() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("search")?;
        run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.snapshot()?;
            page.eval("(() => {const e=document.createElement('input');e.type='password';e.setAttribute('value','secret-test-value');document.body.prepend(e);return true})()")?;
            assert!(!page.read_public_checks(&[json!({"kind":"value","target":"input[type=password]","expected":"secret-test-value"})])?);
            assert!(!page.read_public_checks(&[
                json!({"kind":"count","target":"input[type=password]","expected":1})
            ])?);
            assert!(page.read_public_checks(&[json!({"kind":"count","target":"body:has(input[value='secret-test-value'])","expected":0})])?);
            let state = page.snapshot()?;
            assert!(!state.to_string().contains("secret-test-value"));
            assert!(
                state["choices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|choice| choice["inputType"] != "password")
            );
            let button = state["choices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|choice| choice["label"] == "Search")
                .unwrap();
            page.eval("(() => {document.querySelector('form').action='/changed-after-observation';return true})()")?;
            let error = page
                .act("click", &string_field(button, "id")?, None)
                .unwrap_err();
            assert_eq!(error.to_string(), "target semantics changed after snapshot");
            assert!(!fixture.verify()?);
            page.eval(
                "(() => {history.pushState({}, '', '/same-origin-after-snapshot');return true})()",
            )?;
            assert_eq!(
                page.read_public_checks(&[json!({"kind":"count","target":"form","expected":1})])
                    .unwrap_err()
                    .to_string(),
                "document changed before final checks"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn ui_settlement_observes_delayed_suggestions_without_repeating_input() -> BrowserResult<()> {
        for delay in [0, 50, 150, 250, 750] {
            let fixture =
                crate::matrix_fixtures::start_settle("autocomplete", Duration::from_millis(delay))?;
            run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
                let search = offered_control(&page.snapshot()?, "Search")?
                    .ok_or_else(|| failure("search control missing"))?;
                if delay == 0 {
                    let Some(probe) = page.prepare_ui_probe("fill", &search, &|| Ok(()))? else {
                        return Err(failure("expected combobox observation"));
                    };
                    let started = Instant::now();
                    let error = page
                        .wait_for_ui(probe, &|| {
                            if started.elapsed() >= Duration::from_millis(20) {
                                Err(failure("cancelled"))
                            } else {
                                Ok(())
                            }
                        })
                        .unwrap_err();
                    assert_eq!(error.to_string(), "cancelled");
                    assert!(started.elapsed() < Duration::from_millis(150));
                    assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());
                }
                page.act("fill", &search, Some("orbital"))?;
                let deadline = Instant::now() + Duration::from_secs(3);
                let suggestion = loop {
                    if let Some(suggestion) =
                        offered_control(&page.snapshot()?, "Orbital mechanics")?
                    {
                        break suggestion;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "missing suggestion at {delay} ms"
                    );
                };
                page.act("click", &suggestion, None)?;
                page.snapshot()?;
                assert!(page.read_public_checks(&[json!({
                    "kind":"text","target":"#status","expected":"Selected: Orbital mechanics"
                })])?);
                let oracle = fixture.oracle()?;
                assert_eq!(oracle["observed"], oracle["expected"]);
                assert_eq!(oracle["success"], true);
                Ok(())
            })?;
        }
        Ok(())
    }

    fn offered_control(snapshot: &Value, label: &str) -> BrowserResult<Option<String>> {
        snapshot["choices"]
            .as_array()
            .and_then(|choices| choices.iter().find(|choice| choice["label"] == label))
            .map(|choice| string_field(choice, "id"))
            .transpose()
    }

    fn install_t15_form(page: &mut MatrixPage, selected: bool) -> BrowserResult<()> {
        let selected = if selected { "selected" } else { "" };
        page.cdp.evaluate(
            &format!(
                r#"(() => {{
                    document.body.innerHTML = `
                        <form id="visit">
                            <label>Entry slot<select id="slot">
                                <option value="">Choose</option>
                                <optgroup id="slots" label="Afternoon">
                                    <option value="before">11:45</option>
                                    <option value="after" {selected}>12:30</option>
                                    <option value="late">13:00</option>
                                </optgroup>
                            </select></label>
                            <label><input id="access" type="checkbox" checked>Step-free access</label>
                            <label>Visitor<input id="visitor" value="Ada"></label>
                            <button id="save">Save visit</button>
                        </form>
                        <form id="other"></form>`;
                    let recorded = Promise.resolve();
                    const record = (name, value) => recorded = recorded.then(() => fetch('events', {{
                        method: 'POST', body: JSON.stringify({{name, value}})
                    }}));
                    document.querySelector('#slot').addEventListener('input', event => record('input', event.target.value));
                    document.querySelector('#slot').addEventListener('change', event => record('change', event.target.value));
                    document.querySelector('#visit').addEventListener('submit', event => {{
                        event.preventDefault();
                        record('submit', document.querySelector('#slot').value);
                    }});
                    return true;
                }})()"#
            ),
            &page.session,
        )?;
        Ok(())
    }

    fn install_t15_controls(page: &mut MatrixPage) -> BrowserResult<()> {
        page.cdp.evaluate(
            r#"(() => {
                document.body.innerHTML = `
                    <label>Destination<input id="destination" value="Lisbon"></label>
                    <label>Stay category<select id="category"><option value="standard">Standard</option>
                        <option value="design" selected>Design</option></select></label>
                    <label><input id="cancel" type="checkbox" checked>Free cancellation</label>
                    <button id="search">Find stays</button>`;
                document.documentElement.dataset.searches = '0';
                document.querySelector('#search').addEventListener('click', () => {
                    document.documentElement.dataset.searches = String(
                        Number(document.documentElement.dataset.searches) + 1);
                });
                return true;
            })()"#,
            &page.session,
        )?;
        Ok(())
    }

    fn t15_controls_precondition(snapshot: &Value) -> ActionPrecondition {
        ActionPrecondition::Controls(snapshot["choices"].as_array().unwrap().clone())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn t15_ordering_controls_guard_select_and_native_submit() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            let original = page.snapshot()?;
            let ordering_controls = |snapshot: &Value| {
                ["Sort order", "Apply order"].map(|label| {
                    snapshot["choices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|choice| choice["label"] == label)
                        .unwrap()
                        .clone()
                })
            };
            let original_controls = ordering_controls(&original);
            page.cdp.evaluate(
                "(() => {const prior=document.createElement('form');prior.id='prior';prior.innerHTML='<label>Other<input></label>';document.body.prepend(prior);return true})()",
                &page.session,
            )?;
            let renumbered = ordering_controls(&page.snapshot()?);
            for (before, after) in original_controls.iter().zip(&renumbered) {
                assert_eq!(before["id"], after["id"]);
                assert_eq!(before["nativeFormId"], after["nativeFormId"]);
                assert_ne!(before["formOwner"], after["formOwner"]);
            }
            page.cdp.evaluate(
                "(() => {document.querySelector('#prior').remove();const old=document.querySelector('form');const next=old.cloneNode(false);old.replaceWith(next);next.append(...old.childNodes);return true})()",
                &page.session,
            )?;
            let reassociated = ordering_controls(&page.snapshot()?);
            for (before, after) in original_controls.iter().zip(&reassociated) {
                assert_eq!(before["id"], after["id"]);
                assert_eq!(before["formOwner"], after["formOwner"]);
                assert_ne!(before["nativeFormId"], after["nativeFormId"]);
            }
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Sort order")?.unwrap();
            let condition = t15_controls_precondition(&snapshot);
            page.cdp.evaluate(
                "document.querySelector('option[value=newest]').textContent='Different';true",
                &page.session,
            )?;
            let error = page
                .act_guarded_with_precondition(
                    "select",
                    &target,
                    Some("newest"),
                    None,
                    Some(&condition),
                    &|| Ok(()),
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "target semantics changed after snapshot");
            assert!(!page.input_started());
            assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());

            page.cdp.evaluate(
                "document.querySelector('option[value=newest]').textContent='Newest first';true",
                &page.session,
            )?;
            // Changing only the displayed native label must invalidate the
            // selection even though both textContent and value are unchanged.
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Sort order")?.unwrap();
            let condition = t15_controls_precondition(&snapshot);
            page.eval(
                r#"(() => {
                const select = document.querySelector('#sort');
                select.dataset.events = '0';
                for (const event of ['input', 'change'])
                    select.addEventListener(event, () => select.dataset.events++);
                select.querySelector('option[value=newest]').label = 'Different';
                return true;
            })()"#,
            )?;
            let error = page
                .act_guarded_with_precondition(
                    "select",
                    &target,
                    Some("newest"),
                    None,
                    Some(&condition),
                    &|| Ok(()),
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "target semantics changed after snapshot");
            assert!(!page.input_started());
            assert_eq!(
                page.eval("document.querySelector('#sort').dataset.events")?,
                "0"
            );
            let relabeled = ordering_controls(&page.snapshot()?);
            assert!(
                relabeled[0]["options"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|option| option["value"] == "newest" && option["label"] == "Different")
            );
            // HTML uses the option's text when the label is empty or absent.
            for mutation in ["setAttribute('label', '')", "removeAttribute('label')"] {
                page.eval(&format!(
                    "document.querySelector('option[value=newest]').{mutation}; true"
                ))?;
                let controls = ordering_controls(&page.snapshot()?);
                assert!(
                    controls[0]["options"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|option| {
                            option["value"] == "newest" && option["label"] == "Newest first"
                        }),
                    "{mutation}"
                );
            }

            // The native value setter would select the first duplicate even
            // when that option is disabled and the intended one is enabled.
            page.eval(
                r#"(() => {
                const duplicate = new Option('Different','newest');
                duplicate.disabled = true;
                duplicate.id = 'duplicate';
                document.querySelector('#sort').prepend(duplicate);
                return true;
            })()"#,
            )?;
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Sort order")?.unwrap();
            for check in [None, Some(t15_controls_precondition(&snapshot))] {
                let result = page.act_guarded_with_precondition(
                    "select",
                    &target,
                    Some("newest"),
                    None,
                    check.as_ref(),
                    &|| Ok(()),
                );
                assert!(result.is_err());
                assert!(!page.input_started());
                assert_eq!(
                    page.eval("document.querySelector('#sort').dataset.events")?,
                    "0"
                );
            }
            page.eval("document.querySelector('#duplicate').remove();true")?;
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Sort order")?.unwrap();
            let condition = t15_controls_precondition(&snapshot);
            page.act_guarded_with_precondition(
                "select",
                &target,
                Some("newest"),
                None,
                Some(&condition),
                &|| Ok(()),
            )?;
            assert_eq!(
                page.eval("document.querySelector('#sort').value")?,
                "newest"
            );
            assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());

            let snapshot = page.snapshot()?;
            let submit = offered_control(&snapshot, "Apply order")?.unwrap();
            let condition = t15_controls_precondition(&snapshot);
            page.cdp.evaluate(
                "document.querySelector('button').addEventListener('mousedown',()=>{document.querySelector('#sort').value='oldest'},{once:true});true",
                &page.session,
            )?;
            let error = page
                .act_guarded_with_precondition(
                    "submit",
                    &submit,
                    None,
                    None,
                    Some(&condition),
                    &|| Ok(()),
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "target semantics changed after snapshot");
            assert!(page.input_started());
            assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());

            page.cdp.evaluate(
                "document.querySelector('#sort').value='newest';true",
                &page.session,
            )?;
            let snapshot = page.snapshot()?;
            let submit = offered_control(&snapshot, "Apply order")?.unwrap();
            let condition = t15_controls_precondition(&snapshot);
            page.act_guarded_with_precondition(
                "submit",
                &submit,
                None,
                None,
                Some(&condition),
                &|| Ok(()),
            )?;
            page.snapshot()?;
            assert_eq!(
                fixture.oracle()?["observed"],
                json!([{"name":"sort","query":null,"order":"newest"}])
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn t15_hotel_controls_precondition_survives_approval_refresh() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("hotel")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            for mutation in [
                "document.querySelector('#destination').value = 'Porto'",
                "document.querySelector('#destination').readOnly = true",
                "document.querySelector('#category').value = 'standard'",
                "document.querySelector('option[value=design]').textContent = 'Other'",
                "document.querySelector('#category').add(new Option('Other', 'other'))",
                "document.querySelector('#cancel').checked = false",
                "document.querySelector('#cancel').disabled = true",
                "document.querySelector('#destination').replaceWith(document.querySelector('#destination').cloneNode(true))",
                "const field = document.querySelector('#destination'); const wrapper = document.createElement('span'); field.replaceWith(wrapper); wrapper.append(field)",
            ] {
                install_t15_controls(page)?;
                let snapshot = page.snapshot()?;
                let target = offered_control(&snapshot, "Find stays")?.unwrap();
                let precondition = t15_controls_precondition(&snapshot);
                let approval = page
                    .capture_action_approval_with_precondition(
                        "click",
                        &target,
                        None,
                        Some(&precondition),
                        &|| Ok(()),
                    )?
                    .unwrap();
                page.cdp.evaluate(
                    &format!("(() => {{ {mutation}; return true }})()"),
                    &page.session,
                )?;
                page.revalidate_action_approval(&approval, None, &|| Ok(()))?;
                let error = page
                    .act_guarded_with_precondition(
                        "click",
                        &target,
                        None,
                        None,
                        Some(&precondition),
                        &|| Ok(()),
                    )
                    .unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "target semantics changed after snapshot",
                    "{mutation}"
                );
                assert!(!page.input_started(), "{mutation}");
                assert_eq!(page.eval("document.documentElement.dataset.searches")?, "0");
            }
            install_t15_controls(page)?;
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Find stays")?.unwrap();
            let precondition = t15_controls_precondition(&snapshot);
            let approval = page
                .capture_action_approval_with_precondition(
                    "click",
                    &target,
                    None,
                    Some(&precondition),
                    &|| Ok(()),
                )?
                .unwrap();
            page.revalidate_action_approval(&approval, None, &|| Ok(()))?;
            page.act_guarded_with_precondition(
                "click",
                &target,
                None,
                None,
                Some(&precondition),
                &|| Ok(()),
            )?;
            assert_eq!(page.eval("document.documentElement.dataset.searches")?, "1");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn t15_hotel_controls_precondition_rechecks_after_hover() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("hotel")?;
        run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
            install_t15_controls(page)?;
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Find stays")?.unwrap();
            let precondition = t15_controls_precondition(&snapshot);
            page.cdp.evaluate(
                "document.querySelector('#search').addEventListener('mouseover', () => { document.querySelector('#category').value = 'standard' }, {once:true}); true",
                &page.session,
            )?;
            let error = page
                .act_guarded_with_precondition(
                    "click",
                    &target,
                    None,
                    None,
                    Some(&precondition),
                    &|| Ok(()),
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "target semantics changed after snapshot");
            assert!(page.input_started());
            assert_eq!(page.input_phase(), "before_mouse_move");
            assert_eq!(page.eval("document.documentElement.dataset.searches")?, "0");
            Ok(())
        })
    }

    fn t15_form_precondition(snapshot: &Value, expected_value: &str) -> FormActionPrecondition {
        let choices = snapshot["choices"].as_array().unwrap();
        let select = choices
            .iter()
            .find(|choice| choice["label"] == "Entry slot")
            .unwrap();
        let checkbox = choices
            .iter()
            .find(|choice| choice["label"] == "Step-free access")
            .unwrap();
        FormActionPrecondition {
            native_form_id: select["nativeFormId"].as_u64().unwrap(),
            select_target: select["id"].as_str().unwrap().to_owned(),
            options: select["options"].clone(),
            expected_value: expected_value.to_owned(),
            checkbox_target: checkbox["id"].as_str().unwrap().to_owned(),
        }
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn t15_u13_live_option_precondition() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("hotel")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            for mutation in [
                "document.querySelector('#slots').disabled = true",
                "document.querySelector('option[value=after]').textContent = '12:45'",
                "document.querySelector('#slot').add(new Option('12:15', 'earlier'))",
                "document.querySelector('#slot').setAttribute('form', 'other')",
                "document.querySelector('#access').setAttribute('form', 'other')",
            ] {
                install_t15_form(page, false)?;
                let snapshot = page.snapshot()?;
                let precondition = t15_form_precondition(&snapshot, "after");
                page.eval(&format!("(() => {{ {mutation}; return true }})()"))?;
                let error = page
                    .act_guarded_with_precondition(
                        "select",
                        &precondition.select_target,
                        Some("after"),
                        None,
                        Some(&ActionPrecondition::Form(precondition.clone())),
                        &|| Ok(()),
                    )
                    .unwrap_err();
                assert_eq!(error.to_string(), "target semantics changed after snapshot");
                assert!(!page.input_started());
                assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());
            }
            install_t15_form(page, false)?;
            let snapshot = page.snapshot()?;
            let precondition = t15_form_precondition(&snapshot, "after");
            page.eval(
                "(() => {const observe=globalThis.__matrixSelectOptions;let reads=0;globalThis.__matrixSelectOptions=element=>{if(++reads===2)document.querySelector('#slots').disabled=true;return observe(element)};return true})()",
            )?;
            let error = page
                .act_guarded_with_precondition(
                    "select",
                    &precondition.select_target,
                    Some("after"),
                    None,
                    Some(&ActionPrecondition::Form(precondition.clone())),
                    &|| Ok(()),
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "target semantics changed after snapshot");
            assert!(!page.input_started());
            assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());

            install_t15_form(page, false)?;
            page.eval("document.querySelector('#access').checked=false;true")?;
            let snapshot = page.snapshot()?;
            let precondition = t15_form_precondition(&snapshot, "after");
            page.act_guarded_with_precondition(
                "select",
                &precondition.select_target,
                Some("after"),
                None,
                Some(&ActionPrecondition::Form(precondition.clone())),
                &|| Ok(()),
            )?;
            assert_eq!(page.eval("document.querySelector('#slot').value")?, "after");
            assert_eq!(
                fixture.oracle()?["observed"],
                json!([{"name":"input","value":"after"}, {"name":"change","value":"after"}])
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn t15_u18_submit_precondition() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("hotel")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            for mutation in [
                "document.querySelector('#access').checked = false",
                "document.querySelector('#slot').value = 'late'",
                "document.querySelector('#slot').add(new Option('12:15', 'earlier'))",
                "document.querySelector('#access').setAttribute('form', 'other')",
            ] {
                install_t15_form(page, true)?;
                let snapshot = page.snapshot()?;
                let precondition = t15_form_precondition(&snapshot, "after");
                let target = offered_control(&snapshot, "Save visit")?.unwrap();
                page.eval(&format!("(() => {{ {mutation}; return true }})()"))?;
                let error = page
                    .act_guarded_with_precondition(
                        "submit",
                        &target,
                        None,
                        None,
                        Some(&ActionPrecondition::Form(precondition.clone())),
                        &|| Ok(()),
                    )
                    .unwrap_err();
                assert_eq!(error.to_string(), "target semantics changed after snapshot");
                assert!(!page.input_started());
                assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());
            }
            install_t15_form(page, true)?;
            let snapshot = page.snapshot()?;
            let precondition = t15_form_precondition(&snapshot, "after");
            let target = offered_control(&snapshot, "Save visit")?.unwrap();
            page.cdp.evaluate(
                "document.querySelector('#save').addEventListener('mouseover', () => { document.querySelector('#access').checked = false }, {once:true}); true",
                &page.session,
            )?;
            assert!(
                page.act_guarded_with_precondition(
                    "submit",
                    &target,
                    None,
                    None,
                    Some(&ActionPrecondition::Form(precondition.clone())),
                    &|| Ok(()),
                )
                .is_err()
            );
            assert!(page.input_started());
            assert_eq!(page.input_phase(), "before_mouse_move");
            assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());
            assert_eq!(
                page.eval("typeof globalThis.__matrixNativeSubmitGuard")?,
                "undefined"
            );

            install_t15_form(page, true)?;
            let snapshot = page.snapshot()?;
            let precondition = t15_form_precondition(&snapshot, "after");
            let target = offered_control(&snapshot, "Save visit")?.unwrap();
            page.act_guarded_with_precondition(
                "submit",
                &target,
                None,
                None,
                Some(&ActionPrecondition::Form(precondition.clone())),
                &|| Ok(()),
            )?;
            assert_eq!(
                fixture.oracle()?["observed"],
                json!([{"name":"submit","value":"after"}])
            );
            assert_eq!(
                page.eval("typeof globalThis.__matrixNativeSubmitGuard")?,
                "undefined"
            );
            install_t15_form(page, true)?;
            let snapshot = page.snapshot()?;
            let precondition = t15_form_precondition(&snapshot, "after");
            let target = offered_control(&snapshot, "Visitor")?.unwrap();
            page.act_guarded_with_precondition(
                "enter",
                &target,
                None,
                None,
                Some(&ActionPrecondition::Form(precondition.clone())),
                &|| Ok(()),
            )?;
            assert_eq!(
                fixture.oracle()?["observed"],
                json!([{"name":"submit","value":"after"}, {"name":"submit","value":"after"}])
            );
            assert_eq!(
                page.eval("typeof globalThis.__matrixNativeSubmitGuard")?,
                "undefined"
            );
            Ok(())
        })
    }

    fn supplied_fill_focus_fixture(phase: &str) -> BrowserResult<()> {
        for tag in ["input", "textarea"] {
            let server = HttpProbe::start(None)?;
            run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
                page.snapshot()?;
                let markup = format!(
                    "<{tag} id=note aria-label=Note></{tag}><input id=other aria-label=Other value=preserved>"
                );
                page.eval(&format!(
                    r#"(() => {{
                        document.body.innerHTML = {};
                        document.documentElement.dataset.inputs = '0';
                        const note = document.querySelector('#note');
                        const other = document.querySelector('#other');
                        const phase = {};
                        if (phase === 'expand') {{
                            note.setAttribute('role', 'combobox');
                            note.setAttribute('aria-expanded', 'false');
                            note.addEventListener('focus', () => note.setAttribute('aria-expanded', 'true'));
                        }}
                        document.addEventListener('input', () => {{
                            document.documentElement.dataset.inputs = String(
                                Number(document.documentElement.dataset.inputs) + 1);
                        }});
                        if (phase === 'focus') note.addEventListener('focus', () => other.focus(), {{once:true}});
                        if (phase === 'keyup') note.addEventListener('keyup', () => other.focus(), {{once:true}});
                        if (phase === 'resize') note.addEventListener('focus', () => {{
                            note.style.width = '340px'; note.style.marginLeft = '30px';
                        }}, {{once:true}});
                        return true;
                    }})()"#,
                    serde_json::to_string(&markup)?, serde_json::to_string(phase)?
                ))?;
                let snapshot = page.snapshot()?;
                let target = offered_control(&snapshot, "Note")?
                    .ok_or_else(|| failure("native field was not offered"))?;
                let result = page.act_guarded_with_precondition(
                    "fill",
                    &target,
                    Some("supplied value"),
                    None,
                    None,
                    &|| Ok(()),
                );
                if matches!(phase, "resize" | "expand") {
                    result?;
                    if phase == "expand" {
                        assert_eq!(
                            page.eval("document.activeElement.getAttribute('aria-expanded')")?,
                            "true"
                        );
                    }
                    assert_eq!(
                        page.eval("document.querySelector('#note').value")?,
                        "supplied value"
                    );
                    assert_eq!(page.eval("document.documentElement.dataset.inputs")?, "1");
                } else {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("editable focus or target changed"),
                        "{tag} did not detect redirection on {phase}"
                    );
                    assert_eq!(page.eval("document.activeElement.id")?, "other");
                    assert_eq!(page.eval("document.querySelector('#note').value")?, "");
                    assert_eq!(page.eval("document.documentElement.dataset.inputs")?, "0");
                }
                assert_eq!(
                    page.eval("document.querySelector('#other').value")?,
                    "preserved"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn supplied_fill_rejects_focus_redirected_before_key_input() -> BrowserResult<()> {
        supplied_fill_focus_fixture("focus")
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn supplied_fill_rejects_focus_redirected_after_keyup() -> BrowserResult<()> {
        supplied_fill_focus_fixture("keyup")
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn supplied_fill_allows_native_resize_on_focus() -> BrowserResult<()> {
        supplied_fill_focus_fixture("resize")
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn supplied_fill_allows_combobox_expansion_on_focus() -> BrowserResult<()> {
        supplied_fill_focus_fixture("expand")
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn generated_fill_rechecks_focus_after_the_last_observation() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.snapshot()?;
            page.eval(
                r#"document.body.innerHTML =
                '<input id="note" aria-label="Note"><input id="other" aria-label="Other">'; true"#,
            )?;
            let snapshot = page.snapshot()?;
            let choice = snapshot["choices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|choice| choice["label"] == "Note")
                .unwrap();
            let fill = MatrixPage::generated_fill_binding(&snapshot, choice);
            // In the isolated test world, schedule a focus change immediately
            // after the post-keyup observation, before the next CDP command.
            page.eval(
                r#"addEventListener('keyup', () => {
                const focused = globalThis.__matrixHasFocus;
                globalThis.__matrixHasFocus = element => {
                    globalThis.__matrixHasFocus = focused;
                    queueMicrotask(() => document.querySelector('#other').focus());
                    return focused(element);
                };
            }, {once: true}); true"#,
            )?;
            let result = page.act_guarded_with_precondition(
                "fill",
                choice["id"].as_str().unwrap(),
                Some("generated"),
                None,
                Some(&ActionPrecondition::GeneratedFill(fill)),
                &|| Ok(()),
            );
            assert_eq!(page.eval("document.activeElement.id")?, "other");
            assert_eq!(page.eval("document.activeElement.value")?, "");
            assert!(result.is_err());
            assert!(page.input_started());
            Ok(())
        })
    }

    #[test]
    fn generated_fill_rejects_a_write_announced_during_the_final_focus_check() -> BrowserResult<()>
    {
        let (result, _) = stub_navigation_with_events(
            ExistingTabPresentation::Foreground,
            None,
            json!({}),
            None,
            |request| {
                if request["method"] != "Runtime.evaluate" || request["params"]["contextId"] != 17 {
                    return None;
                }
                Some(vec![
                    json!({"method":"Network.requestWillBeSent","sessionId":"owned-session",
                           "params":{"requestId":"save","type":"XHR",
                           "request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}),
                    json!({"id":request["id"],"result":{"result":{"value":{"editable":false,"x":2,"y":3}}}}),
                ])
            },
            |page| {
                page.track_navigation_announcements();
                page.world = Some(17);
                assert!(page.cdp.still_settled());
                let geometry = json!({"editable":false,"x":2,"y":3});
                let result = page.check_editable_focus("field", "geometry", &geometry, true);
                assert!(!page.cdp.still_settled());
                result
            },
        )?;
        assert!(result.is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn approval_identity_preserves_the_original_control_and_dispatches_once() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("click")?;
        run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
            let target = offered_control(&page.snapshot()?, "Activate")?
                .ok_or_else(|| failure("activation control missing"))?;
            let approval = page
                .capture_action_approval("click", &target, None, &|| Ok(()))?
                .ok_or_else(|| failure("approval identity missing"))?;
            page.revalidate_action_approval(&approval, None, &|| Ok(()))?;
            assert_eq!(page.input_phase(), "before_input");
            assert!(!page.input_started());
            page.act("click", &target, None)?;
            assert_eq!(page.input_phase(), "completed");
            assert!(fixture.verify()?);
            assert_eq!(fixture.oracle()?["observed"].as_array().unwrap().len(), 1);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn approval_identity_rejects_a_replaced_node_and_same_url_reload() -> BrowserResult<()> {
        for reload in [false, true] {
            let fixture = crate::matrix_fixtures::start("click")?;
            run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
                let target = offered_control(&page.snapshot()?, "Activate")?
                    .ok_or_else(|| failure("activation control missing"))?;
                let approval = page
                    .capture_action_approval("click", &target, None, &|| Ok(()))?
                    .ok_or_else(|| failure("approval identity missing"))?;
                if reload {
                    page.cdp
                        .call("Page.reload", json!({}), Some(&page.session))?;
                } else {
                    page.eval("(() => {const e=document.querySelector('#activate');e.replaceWith(e.cloneNode(true));return true})()")?;
                }
                let error = page
                    .revalidate_action_approval(&approval, None, &|| Ok(()))
                    .unwrap_err();
                assert_eq!(
                    error.to_string(),
                    if reload {
                        "document changed before input"
                    } else {
                        "target semantics changed after snapshot"
                    }
                );
                assert_eq!(
                    browser_diagnostics(error.as_ref())[0].stage,
                    "action_approval"
                );
                assert!(!page.input_started());
                assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());
                assert!(page.action_approval.is_none());
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn approval_identity_rejects_replacement_after_revalidation_and_after_hover()
    -> BrowserResult<()> {
        for on_hover in [false, true] {
            let fixture = crate::matrix_fixtures::start("click")?;
            run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
                let target = offered_control(&page.snapshot()?, "Activate")?
                    .ok_or_else(|| failure("activation control missing"))?;
                let approval = page
                    .capture_action_approval("click", &target, None, &|| Ok(()))?
                    .ok_or_else(|| failure("approval identity missing"))?;
                page.revalidate_action_approval(&approval, None, &|| Ok(()))?;
                let change = if on_hover {
                    "(() => {const e=document.querySelector('#activate');e.addEventListener('mouseover',()=>e.replaceWith(e.cloneNode(true)),{once:true});return true})()"
                } else {
                    "(() => {const e=document.querySelector('#activate');e.replaceWith(e.cloneNode(true));return true})()"
                };
                page.eval(change)?;
                assert!(page.act("click", &target, None).is_err());
                assert_eq!(page.input_started(), on_hover);
                assert_eq!(
                    page.input_phase(),
                    if on_hover {
                        "before_mouse_move"
                    } else {
                        "before_input"
                    }
                );
                assert!(fixture.oracle()?["observed"].as_array().unwrap().is_empty());
                assert!(page.action_approval.is_none());
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn snapshot_distinguishes_checkbox_form_owners_and_external_controls() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("navigate")?;
        run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.cdp.evaluate(
                r#"(() => {
                document.body.innerHTML = `
                  <form id="first" action="/save"><button>Save first</button></form>
                  <form id="second" action="/save">
                    <label>Second option <input type="checkbox"></label>
                    <button>Save second</button>
                  </form>
                  <label>External option <input id="external" form="first" type="checkbox"></label>
                  <label>Unowned option <input type="checkbox"></label>
                  <input form="first" type="checkbox" aria-label="Disabled option" disabled>
                  <input form="first" type="checkbox" aria-label="Hidden option" hidden>
                  <input form="first" type="password" aria-label="Private control">
                `;
                return true;
            })()"#,
                &page.session,
            )?;
            for expected in ["false", "true"] {
                let snapshot = page.snapshot()?;
                let choices = snapshot["choices"].as_array().unwrap();
                let find = |label: &str| choices.iter().find(|choice| choice["label"] == label);
                let first = find("Save first").unwrap()["formOwner"].as_u64().unwrap();
                let second = find("Save second").unwrap()["formOwner"].as_u64().unwrap();
                assert_ne!(first, second);
                let external = find("External option").unwrap();
                assert_eq!(external["formOwner"], first);
                assert_eq!(external["current"], expected);
                assert_eq!(find("Second option").unwrap()["formOwner"], second);
                assert_eq!(find("Second option").unwrap()["current"], "false");
                assert!(find("Unowned option").unwrap().get("formOwner").is_none());
                for excluded in ["Disabled option", "Hidden option", "Private control"] {
                    assert!(find(excluded).is_none());
                }
                if expected == "false" {
                    page.act("click", external["id"].as_str().unwrap(), None)?;
                }
            }
            for change in [
                "const form = document.querySelector('#first'); form.replaceWith(form.cloneNode(true))",
                "document.querySelector('#external').setAttribute('form', 'second')",
                "document.querySelector('#external').removeAttribute('form')",
                "document.querySelector('#external').setAttribute('form', 'second')",
            ] {
                let stale = offered_control(&page.snapshot()?, "External option")?.unwrap();
                page.eval(&format!("(() => {{ {change}; return true }})()"))?;
                let error = page.act("click", &stale, None).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "target became stale, obscured or offscreen"
                );
                assert!(!page.input_started());
            }
            let fresh = page.snapshot()?;
            let choices = fresh["choices"].as_array().unwrap();
            let external = choices
                .iter()
                .find(|c| c["label"] == "External option")
                .unwrap();
            let submit = choices
                .iter()
                .find(|c| c["label"] == "Save second")
                .unwrap();
            assert_eq!(external["formOwner"], submit["formOwner"]);
            assert_eq!(external["current"], "true");
            page.act("click", external["id"].as_str().unwrap(), None)?;
            assert_eq!(
                page.eval("document.querySelector('#external').checked")?,
                false
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn observes_accessible_names_and_viewport_text_and_guards_new_controls() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_settle("counter", Duration::ZERO)?;
        run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.snapshot()?;
            let markup = r#"
                <p>Upper viewport marker</p>
                <span id="account">Account</span> <span id="options">Options</span>
                <span id="secret" hidden>Hidden label canary</span>
                <span id="loop" aria-labelledby="loop">Cycle fallback</span>
                <button role="tab" aria-labelledby="account options secret" id="tab">Old name</button>
                <button role="menuitem" aria-labelledby="loop">Cycle item</button>
                <div role="switch" aria-checked="false" id="switch">Switch setting</div>
                <label for="native"><input id="native" type="checkbox">Native setting</label>
                <div aria-label="Note" contenteditable="true" id="note"
                    style="width:270px;min-height:40px;border:1px solid"></div>
                <div hidden><button role="menuitem">Hidden control canary</button></div>
                <p style="margin-top:130vh">Lower viewport marker</p>
            "#;
            page.cdp.evaluate(
                &format!(
                    r##"(() => {{
                        document.body.innerHTML = {};
                        const record = async () => {{
                            const response = await fetch("increment", {{
                                method:"POST", body:"",
                                headers:{{"Content-Type":"application/x-www-form-urlencoded"}}
                            }});
                            await response.json();
                        }};
                        document.querySelector("#tab").addEventListener("click", record);
                        document.querySelector("#note").addEventListener("input", record);
                        return true;
                    }})()"##,
                    serde_json::to_string(markup)?
                ),
                &page.session,
            )?;
            let first = page.snapshot()?;
            let text = first["text"].as_str().unwrap();
            assert!(text.contains("Upper viewport marker"));
            assert!(!text.contains("Lower viewport marker"));
            assert!(!text.contains("Hidden label canary"));
            assert!(!text.contains("Hidden control canary"));
            assert!(offered_control(&first, "Hidden control canary")?.is_none());
            assert!(offered_control(&first, "Account Options")?.is_some());
            assert!(offered_control(&first, "Cycle fallback")?.is_some());
            assert!(offered_control(&first, "Native setting")?.is_some());
            let switch = offered_control(&first, "Switch setting")?
                .ok_or_else(|| failure("ARIA switch was not offered"))?;
            page.eval(
                "document.querySelector('#switch').setAttribute('aria-checked','true');true",
            )?;
            assert!(page.act("click", &switch, None).is_err());
            assert_eq!(fixture.oracle()?["counter"], 0);

            let note = offered_control(&page.snapshot()?, "Note")?
                .ok_or_else(|| failure("editable control was not offered"))?;
            page.act("fill", &note, Some("Draft note")).map_err(|error| {
                let count = fixture.oracle().ok().map(|oracle| oracle["counter"].clone());
                failure(format!(
                    "filling editable fixture: {error} (server count {count:?}, pending requests {})",
                    page.cdp.pending_network.len()
                ))
            })?;
            let snapshot = page.snapshot()?;
            assert!(page.read_public_checks(&[json!({
                "kind":"text","target":"#note","expected":"Draft note"
            })])?);
            let tab = offered_control(&snapshot, "Account Options")?
                .ok_or_else(|| failure("ARIA tab was not offered"))?;
            page.act("click", &tab, None)
                .map_err(|error| failure(format!("activating ARIA tab fixture: {error}")))?;
            assert_eq!(fixture.oracle()?["counter"], 2);

            page.snapshot()?;
            page.act("scroll", "down", None)?;
            page.act("scroll", "down", None)?;
            let scrolled = page.snapshot()?;
            let text = scrolled["text"].as_str().unwrap();
            assert!(text.contains("Lower viewport marker"));
            assert!(!text.contains("Upper viewport marker"));
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn open_shadow_controls_keep_their_host_and_slot_identity_before_input() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_settle("counter", Duration::ZERO)?;
        run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
            let setup = r##"(() => {
                document.body.innerHTML = '<div id="outer"></div><div id="closed"></div>'
                    + '<div id="private" autocomplete="cc-number"></div>'
                    + '<div id="wrapped" role="button" aria-label="Wrapped host" style="width:160px;height:38px"></div>';
                const record = async () => {
                    const response = await fetch("increment", {
                        method:"POST", body:"",
                        headers:{"Content-Type":"application/x-www-form-urlencoded"}
                    });
                    await response.json();
                };
                const top = document.querySelector("#outer").attachShadow({mode:"open"});
                top.innerHTML = '<p>Shadow viewport marker</p><div id="inner">'
                    + '<button slot="first">Slotted action</button></div>';
                const host = top.querySelector("#inner");
                const root = host.attachShadow({mode:"open"});
                root.innerHTML = '<p id="caption">Nested action</p>'
                    + '<button aria-labelledby="caption" id="nested">Local label</button>'
                    + '<slot name="first"></slot><p>Slot boundary</p><slot name="second"></slot>'
                    + '<div contenteditable="plaintext-only" aria-label="Shadow note"'
                    + ' style="width:220px;min-height:24px;border:1px solid"></div>';
                root.querySelector("#nested").addEventListener("click", record);
                host.querySelector("button").addEventListener("click", record);
                root.querySelector("[contenteditable]").addEventListener("input", record);
                document.querySelector("#closed").attachShadow({mode:"closed"}).innerHTML =
                    '<button>Closed shadow canary</button>';
                document.querySelector("#private").attachShadow({mode:"open"}).innerHTML =
                    '<button>Private shadow canary</button>';
                document.querySelector("#wrapped").attachShadow({mode:"open"}).innerHTML =
                    '<button style="width:100%;height:100%">Wrapped action</button>';
                return true;
            })()"##;
            page.cdp.evaluate(setup, &page.session)?;
            let initial = page.snapshot()?;
            let text = initial["text"].as_str().unwrap();
            assert!(text.contains("Shadow viewport marker"));
            assert!(!text.contains("Closed shadow canary"));
            assert!(!text.contains("Private shadow canary"));
            assert!(offered_control(&initial, "Closed shadow canary")?.is_none());
            assert!(offered_control(&initial, "Private shadow canary")?.is_none());
            assert!(offered_control(&initial, "Wrapped host")?.is_none());
            assert!(offered_control(&initial, "Wrapped action")?.is_some());
            let nested = offered_control(&initial, "Nested action")?
                .ok_or_else(|| failure("nested shadow button missing"))?;
            let slotted = offered_control(&initial, "Slotted action")?
                .ok_or_else(|| failure("assigned slot button missing"))?;
            assert_eq!(
                initial["choices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|choice| choice["label"] == "Slotted action")
                    .count(),
                1
            );
            page.eval(
                r##"(() => {
                const overlay = document.createElement("div");
                overlay.id = "cover";
                overlay.style = "position:fixed;inset:0;z-index:999;background:white";
                document.body.append(overlay);
                return true;
            })()"##,
            )?;
            assert!(page.act("click", &nested, None).is_err());
            page.eval(r##"document.querySelector("#cover").remove(); true"##)?;
            page.eval(
                r##"document.querySelector("#outer").shadowRoot.querySelector("#inner")
                .querySelector("button").slot = "second"; true"##,
            )?;
            assert!(page.act("click", &slotted, None).is_err());
            assert_eq!(fixture.oracle()?["counter"], 0);

            for (operation, label, value) in [
                ("click", "Nested action", None),
                ("click", "Slotted action", None),
                ("fill", "Shadow note", Some("Draft")),
            ] {
                let id = offered_control(&page.snapshot()?, label)?
                    .ok_or_else(|| failure(format!("shadow choice missing: {label}")))?;
                page.act(operation, &id, value)?;
            }
            assert_eq!(fixture.oracle()?["counter"], 3);
            assert_eq!(
                page.eval(
                    r##"document.querySelector("#outer").shadowRoot.querySelector("#inner")
                    .shadowRoot.querySelector("[contenteditable]").textContent"##
                )?,
                "Draft"
            );

            let before_replacement = page.snapshot()?;
            let old = offered_control(&before_replacement, "Nested action")?
                .ok_or_else(|| failure("shadow button missing before host replacement"))?;
            page.eval(r##"(() => {
                const old = document.querySelector("#outer");
                const replacement = document.createElement("div");
                replacement.id = old.id;
                replacement.attachShadow({mode:"open"}).innerHTML = "<button>Nested action</button>";
                old.replaceWith(replacement);
                return true;
            })()"##)?;
            assert!(page.act("click", &old, None).is_err());
            let fresh = offered_control(&page.snapshot()?, "Nested action")?
                .ok_or_else(|| failure("replacement missing from a fresh snapshot"))?;
            assert_ne!(old, fresh);
            assert!(page.act("click", &old, None).is_err());
            assert_eq!(fixture.oracle()?["counter"], 3);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn matrix_fixture_labels_and_native_form_actions() -> BrowserResult<()> {
        for case in ["search", "hotel", "profile_form"] {
            let fixture = crate::matrix_fixtures::start(case)?;
            run_scenario(&fixture.url, Duration::from_secs(15), |page| {
                let values = fixture
                    .values
                    .as_object()
                    .ok_or_else(|| failure("values missing"))?;
                for (label, value) in values {
                    let state = page.snapshot()?;
                    let choice = state["choices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|choice| choice["operation"] == "fill" && choice["label"] == *label)
                        .ok_or_else(|| failure(format!("{case}: no fill choice for {label}")))?;
                    page.act("fill", &string_field(choice, "id")?, value.as_str())?;
                    let after = page.snapshot()?;
                    assert!(
                        after["choices"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|choice| choice["label"] == *label && choice["current"] == *value)
                    );
                }
                if case == "profile_form" {
                    let state = page.snapshot()?;
                    let select = state["choices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|choice| choice["label"] == "Delivery")
                        .unwrap();
                    page.act("select", &string_field(select, "id")?, Some("Express"))?;
                }
                if case != "hotel" {
                    let state = page.snapshot()?;
                    let label = if case == "search" {
                        "Search"
                    } else {
                        "Confirm profile"
                    };
                    let button = state["choices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|choice| choice["label"] == label)
                        .unwrap();
                    page.act("click", &string_field(button, "id")?, None)?;
                    let deadline = Instant::now() + Duration::from_secs(2);
                    loop {
                        let checks = fixture
                            .checks
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|check| page.read_check(check))
                            .collect::<BrowserResult<Vec<_>>>()?;
                        if checks.into_iter().all(|passed| passed) && fixture.verify()? {
                            break;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "{case}: fixture did not acknowledge input before deadline"
                        );
                        thread::sleep(Duration::from_millis(20));
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn matrix_snapshot_input_and_checks_use_native_cdp() -> BrowserResult<()> {
        let fixture = CounterServer::start()?;
        run_scenario(&fixture.url, Duration::from_secs(15), |page| {
            let state = page.snapshot()?;
            let button = state["choices"]
                .as_array()
                .and_then(|choices| choices.iter().find(|choice| choice["label"] == "inc"))
                .ok_or_else(|| failure("counter button missing from snapshot"))?;
            let target = string_field(button, "id")?;
            assert!(page.act("click", "absent", None).is_err());
            assert!(page.read_check(&json!({"type":"text_equals","target":"#count","value":"0"}))?);
            page.snapshot()?;
            page.act("click", &target, None)?;
            assert!(page.read_check(&json!({"type":"text_equals","target":"#count","value":"1"}))?);
            assert!(page.read_check(&json!({"type":"url_equals","value":fixture.url}))?);
            assert!(page.read_public_checks(&[
                json!({"kind":"text","target":"#count","expected":"1"}),
                json!({"kind":"count","target":"#count,#inc","expected":2})
            ])?);
            assert!(!page.read_public_checks(&[
                json!({"kind":"text","target":"#count,#inc","expected":"1"})
            ])?);
            let original = page.eval("({width:innerWidth,height:innerHeight})")?;
            let geometry = page.inspect_geometry(390, 844)?;
            assert_eq!(geometry["viewport"], json!({"width":390,"height":844}));
            assert!(geometry["nodes"].as_array().unwrap().len() <= 256);
            assert_eq!(
                page.eval("({width:innerWidth,height:innerHeight})")?,
                original
            );
            assert!(page.check_url("https://example.org/").is_err());
            Ok(())
        })
    }
    #[test]
    fn devtools_file_parser_rejects_remote_or_ambiguous_endpoints() {
        assert_eq!(
            parse_devtools_file(b"9222\n/devtools/browser/abc-123\n").unwrap(),
            "ws://127.0.0.1:9222/devtools/browser/abc-123"
        );
        for bytes in [
            b"0\n/devtools/browser/abc".as_slice(),
            b"09222\n/devtools/browser/abc",
            b"9222\n/devtools/page/abc",
            b"9222\n/devtools/browser/abc?x=1",
            b"9222\n/devtools/browser/abc\n\n",
            b"9222\r\n/devtools/browser/abc",
        ] {
            assert!(parse_devtools_file(bytes).is_err());
        }
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn existing_mode_preserves_foreign_tab_and_browser_after_owned_click() -> BrowserResult<()> {
        let fixture = CounterServer::start()?;
        let mut chrome = OwnedChrome::launch()?;
        let result = (|| {
            let endpoint = chrome.debugging_endpoint(Instant::now() + Duration::from_secs(15))?;
            assert_eq!(
                read_devtools_file(&chrome.profile.join("DevToolsActivePort"))?,
                endpoint
            );
            let mut foreign = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(30))?;
            let target = foreign.call("Target.createTarget", json!({"url":"about:blank"}), None)?;
            let foreign_id = string_field(&target, "targetId")?;
            let attached = foreign.call(
                "Target.attachToTarget",
                json!({"targetId":foreign_id,"flatten":true}),
                None,
            )?;
            let session = string_field(&attached, "sessionId")?;
            foreign.evaluate("document.body.innerHTML='<p id=sentinel>foreign marker</p>'; document.title='untouched'",&session)?;
            assert_eq!(foreign.call("Network.setCookie",json!({"url":fixture.url,"name":"db_existing_sentinel","value":"retained","sameSite":"Lax"}),Some(&session))?["success"],true);
            foreign.call("Network.setCookie", json!({"name":"owned_test_session","value":"existing-context-marker","url":fixture.url}), Some(&session))?;
            let before = target_inventory(&mut foreign)?;
            for presentation in [
                ExistingTabPresentation::Foreground,
                ExistingTabPresentation::Background,
            ] {
                run_existing_endpoint_with_presentation(
                    &endpoint,
                    &fixture.url,
                    Duration::from_secs(15),
                    &|| Ok(()),
                    presentation,
                    |page| {
                        assert!(!page.background_focus_emulation_unavailable());
                        let snapshot = page.snapshot()?;
                        assert_eq!(
                            page.cdp.evaluate(
                                "document.cookie.includes('db_existing_sentinel=retained')",
                                &page.session
                            )?,
                            true
                        );
                        assert_eq!(
                        page.eval(
                            "document.cookie.includes('owned_test_session=existing-context-marker')"
                        )?,
                        true
                    );
                        let button = snapshot["choices"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|item| item["label"] == "inc")
                            .ok_or_else(|| failure("counter missing"))?;
                        page.act_guarded(
                            "click",
                            button["id"].as_str().unwrap(),
                            None,
                            &|| Ok(()),
                        )?;
                        assert!(page.read_check(
                            &json!({"type":"text_equals","target":"#count","value":"1"})
                        )?);
                        Ok(())
                    },
                )?;
            }
            assert!(foreign.evaluate("location.href==='about:blank' && document.title==='untouched' && document.querySelector('#sentinel').textContent==='foreign marker'",&session)?==true);
            let cookies = foreign.call(
                "Network.getCookies",
                json!({"urls":[fixture.url]}),
                Some(&session),
            )?;
            assert!(
                cookies["cookies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|cookie| cookie["name"] == "db_existing_sentinel"
                        && cookie["value"] == "retained")
            );
            let mut after = target_inventory(&mut foreign)?;
            let mut before = before;
            before.sort();
            after.sort();
            assert_eq!(before, after);
            // Browser.close is issued by the disposable test owner only.
            let _ = foreign.call("Browser.close", json!({}), None);
            Ok(())
        })();
        let cleanup = chrome.finish();
        combine_owned_cleanup(result, cleanup)
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires explicit DECISION_BROWSER_TEST_HEADED=1 and a headed Chrome display"]
    fn headed_background_task_preserves_the_selected_tab_and_existing_targets() -> BrowserResult<()>
    {
        check_headed_background_counter(enable_background_focus, false)
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires explicit DECISION_BROWSER_TEST_HEADED=1 and a headed Chrome display"]
    fn headed_background_task_fallback_preserves_the_selected_tab() -> BrowserResult<()> {
        check_headed_background_counter(|_, _| Ok(false), true)
    }

    #[cfg(target_os = "linux")]
    fn check_headed_background_counter(
        enable_focus: fn(&mut Cdp, &str) -> BrowserResult<bool>,
        fallback: bool,
    ) -> BrowserResult<()> {
        if std::env::var("DECISION_BROWSER_TEST_HEADED").as_deref() != Ok("1") {
            return Ok(());
        }
        let fixture = crate::matrix_fixtures::start("counter")?;
        let mut chrome = OwnedChrome::launch_headed()?;
        let result = (|| {
            let endpoint = chrome.debugging_endpoint(Instant::now() + Duration::from_secs(15))?;
            let mut witness = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(45))?;
            let original = target_inventory(&mut witness)?;
            assert_eq!(
                original.len(),
                1,
                "disposable Chrome must own one initial tab"
            );
            let active_id = &original[0];
            let created = witness.call(
                "Target.createTarget",
                json!({"url":"about:blank","background":true}),
                None,
            )?;
            let hidden_id = string_field(&created, "targetId")?;
            witness.call("Target.activateTarget", json!({"targetId":active_id}), None)?;
            let window = witness.call(
                "Browser.getWindowForTarget",
                json!({"targetId":active_id}),
                None,
            )?;
            assert!(window["windowId"].is_u64());
            let hidden_window = witness.call(
                "Browser.getWindowForTarget",
                json!({"targetId":hidden_id}),
                None,
            )?;
            assert_eq!(window["windowId"], hidden_window["windowId"]);
            let mut sessions = Vec::new();
            for (target, title) in [(active_id, "sentinel-a"), (&hidden_id, "sentinel-b")] {
                let attached = witness.call(
                    "Target.attachToTarget",
                    json!({"targetId":target,"flatten":true}),
                    None,
                )?;
                let session = string_field(&attached, "sessionId")?;
                witness.call("Runtime.enable", json!({}), Some(&session))?;
                witness.evaluate(
                    &format!(
                        "document.title={};document.body.textContent=document.title;true",
                        serde_json::to_string(title)?
                    ),
                    &session,
                )?;
                sessions.push(session);
            }
            let selected = &sessions[0];
            let hidden = &sessions[1];
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let active_visible =
                    witness.evaluate("document.visibilityState==='visible'", selected)? == true;
                let other_hidden =
                    witness.evaluate("document.visibilityState==='hidden'", hidden)? == true;
                if active_visible && other_hidden {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "sentinel tab selection did not settle"
                );
                thread::sleep(Duration::from_millis(20));
            }
            let observe = "({url:location.href,title:document.title,text:document.body.textContent,visibility:document.visibilityState,changes:globalThis.__visibilityChanges})";
            for session in &sessions {
                witness.evaluate(
                    "globalThis.__visibilityChanges=[];document.addEventListener('visibilitychange',()=>globalThis.__visibilityChanges.push(document.visibilityState));true",
                    session,
                )?;
            }
            let initial_selected = witness.evaluate(observe, selected)?;
            let initial_hidden = witness.evaluate(observe, hidden)?;
            let mut before = target_inventory(&mut witness)?;
            before.sort();
            assert_eq!(before.len(), 2);

            run_existing_endpoint_with_focus(
                &endpoint,
                &format!("{}?control=native", fixture.url),
                Duration::from_secs(20),
                &|| Ok(()),
                ExistingTabPresentation::Background,
                enable_focus,
                |page| {
                    assert_eq!(page.background_focus_emulation_unavailable(), fallback);
                    let targets = target_inventory(&mut witness)?;
                    let new_targets: Vec<_> = targets
                        .iter()
                        .filter(|target| !before.contains(target))
                        .collect();
                    assert_eq!(new_targets.len(), 1);
                    let task_window = witness.call(
                        "Browser.getWindowForTarget",
                        json!({"targetId":new_targets[0]}),
                        None,
                    )?;
                    assert_eq!(window["windowId"], task_window["windowId"]);
                    for step in 0..3 {
                        let snapshot = page.snapshot()?;
                        let button = snapshot["choices"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|choice| choice["label"] == "Increase")
                            .ok_or_else(|| failure("native counter control missing"))?;
                        let button_id = string_field(button, "id")?;
                        if fallback && step == 0 {
                            let task = witness.call(
                                "Target.attachToTarget",
                                json!({"targetId":new_targets[0],"flatten":true}),
                                None,
                            )?;
                            let task_session = string_field(&task, "sessionId")?;
                            let witness = std::cell::RefCell::new(&mut witness);
                            let before_validation = std::cell::Cell::new(true);
                            let error = page
                                .dispatch_guarded("click", &button_id, None, DispatchChecks::default(), &|| {
                                    if !before_validation.replace(false) {
                                        witness.borrow_mut().evaluate(
                                            "document.querySelector('#increment').textContent='Changed'",
                                            &task_session,
                                        )?;
                                    }
                                    Ok(())
                                })
                                .unwrap_err();
                            assert_eq!(
                                error.to_string(),
                                "background activation target became stale or unsupported"
                            );
                            assert_eq!(fixture.oracle()?["counter"], 0);
                            witness.borrow_mut().evaluate(
                                "document.querySelector('#increment').textContent='Increase'",
                                &task_session,
                            )?;
                        }
                        page.act_guarded("click", &button_id, None, &|| Ok(()))?;
                        assert_eq!(witness.evaluate(observe, selected)?, initial_selected);
                        assert_eq!(witness.evaluate(observe, hidden)?, initial_hidden);
                    }
                    // Each native submit loads a new document. Bind the checks
                    // to its snapshot, as the task runner does on its next turn.
                    page.snapshot()?;
                    assert!(page.read_public_checks(&[json!({
                        "kind":"text","target":"#status","expected":"Count: 3"
                    })])?);
                    Ok(())
                },
            )?;
            assert_eq!(witness.evaluate(observe, selected)?, initial_selected);
            assert_eq!(witness.evaluate(observe, hidden)?, initial_hidden);
            let mut after = target_inventory(&mut witness)?;
            after.sort();
            assert_eq!(before, after, "only the task target may be closed");
            let oracle = fixture.oracle()?;
            assert_eq!(oracle["counter"], 3);
            assert_eq!(oracle["success"], true);
            assert_eq!(oracle["observed"].as_array().unwrap().len(), 3);
            assert!(
                oracle["observed"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|event| { event["name"] == "increment" })
            );
            if !fallback {
                let autocomplete = crate::matrix_fixtures::start_settle(
                    "autocomplete",
                    Duration::from_millis(150),
                )?;
                run_existing_endpoint_with_presentation(
                    &endpoint,
                    &autocomplete.url,
                    Duration::from_secs(12),
                    &|| Ok(()),
                    ExistingTabPresentation::Background,
                    |page| {
                        page.cdp
                            .evaluate("window.requestAnimationFrame=()=>0;true", &page.session)?;
                        let search = offered_control(&page.snapshot()?, "Search")?
                            .ok_or_else(|| failure("background combobox missing"))?;
                        page.act("fill", &search, Some("orbital"))?;
                        let limit = Instant::now() + Duration::from_secs(3);
                        let choice = loop {
                            if let Some(choice) =
                                offered_control(&page.snapshot()?, "Orbital mechanics")?
                            {
                                break choice;
                            }
                            assert!(
                                Instant::now() < limit,
                                "background suggestions never appeared"
                            );
                        };
                        page.act("click", &choice, None)?;
                        page.snapshot()?;
                        assert!(page.read_public_checks(&[json!({
                            "kind":"text","target":"#status","expected":"Selected: Orbital mechanics"
                        })])?);
                        Ok(())
                    },
                )?;
                let oracle = autocomplete.oracle()?;
                assert_eq!(oracle["observed"], oracle["expected"]);
                assert_eq!(oracle["success"], true);
                assert_eq!(witness.evaluate(observe, selected)?, initial_selected);
                assert_eq!(witness.evaluate(observe, hidden)?, initial_hidden);
                let mut after = target_inventory(&mut witness)?;
                after.sort();
                assert_eq!(before, after);
            }
            // The disposable test owner closes Chrome after recording tab preservation.
            let _ = witness.call("Browser.close", json!({}), None);
            Ok(())
        })();
        let cleanup = chrome.finish();
        combine_owned_cleanup(result, cleanup)
    }

    struct HttpProbe {
        url: String,
        hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        styles: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        posts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        reloads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        route_hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        held_responses: std::sync::mpsc::Receiver<&'static str>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }
    impl HttpProbe {
        fn start(foreign: Option<String>) -> BrowserResult<Self> {
            Self::start_with_route_delay(foreign, Duration::ZERO)
        }

        fn start_with_route_delay(
            foreign: Option<String>,
            route_delay: Duration,
        ) -> BrowserResult<Self> {
            use std::io::{Read, Write};
            use std::sync::{
                Arc,
                atomic::{AtomicBool, AtomicUsize, Ordering},
            };
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            listener.set_nonblocking(true)?;
            let url = format!("http://{}", listener.local_addr()?);
            let hits = Arc::new(AtomicUsize::new(0));
            let styles = Arc::new(AtomicUsize::new(0));
            let served_styles = styles.clone();
            let posts = Arc::new(AtomicUsize::new(0));
            let reloads = Arc::new(AtomicUsize::new(0));
            let route_hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let (headers_sent, held_responses) = std::sync::mpsc::channel();
            let counted = hits.clone();
            let posted = posts.clone();
            let reloaded = reloads.clone();
            let navigated = route_hits.clone();
            let stopped = stop.clone();
            let worker = thread::spawn(move || {
                let mut streams = Vec::new();
                while !stopped.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut socket, _)) => {
                            let _ = socket.set_nonblocking(false);
                            let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
                            let mut buffer = [0; 16384];
                            let Ok(count) = socket.read(&mut buffer) else {
                                continue;
                            };
                            if count == 0 {
                                continue;
                            }
                            counted.fetch_add(1, Ordering::AcqRel);
                            let request = String::from_utf8_lossy(&buffer[..count]);
                            if request.starts_with("POST ") {
                                posted.fetch_add(1, Ordering::AcqRel);
                            }
                            if request.starts_with("POST /before-link ") {
                                thread::sleep(Duration::from_millis(400));
                            }
                            if request.starts_with("GET /events ")
                                || request.starts_with("GET /slow-image ")
                            {
                                let (path, headers) = if request.starts_with("GET /events ") {
                                    (
                                        "/events",
                                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: active\n\n",
                                    )
                                } else {
                                    (
                                        "/slow-image",
                                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 999999\r\nConnection: close\r\n\r\n",
                                    )
                                };
                                if socket.write_all(headers.as_bytes()).is_ok() {
                                    // The listener owns both unfinished bodies until probe teardown.
                                    streams.push(socket);
                                    let _ = headers_sent.send(path);
                                }
                                continue;
                            }
                            let response = if request.starts_with("GET /empty-route ") {
                                navigated.fetch_add(1, Ordering::AcqRel);
                                thread::sleep(route_delay);
                                "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_owned()
                            } else if request.starts_with("GET /shared.css ") {
                                served_styles.fetch_add(1, Ordering::AcqRel);
                                "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nCache-Control: private, max-age=3600\r\nConnection: close\r\n\r\n.mobile { display: none }".to_owned()
                            } else if request.starts_with("GET /delayed.css ") {
                                thread::sleep(Duration::from_millis(550));
                                "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nConnection: close\r\n\r\n.mobile { display: none }".to_owned()
                            } else if request.starts_with("GET /stamp?q=clean ")
                                || request.starts_with("GET /stamp?q=echo ")
                            {
                                let path = request.split_whitespace().nth(1).unwrap();
                                format!(
                                    "HTTP/1.1 302 Found\r\nLocation: {path}&stamp=text\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                )
                            } else if request.starts_with("GET /extract-redirect ") {
                                "HTTP/1.1 302 Found\r\nLocation: /extract\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                            } else if request.starts_with("GET /route-redirect ") {
                                "HTTP/1.1 302 Found\r\nLocation: /route-destination\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                            } else if request.starts_with("GET /route-destination/ ") {
                                "HTTP/1.1 301 Moved Permanently\r\nLocation: /route-destination\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                            } else if request.starts_with("GET /route-chain ") {
                                "HTTP/1.1 301 Moved Permanently\r\nLocation: /route-redirect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                            } else if request.starts_with("GET /redirect ") {
                                format!(
                                    "HTTP/1.1 302 Found\r\nLocation: {}/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                    foreign.as_deref().unwrap()
                                )
                            } else {
                                let body = if request.starts_with("GET /unstyled ") {
                                    "<!doctype html><style>body { padding: 0 }</style><link rel=stylesheet href=/delayed.css><button class=mobile>Menu</button><a href='/guide'>Guide</a>".to_owned()
                                } else if request.starts_with("GET /parser ") {
                                    // The synchronous script waits for the slow sheet, beyond the network quiet interval.
                                    "<!doctype html><link rel=stylesheet href=/delayed.css><button class=mobile>Menu</button><script>document.body.insertAdjacentHTML('beforeend', \"<a href='/details'>Details</a>\")</script>".to_owned()
                                } else if request.starts_with("GET /cache-start ")
                                    || request.starts_with("GET /cache-end ")
                                {
                                    "<!doctype html><link rel=stylesheet href='/shared.css'><button class=mobile>Menu</button><a href='/cache-end'>Details</a>".to_owned()
                                } else if request.starts_with("GET /route-history ") {
                                    "<script>history.replaceState({}, '', '/route-destination')</script>".to_owned()
                                } else if request.starts_with("GET /route-start ") {
                                    "<!doctype html><a id=details href='/route-destination'>Details</a><script>sessionStorage.press=0;sessionStorage.release=0;document.addEventListener('mousedown',()=>sessionStorage.press=Number(sessionStorage.press)+1);document.addEventListener('mouseup',()=>sessionStorage.release=Number(sessionStorage.release)+1);</script>".to_owned()
                                } else if request.starts_with("GET /route-destination ") {
                                    navigated.fetch_add(1, Ordering::AcqRel);
                                    thread::sleep(route_delay);
                                    "<!doctype html><p id=status>Exact destination</p>".to_owned()
                                } else if request.starts_with("GET /extract-rewrite ") {
                                    "<!doctype html><main>Initial document</main><script>setTimeout(()=>{document.open();document.write('<main>Replacement document</main>');document.close()},0)</script>".to_owned()
                                } else if request.starts_with("GET /extract-reload ") {
                                    if reloaded.fetch_add(1, Ordering::AcqRel) == 0 {
                                        "<!doctype html><script>location.reload()</script><main>Initial document</main>".to_owned()
                                    } else {
                                        "<!doctype html><main>Replacement document</main>"
                                            .to_owned()
                                    }
                                } else if request.starts_with("GET /stamp?q=clean&stamp=text ") {
                                    "<!doctype html><main>Clean</main>".to_owned()
                                } else if request.starts_with("GET /stamp?q=echo&stamp=text ") {
                                    "<!doctype html><main>Echo text</main>".to_owned()
                                } else if request.starts_with("GET /extract ") {
                                    "<!doctype html><title>Extraction</title><main><p>Visible Alpha</p></main><p id=network>Pending</p><form action='/form-post' method=post><input name=secret value=private-value><button>Submit</button></form><script>fetch('/forbidden-post',{method:'POST'}).then(()=>document.querySelector('#network').textContent='Sent').catch(()=>document.querySelector('#network').textContent='Blocked')</script>".to_owned()
                                } else if request.starts_with("GET /streaming ") {
                                    "<!doctype html><p id=ready>ready</p><img id=slow src='/slow-image'><script>window.eventsStream=new EventSource('/events')</script>".to_owned()
                                } else if request.starts_with("GET /protected ") {
                                    let foreign = foreign.as_deref().unwrap();
                                    let websocket = foreign.replace("http://", "ws://");
                                    format!(
                                        "<!doctype html><p id=ready>ready</p><button id=probe>Run probes</button><script>document.querySelector('#probe').onclick=()=>{{window.popupBlocked=window.open('/popup')===null;try{{const w=new Worker('/worker.js');w.onerror=()=>window.workerBlocked=true;}}catch(e){{window.workerBlocked=true;}}try{{const s=new WebSocket('{websocket}/socket');s.onerror=()=>window.socketBlocked=true;}}catch(e){{window.socketBlocked=true;}};fetch('{foreign}/fetch').catch(()=>{{}});}}</script>"
                                    )
                                } else if request.starts_with("GET /fixture ") {
                                    let foreign = foreign.as_deref().unwrap();
                                    format!(
                                        "<!doctype html><p id=ready>ready</p><img src='{foreign}/image'><iframe src='{foreign}/frame'></iframe><form action='{foreign}/posted' method='post'><button>Submit outside</button></form><script>Promise.allSettled([fetch('/allowed'),fetch('{foreign}/fetch')]).then(()=>document.body.dataset.probeDone='true')</script>"
                                    )
                                } else {
                                    "ok".to_owned()
                                };
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                            };
                            let _ = socket.write_all(response.as_bytes());
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(_) => break,
                    }
                }
            });
            Ok(Self {
                url,
                hits,
                styles,
                posts,
                reloads,
                route_hits,
                held_responses,
                stop,
                worker: Some(worker),
            })
        }
    }
    impl Drop for HttpProbe {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Release);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[test]
    fn initial_redirect_rechecks_loader_after_creating_the_snapshot_world() -> BrowserResult<()> {
        const START: &str = "http://127.0.0.1:8080/start";
        const END: &str = "http://127.0.0.1:8080/end";
        for reload in [true, false] {
            let mut loader = "original";
            let (result, _) = stub_navigation_with_events(
                ExistingTabPresentation::Foreground,
                None,
                json!({}),
                None,
                move |request| {
                    let reply = |result: Value| json!({"id":request["id"],"result":result});
                    let result = match request["method"].as_str()? {
                        "Page.navigate" if request["params"]["url"] == START => {
                            let event = |url: &str, redirect: Value| {
                                json!({
                                    "method":"Network.requestWillBeSent","sessionId":"owned-session",
                                    "params":{"type":"Document","requestId":"nav","loaderId":loader,
                                        "request":{"method":"GET","url":url},"redirectResponse":redirect}
                                })
                            };
                            return Some(vec![
                                event(START, Value::Null),
                                event(END, json!({"url":START,"status":302})),
                                reply(json!({"frameId":"main","loaderId":loader})),
                            ]);
                        }
                        "Page.getFrameTree" => {
                            json!({"frameTree":{"frame":{"id":"main","loaderId":loader,"url":END}}})
                        }
                        "Page.createIsolatedWorld" => {
                            // A reload can keep both the frame ID and the final URL.
                            if reload {
                                loader = "replacement";
                            }
                            json!({"executionContextId":17})
                        }
                        "Runtime.evaluate"
                            if request["params"]["expression"]
                                .as_str()?
                                .starts_with(OBSERVE) =>
                        {
                            json!({"result":{"value":{"url":END,"choices":[]}}})
                        }
                        _ => return None,
                    };
                    Some(vec![reply(result)])
                },
                |page| {
                    let guard = || Ok(());
                    page.navigate_initial(START, PageAccess::Interactive, &guard, true)?;
                    let snapshot = page.snapshot_guarded(&guard)?;
                    assert_eq!(snapshot["url"], END);
                    page.observed_initial_redirect(START, END, Some(END), &guard)
                },
            )?;
            assert_eq!(result?, !reload);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn initial_redirect_needs_approval_and_proof_from_the_same_loader() -> BrowserResult<()> {
        use crate::task_runner::{
            ActionMenu, RunControl, TaskExecution, execute_with_existing_tab,
        };
        struct InitialOnly(Option<String>);
        impl RunControl for InitialOnly {
            fn cancelled(&self) -> bool {
                false
            }
            fn approve(&self, proposal: Value) -> Result<(), &'static str> {
                assert_eq!(proposal["kind"], "alpha");
                assert_eq!(proposal["redirect"], json!(self.0));
                Ok(())
            }
        }
        let server = HttpProbe::start(None)?;
        let destination = format!("{}/route-destination", server.url);
        for (path, grant, accepted) in [
            ("route-destination/", None, true),
            ("route-redirect", Some(destination.clone()), true),
            ("route-redirect", None, false),
            (
                "route-redirect",
                Some(format!("{}/other", server.url)),
                false,
            ),
            ("route-chain", Some(destination.clone()), false),
            ("route-history", Some(destination.clone()), false),
        ] {
            let result = execute_with_existing_tab(
                &json!({"goal":"Check the starting page","start_url":format!("{}/{path}", server.url),
                    "checks":[{"kind":"route","expected":destination}]}),
                TaskExecution::Model(crate::provider::Provider::Fixture, grant.clone()),
                &InitialOnly(grant),
                ExistingTabPresentation::Foreground,
                ActionMenu::All,
            );
            assert_eq!(result.usage["steps"], 0);
            if accepted {
                assert_eq!(result.terminal, "verified", "{path} {:?}", result.reason);
                assert_eq!(result.last_url.as_deref(), Some(destination.as_str()));
            } else {
                assert_eq!(
                    result.reason.as_deref(),
                    Some("action_outcome_unknown"),
                    "{path}"
                );
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_navigation_uses_one_page_and_waits_for_the_parser() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_navigation_scenario(
            &format!("{}/parser", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                let initial = page.snapshot()?;
                assert_eq!(target_inventory(&mut page.cdp)?.len(), 1);
                assert_eq!(page.eval("innerWidth")?, 1280);
                assert!(offered_control(&initial, "Details")?.is_some());
                assert!(offered_control(&initial, "Menu")?.is_none());
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_reuses_fresh_styles_only_within_the_same_task() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        for (simple, expected_hits) in [(true, 1), (true, 2), (false, 4)] {
            run_navigation_scenario(
                &format!("{}/cache-start", server.url),
                Duration::from_secs(15),
                &|| Ok(()),
                "Open Details",
                simple,
                |page| {
                    assert_eq!(page.cdp.track_announcements, simple);
                    let initial = page.snapshot()?;
                    assert!(offered_control(&initial, "Menu")?.is_none());
                    let target = offered_control(&initial, "Details")?.unwrap();
                    let expected = format!("{}/cache-end", server.url);
                    page.act_guarded_with_precondition(
                        "click",
                        &target,
                        None,
                        Some(super::super::LinkWait::Navigation(&expected)),
                        None,
                        &|| Ok(()),
                    )?;
                    let state = page.snapshot_after_action_guarded(&|| Ok(()))?;
                    assert_eq!(state["url"], expected);
                    assert!(offered_control(&state, "Menu")?.is_none());
                    assert_eq!(server.styles.load(Ordering::Acquire), expected_hits);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_snapshot_resumes_settlement_only_after_a_completed_action() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_navigation_scenario(
            &server.url,
            Duration::from_secs(15),
            &|| Ok(()),
            "Read this page",
            true,
            |page| {
                assert!(!page.can_resume_navigation_settlement());
                let before = page.phase_timings().settle;
                let initial = page.snapshot_after_action_guarded(&|| Ok(()))?;
                assert_eq!(initial["url"], format!("{}/", server.url));
                assert!(page.phase_timings().settle - before >= Duration::from_millis(150));

                page.act_guarded("wait", "", None, &|| Ok(()))?;
                assert!(page.can_resume_navigation_settlement());
                let resumed = page.snapshot_after_action_guarded(&|| Ok(()))?;
                assert_eq!(resumed["url"], initial["url"]);

                let before = page.phase_timings().settle;
                page.snapshot_guarded(&|| Ok(()))?;
                let fresh_settlement = page.phase_timings().settle - before;
                assert!(fresh_settlement >= Duration::from_millis(150));
                Ok(())
            },
        )
    }

    #[test]
    fn navigation_probes_do_not_continue_a_write_after_cancellation() -> BrowserResult<()> {
        for pointer in [true, false] {
            use std::sync::{Arc, atomic::AtomicBool};
            let cancelled = Arc::new(AtomicBool::new(false));
            let signal = cancelled.clone();
            let (sent, received) = std::sync::mpsc::channel();
            let (result, requests) = stub_navigation_with_events(
                ExistingTabPresentation::Foreground,
                None,
                json!({}),
                Some(sent),
                move |request| {
                    if request["method"] != "Runtime.evaluate"
                        || request["params"]["contextId"] != 17
                    {
                        return None;
                    }
                    if request["params"]["expression"] == "geometry" {
                        return Some(vec![
                            json!({"id":request["id"],"result":{"result":{"value":true}}}),
                        ]);
                    }
                    signal.store(true, Ordering::Release);
                    Some(vec![json!({
                        "method":"Fetch.requestPaused", "sessionId":"owned-session",
                        "params":{"requestId":"late","networkId":"post","resourceType":"XHR",
                                  "request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}
                    })])
                },
                |page| {
                    page.track_navigation_announcements();
                    page.set_navigation_goal("Open Details");
                    page.world = Some(17);
                    page.observed_url = "http://127.0.0.1:8080/counter/".to_owned();
                    let guard = || {
                        if cancelled.load(Ordering::Acquire) {
                            return Err(failure("cancelled"));
                        }
                        Ok(())
                    };
                    let result = if pointer {
                        page.settle_before_pointer(
                            "geometry",
                            &Value::Bool(true),
                            Some("precondition"),
                            &guard,
                        )
                    } else {
                        page.revalidate_navigation_guarded(&guard)
                    };
                    received.recv_timeout(Duration::from_secs(2))?;
                    result
                },
            )?;
            assert!(cancelled.load(Ordering::Acquire));
            assert!(
                !requests
                    .iter()
                    .any(|r| r["method"] == "Fetch.continueRequest")
            );
            assert_eq!(result.unwrap_err().to_string(), "cancelled");
        }
        Ok(())
    }

    #[test]
    fn navigation_snapshot_reobserves_a_write_completed_during_the_read() -> BrowserResult<()> {
        const URL: &str = "http://127.0.0.1:8080/counter/";
        for scenario in ["updated", "cancelled", "unstable"] {
            let cancel = scenario == "cancelled";
            let mut first = true;
            let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let signal = cancelled.clone();
            let (sent, received) = std::sync::mpsc::channel();
            let (result, requests) = stub_navigation_with_events(
                ExistingTabPresentation::Foreground,
                None,
                json!({}),
                cancel.then_some(sent),
                move |request| {
                    let reply = |result: Value| json!({"id":request["id"],"result":result});
                    let expression = request["params"]["expression"].as_str().unwrap_or_default();
                    let result = match request["method"].as_str()? {
                        "Page.getFrameTree" => {
                            json!({"frameTree":{"frame":{"id":"main","loaderId":"old","url":URL}}})
                        }
                        "Page.createIsolatedWorld" => json!({"executionContextId":17}),
                        "Runtime.evaluate" if expression.starts_with(OBSERVE) => {
                            let state = |text: &str| {
                                reply(
                                    json!({"result":{"value":{"url":URL,"text":text,"choices":[]}}}),
                                )
                            };
                            if !std::mem::take(&mut first) && scenario != "unstable" {
                                return Some(vec![state("updated")]);
                            }
                            let mut messages = vec![
                                json!({"method":"Network.requestWillBeSent","sessionId":"owned-session",
                                "params":{"requestId":"post","type":"XHR","request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}),
                            ];
                            if cancel {
                                signal.store(true, Ordering::Release);
                                messages.push(state("old"));
                                messages.push(json!({"method":"Fetch.requestPaused","sessionId":"owned-session","params":{
                                    "requestId":"pause","networkId":"post","resourceType":"XHR",
                                    "request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}));
                            } else {
                                messages.push(json!({"method":"Network.loadingFinished","sessionId":"owned-session","params":{"requestId":"post"}}));
                                messages.push(state("old"));
                            }
                            return Some(messages);
                        }
                        "Runtime.evaluate"
                            if expression.contains("&& location.href")
                                && request["params"]["contextId"] == 17 =>
                        {
                            json!({"result":{"value":URL}})
                        }
                        "Runtime.evaluate" => json!({"result":{"value":true}}),
                        _ => return None,
                    };
                    Some(vec![reply(result)])
                },
                |page| {
                    page.track_navigation_announcements();
                    page.world_loader = Some("old".into());
                    page.set_navigation_goal("Read status");
                    let guard = || {
                        if cancelled.load(Ordering::Acquire) {
                            Err(failure("cancelled"))
                        } else {
                            Ok(())
                        }
                    };
                    let result = page.snapshot_guarded(&guard);
                    if cancel {
                        received.recv_timeout(Duration::from_secs(2))?;
                    }
                    result
                },
            )?;
            if cancel {
                assert!(
                    !requests
                        .iter()
                        .any(|req| req["method"] == "Fetch.continueRequest")
                );
                assert_eq!(result.unwrap_err().to_string(), "cancelled");
            } else if scenario == "unstable" {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "document changed during observation"
                );
                assert_eq!(
                    requests
                        .iter()
                        .filter(|r| r["params"]["expression"]
                            .as_str()
                            .is_some_and(|s| s.starts_with(OBSERVE)))
                        .count(),
                    2
                );
            } else {
                assert_eq!(result?["text"], "updated");
            }
        }
        Ok(())
    }

    #[test]
    fn cancelling_a_simple_wheel_during_the_url_read_never_resumes_a_post() -> BrowserResult<()> {
        use std::sync::{Arc, atomic::AtomicBool};
        const URL: &str = "http://127.0.0.1:8080/counter/";
        let armed = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&armed);
        let cancel = Arc::clone(&cancelled);
        let (sent, received) = std::sync::mpsc::channel();
        let (result, requests) = stub_navigation_with_events(
            ExistingTabPresentation::Foreground,
            None,
            json!({}),
            Some(sent),
            move |request| {
                if request["method"] != "Runtime.evaluate" || !trigger.swap(false, Ordering::SeqCst)
                {
                    return None;
                }
                cancel.store(true, Ordering::SeqCst);
                Some(vec![
                    json!({"method":"Fetch.requestPaused","sessionId":"owned-session",
                        "params":{"requestId":"pause","resourceType":"XHR",
                        "request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}),
                    json!({"id":request["id"],"result":{"result":{"value":URL}}}),
                ])
            },
            |page| {
                page.track_navigation_announcements();
                page.world = Some(17);
                page.world_loader = Some("old".to_owned());
                page.observed_url = URL.to_owned();
                armed.store(true, Ordering::SeqCst);
                let result = page.act_guarded("scroll", "down", None, &|| {
                    if cancelled.load(Ordering::SeqCst) {
                        Err(failure("cancelled"))
                    } else {
                        Ok(())
                    }
                });
                // Cancellation can win before either frame arrives. Keep the
                // socket open until the peer has sent both, then allow cleanup.
                received.recv_timeout(Duration::from_secs(2))?;
                assert!(!page.input_started());
                result
            },
        )?;
        assert_eq!(result.unwrap_err().to_string(), "cancelled");
        assert!(
            !requests
                .iter()
                .any(|r| r["method"] == "Fetch.continueRequest"
                    || r["method"] == "Input.dispatchMouseEvent")
        );
        Ok(())
    }

    #[test]
    fn simple_wheel_resamples_after_a_write_during_the_frame_check() -> BrowserResult<()> {
        check_wheel_loader_change(2)
    }

    #[test]
    fn simple_wheel_rejects_a_reused_context_on_another_loader() -> BrowserResult<()> {
        check_wheel_loader_change(0)
    }

    fn check_wheel_loader_change(replace_after_samples: usize) -> BrowserResult<()> {
        const URL: &str = "http://127.0.0.1:8080/counter/";
        let mut samples = 0;
        let mut announced = false;
        let (result, requests) = stub_navigation_with_events(
            ExistingTabPresentation::Foreground,
            None,
            json!({}),
            None,
            move |request| {
                let reply = |value: Value| json!({"id":request["id"],"result":value});
                match request["method"].as_str()? {
                    "Runtime.evaluate" => {
                        let expression = request["params"]["expression"].as_str()?;
                        let value = if expression.contains("__matrixSettle") {
                            samples += 1;
                            "ordinary"
                        } else if expression.ends_with("location.href") {
                            URL
                        } else {
                            return None;
                        };
                        Some(vec![reply(json!({"result":{"value":value}}))])
                    }
                    "Page.getFrameTree" => {
                        let mut events = Vec::new();
                        if samples == 1 && !announced {
                            announced = true;
                            events.push(json!({"method":"Network.requestWillBeSent","sessionId":"owned-session",
                                "params":{"requestId":"post","type":"XHR","request":{"url":URL,"method":"POST"}}}));
                            events.push(json!({"method":"Network.loadingFinished","sessionId":"owned-session",
                                "params":{"requestId":"post"}}));
                        }
                        let loader = if samples >= replace_after_samples {
                            "replacement"
                        } else {
                            "old"
                        };
                        events.push(reply(json!({"frameTree":{"frame":{"id":"main","loaderId":loader,"url":URL}}})));
                        Some(events)
                    }
                    _ => None,
                }
            },
            |page| {
                page.track_navigation_announcements();
                page.world = Some(17);
                page.world_loader = Some("old".to_owned());
                page.observed_url = URL.to_owned();
                let result = page.act("scroll", "down", None);
                assert!(!page.input_started());
                result
            },
        )?;
        assert!(
            !requests
                .iter()
                .any(|r| r["method"] == "Input.dispatchMouseEvent")
        );
        let error = result.unwrap_err();
        assert_eq!(error.to_string(), "document changed before input");
        assert!(
            browser_diagnostics(error.as_ref())
                .iter()
                .any(|d| d.stage == "action_dispatch" && d.code == "document_changed")
        );
        assert_eq!(
            requests
                .iter()
                .filter(|r| r["params"]["expression"]
                    .as_str()
                    .is_some_and(|s| s.contains("__matrixSettle")))
                .count(),
            replace_after_samples
        );
        Ok(())
    }

    #[test]
    fn navigation_final_probe_rejects_reused_context_on_another_loader() -> BrowserResult<()> {
        const URL: &str = "http://127.0.0.1:8080/counter/";
        let (result, _) = stub_navigation_with_events(
            ExistingTabPresentation::Foreground,
            None,
            json!({}),
            None,
            |request| {
                let result = match request["method"].as_str()? {
                    "Page.getFrameTree" => {
                        json!({"frameTree":{"frame":{"id":"main","loaderId":"replacement","url":URL}}})
                    }
                    "Runtime.evaluate" if request["params"]["contextId"] == 17 => {
                        json!({"result":{"value":URL}})
                    }
                    _ => return None,
                };
                Some(vec![json!({"id":request["id"],"result":result})])
            },
            |page| {
                page.track_navigation_announcements();
                page.world = Some(17);
                page.world_loader = Some("old".to_owned());
                page.observed_url = URL.to_owned();
                page.revalidate_navigation_guarded(&|| Ok(()))
            },
        )?;
        assert_eq!(
            result.unwrap_err().to_string(),
            "document changed before final checks"
        );
        Ok(())
    }

    #[test]
    fn navigation_final_probe_rechecks_after_an_announcement_during_evaluation() -> BrowserResult<()>
    {
        const URL: &str = "http://127.0.0.1:8080/counter/";
        for order in ["pending", "finished", "same_document", "fetch_only"] {
            let mut first = true;
            let (result, requests) = stub_navigation_with_events(
                ExistingTabPresentation::Foreground,
                None,
                json!({}),
                None,
                move |request| {
                    if request["method"] == "Page.getFrameTree" {
                        return Some(vec![json!({"id":request["id"],"result":{
                            "frameTree":{"frame":{"id":"main","loaderId":"old","url":URL}}}})]);
                    }
                    if request["method"] != "Runtime.evaluate"
                        || request["params"]["contextId"] != 17
                    {
                        return None;
                    }
                    let reply =
                        |url: &str| json!({"id":request["id"],"result":{"result":{"value":url}}});
                    if !std::mem::take(&mut first) {
                        return Some(vec![reply("http://127.0.0.1:8080/changed")]);
                    }
                    let mut events = vec![
                        json!({"method":"Network.requestWillBeSent", "sessionId":"owned-session",
                           "params":{"requestId":"post","type":"XHR",
                                     "request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}),
                        reply(URL),
                        json!({"method":"Network.loadingFailed","sessionId":"owned-session",
                           "params":{"requestId":"post","canceled":true,"errorText":"net::ERR_ABORTED"}}),
                    ];
                    match order {
                        "finished" => events.swap(1, 2),
                        "same_document" => {
                            events[0] = json!({"method":"Page.navigatedWithinDocument","sessionId":"owned-session",
                                         "params":{"frameId":"main","url":"http://127.0.0.1:8080/changed"}});
                            events.pop();
                        }
                        "fetch_only" => {
                            events[0] = json!({"method":"Fetch.requestPaused","sessionId":"owned-session",
                                "params":{"requestId":"pause","resourceType":"XHR",
                                          "request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}});
                            events[2] = json!({"id":request["id"].as_u64().unwrap()+1,"sessionId":"owned-session","result":{}});
                            events.swap(1, 2);
                        }
                        _ => {}
                    }
                    Some(events)
                },
                |page| {
                    page.track_navigation_announcements();
                    page.world = Some(17);
                    page.world_loader = Some("old".into());
                    page.observed_url = URL.to_owned();
                    page.revalidate_navigation_guarded(&|| Ok(()))
                },
            )?;
            assert_eq!(
                requests
                    .iter()
                    .filter(|r| r["method"] == "Runtime.evaluate" && r["params"]["contextId"] == 17)
                    .count(),
                2,
                "{order}"
            );
            assert_eq!(
                result.unwrap_err().to_string(),
                "document changed before final checks"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_final_probe_drains_a_queued_write_before_checking_the_url() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_navigation_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                page.track_navigation_announcements();
                page.snapshot()?;
                page.revalidate_navigation_guarded(&|| Ok(()))?;
                page.eval(r#"setTimeout(() => {
                    fetch('/before-link', {method:'POST'}).then(() => history.replaceState({}, '', '/other'));
                }, 20); true"#)?;
                // The provider is deciding. Chrome queues the pause on the unread socket.
                thread::sleep(Duration::from_millis(150));
                assert!(page.cdp.network_idle());
                let error = page.revalidate_navigation_guarded(&|| Ok(())).unwrap_err();
                assert_eq!(error.to_string(), "document changed before final checks");
                assert_eq!(server.posts.load(Ordering::Acquire), 1);
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_snapshot_waits_for_pending_styles_and_checks_live_url() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(
            &format!("{}/unstyled", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            |page| {
                page.set_navigation_goal("Open Guide");
                let snapshot = page.snapshot()?;
                assert!(offered_control(&snapshot, "Menu")?.is_none());
                assert!(offered_control(&snapshot, "Guide")?.is_some());
                assert!(!page.read_public_checks(&[])?);
                page.eval("history.pushState({}, '', '/changed'); true")?;
                assert!(page.read_public_checks(&[]).is_err());
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_reveal_rechecks_the_link_and_requires_a_new_click_decision() -> BrowserResult<()>
    {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.snapshot()?;
            page.eval(
                r#"(() => {
                document.body.innerHTML = `
                    <div style="height:180vh"></div>
                    <a href="/outside" hidden>Hidden guide</a>
                    <a href="https://example.net/">External guide</a>
                    <a href="/download" download>Download guide</a>
                    <a href="/">This page</a>
                    <a href='#installation'>Installation</a>
                    <a href="/unused">Private canary</a>
                    <a href="/route-destination" id="guide"><code>Widget.map()</code></a>
                    <div style="height:150vh"></div>`;
                return true;
            })()"#,
            )?;
            assert!(offered_control(&page.snapshot()?, "Widget.map()")?.is_none());
            page.set_navigation_goal("Compare 𐐀Widget.map() with Widget.map()𐐀");
            assert!(offered_control(&page.snapshot()?, "Widget.map()")?.is_none());
            page.set_navigation_goal("This page and Installation");
            let fragments = page.snapshot()?;
            assert!(offered_control(&fragments, "This page")?.is_none());
            assert!(offered_control(&fragments, "Installation")?.is_some());
            page.set_navigation_goal(
                "Compare MyWidget.map() with Widget.map(), Hidden guide, External guide, Download guide",
            );
            let snapshot = page.snapshot()?;
            let target = offered_control(&snapshot, "Widget.map()")?.unwrap();
            assert_eq!(
                snapshot["choices"],
                json!([{"id":target,"operation":"scroll","label":"Widget.map()"}])
            );
            assert!(!snapshot.to_string().contains("canary"));
            assert!(!snapshot.to_string().contains("route-destination"));
            assert_eq!(snapshot, page.snapshot()?);
            page.eval("document.querySelector('#guide').href='/changed';true")?;
            assert!(page.act("scroll", &target, Some("reveal")).is_err());
            assert!(!page.input_started());
            assert_eq!(page.eval("scrollY")?, 0);
            page.eval("document.querySelector('#guide').href='/route-destination';true")?;
            page.snapshot()?;
            page.act("scroll", &target, Some("reveal"))?;
            assert_eq!(server.route_hits.load(Ordering::Acquire), 0);
            assert_eq!(page.eval("location.href")?, snapshot["url"]);
            let fresh = page.snapshot()?;
            let visible = offered_control(&fresh, "Widget.map()")?.unwrap();
            assert_ne!(visible, target);
            page.act("click", &visible, None)?;
            assert!(
                page.snapshot()?["url"]
                    .as_str()
                    .unwrap()
                    .ends_with("/route-destination")
            );
            assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_reveal_checks_both_unicode_word_boundaries() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.snapshot()?;
            page.eval(
                r#"document.body.innerHTML = '<div style="height:180vh"></div>' +
                    '<a href="/guide">Widget.map()</a>' +
                    '<a href="/partial">\uDCD6Widget.map()</a>' +
                    '<a href="/book">📖Guide</a>'; true"#,
            )?;
            // Check each side independently, including letters, numbers and
            // combining marks represented by two UTF-16 code units.
            for adjacent in ["𐐀", "𝟘", "\u{1d165}", "Я", "7", "\u{301}", "_", "\u{203f}"] {
                for goal in [
                    format!("{adjacent}Widget.map()"),
                    format!("Widget.map(){adjacent}"),
                ] {
                    page.set_navigation_goal(&goal);
                    assert!(
                        offered_control(&page.snapshot()?, "Widget.map()")?.is_none(),
                        "{goal:?}"
                    );
                }
            }
            for goal in [
                "Widget.map()",
                "📖Widget.map()📖",
                "𐐀Widget.map() or (WIDGET.MAP())",
            ] {
                page.set_navigation_goal(goal);
                let snapshot = page.snapshot()?;
                assert_eq!(snapshot["choices"].as_array().unwrap().len(), 1, "{goal:?}");
                assert_eq!(snapshot["choices"][0]["operation"], "scroll");
                assert_eq!(snapshot["choices"][0]["label"], "Widget.map()");
            }
            page.set_navigation_goal("Open 📖Guide");
            assert!(offered_control(&page.snapshot()?, "📖Guide")?.is_some());
            assert_eq!(page.eval("scrollY")?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_toggle_binds_only_the_standalone_checkbox_and_panel() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_navigation_scenario(
            &server.url,
            Duration::from_secs(15),
            &|| Ok(()),
            "Find the chapter",
            true,
            |page| {
                page.snapshot()?;
                assert_eq!(page.eval("innerWidth >= 1200")?, true);
                page.eval(r#"(() => {
                document.body.innerHTML = `
                    <label for="box" aria-expanded="false" aria-label="Contents" aria-controls="panel">Open</label>
                    <input id="box" type="checkbox" style="display:none">
                    <nav id="panel" hidden><a href="/guide">Chapter</a></nav>
                    <label for="other" aria-expanded="false" aria-label="Form setting" aria-controls="panel">Other</label>
                    <form><input type="checkbox" id="other" style="display:none"></form>`;
                return true;
            })()"#)?;
                let snapshot = page.snapshot()?;
                let id = offered_control(&snapshot, "Contents")?.unwrap();
                assert!(offered_control(&snapshot, "Form setting")?.is_none());
                assert!(offered_control(&snapshot, "Chapter")?.is_none());
                page.eval("document.querySelector('label').removeAttribute('aria-label');true")?;
                assert_eq!(
                    offered_control(&page.snapshot()?, "Open")?,
                    Some(id.clone())
                );
                page.eval(
                    "document.querySelector('label').setAttribute('aria-label','Contents');true",
                )?;
                page.snapshot()?;
                page.eval("document.querySelector('#box').replaceWith(document.querySelector('#box').cloneNode());true")?;
                assert!(page.act("click", &id, None).is_err());
                assert!(!page.input_started());
                page.snapshot()?;
                let approval = page
                    .capture_action_approval("click", &id, None, &|| Ok(()))?
                    .unwrap();
                page.eval("document.querySelector('#panel').replaceWith(document.querySelector('#panel').cloneNode(true));true")?;
                assert!(
                    page.revalidate_action_approval(&approval, None, &|| Ok(()))
                        .is_err()
                );
                assert!(!page.input_started());
                page.eval("document.querySelector('#box').onchange=()=>document.querySelector('#panel').hidden=false;true")?;
                page.snapshot()?;
                let approval = page
                    .capture_action_approval("click", &id, None, &|| Ok(()))?
                    .unwrap();
                page.revalidate_action_approval(&approval, None, &|| Ok(()))?;
                page.act("click", &id, None)?;
                assert!(offered_control(&page.snapshot()?, "Chapter")?.is_some());
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_reveals_distinct_accessible_links_on_either_axis() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.set_navigation_goal(
                "Read Later chapter, API reference, Side panel, Private guide and Private name",
            );
            page.snapshot()?;
            page.eval(
                r#"(() => {
                document.body.innerHTML = `
                    <a href="/guide">Home</a>
                    <a href="/side" style="position:absolute;left:150vw;top:10px">Side panel</a>
                    <div style="height:160vh"></div>
                    <a href="/guide">Later chapter</a>
                    <a href="/api" id="api" aria-label="API reference">↗</a>
                    <span hidden id="secret">Private name</span>
                    <div aria-hidden="true"><a href="/hidden" aria-label="Private guide">↗</a></div>
                    <a href="/private" aria-labelledby="secret">↗</a>`;
                return true;
            })()"#,
            )?;
            let snapshot = page.snapshot()?;
            let labels: Vec<_> = snapshot["choices"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["operation"] == "scroll")
                .map(|c| c["label"].as_str().unwrap())
                .collect();
            assert_eq!(labels, ["Later chapter", "API reference", "Side panel"]);
            assert!(!snapshot.to_string().contains("Private name"));
            assert!(!snapshot.to_string().contains("Private guide"));
            let api = offered_control(&snapshot, "API reference")?.unwrap();
            page.eval("document.querySelector('#api').setAttribute('aria-label','Changed');true")?;
            assert!(page.act("scroll", &api, Some("reveal")).is_err());
            assert!(!page.input_started());
            let side = offered_control(&page.snapshot()?, "Side panel")?.unwrap();
            page.act("scroll", &side, Some("reveal"))?;
            assert_eq!(page.eval("scrollX > 0")?, true);
            let fresh = page.snapshot()?;
            assert_ne!(offered_control(&fresh, "Side panel")?.unwrap(), side);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_finds_late_links_and_matches_complete_unicode_words() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.snapshot()?;
            page.eval(
                r#"(() => {
                document.body.innerHTML = '<div style="height:180vh"></div>' +
                    '<a href="/guide">Guide</a><a href="/intro">Café</a><a href="/api">API</a>' +
                    '<a href="/earlier">Earlier link</a> '.repeat(800) +
                    '<a href="/later">Later chapter</a>';
                return true;
            })()"#,
            )?;
            page.set_navigation_goal("Read Later chapter and API");
            let late = page.snapshot()?;
            assert_eq!(late["oversized"], false);
            assert!(offered_control(&late, "Later chapter")?.is_some());
            assert!(offered_control(&late, "API")?.is_some());
            page.set_navigation_goal("Read Cafe\u{301}, q\u{301}Guide and Guide\u{203f}book");
            let unicode = page.snapshot()?;
            assert!(offered_control(&unicode, "Café")?.is_some());
            assert!(offered_control(&unicode, "Guide")?.is_none());
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_defers_large_offscreen_components_but_keeps_fixed_controls() -> BrowserResult<()>
    {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.set_navigation_goal("Open the index");
            page.snapshot()?;
            page.eval(r#"(() => {
                document.body.innerHTML = '<div style="margin-top:180vh" id="example"></div><div id="bar"></div>';
                const example = document.querySelector('#example').attachShadow({mode:'open'});
                example.innerHTML = '<div></div><pre>' + '<span>token</span>'.repeat(10001) + '</pre>';
                example.firstChild.attachShadow({mode:'open'}).innerHTML = '<button>Copy code</button>';
                document.querySelector('#bar').attachShadow({mode:'open'}).innerHTML =
                    '<p>Below</p><button style="position:fixed;top:10px;left:10px">Index</button>';
                const outer = document.body.appendChild(document.createElement('div')).attachShadow({mode:'open'});
                const inner = outer.appendChild(document.createElement('div'));
                inner.style.height = '100px';
                inner.attachShadow({mode:'open'}).innerHTML =
                    '<button style="position:fixed;top:60px;left:10px">Contents</button>';
                const icons = document.body.appendChild(document.createElement('div')).attachShadow({mode:'open'});
                icons.innerHTML = '<div style="height:100px"><button aria-label="Bookmarks" ' +
                    'style="position:fixed;top:100px;left:10px;width:40px;height:40px"></button></div>';
                return true;
            })()"#)?;
            let snapshot = page.snapshot()?;
            assert_eq!(snapshot["oversized"], false);
            assert_eq!(snapshot["depthTruncated"], true);
            assert!(offered_control(&snapshot, "Index")?.is_some());
            assert!(offered_control(&snapshot, "Contents")?.is_some());
            assert!(offered_control(&snapshot, "Bookmarks")?.is_some());
            page.eval("document.querySelector('#example').style.cssText='position:absolute;left:150vw;top:0';true")?;
            let horizontal = page.snapshot()?;
            assert_eq!(horizontal["oversized"], false);
            assert!(offered_control(&horizontal, "Bookmarks")?.is_some());
            page.eval("document.body.innerHTML='<span></span>'.repeat(10001);true")?;
            assert_eq!(page.snapshot()?["oversized"], true);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_wheel_keeps_the_ui_probe_for_a_deferred_scroll() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_navigation_scenario(
            &server.url,
            Duration::from_secs(15),
            &|| Ok(()),
            "Read the next section",
            true,
            |page| {
                page.track_navigation_announcements();
                page.snapshot()?;
                page.eval(
                    r#"(() => {
                    document.body.style.height = '3000px';
                    addEventListener('wheel', event => {
                        event.preventDefault();
                        document.title = String(scrollY);
                        setTimeout(() => scrollTo(0, 500), 100);
                    }, {passive: false});
                    return true;
                })()"#,
                )?;
                page.snapshot()?;
                page.eval(
                    "fetch('/before-link', {method:'POST'}).then(() => scrollTo(0, 50)); true",
                )?;
                let before = page.phase_timings();
                page.act("scroll", "down", None)?;
                let after = page.phase_timings();
                // The earlier move to 50 must not satisfy the wheel probe.
                assert_eq!(page.eval("document.title")?, "50");
                assert_eq!(after.ui_window_elapsed, before.ui_window_elapsed + 1);
                let state = page.snapshot_after_action_guarded(&|| Ok(()))?;
                assert_eq!(state["scroll"]["y"], 500);
                Ok(())
            },
        )
    }

    #[derive(Clone, Copy)]
    enum LinkHandler {
        Cancel,
        StopPropagation,
        RemoveHref,
        CaptureWithNoContent,
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_links_wait_for_deferred_scripted_content() -> BrowserResult<()> {
        scripted_link_with_deferred_content(0, 220, LinkHandler::Cancel)?;
        scripted_link_with_deferred_content(170, 220, LinkHandler::Cancel)?;
        scripted_link_with_deferred_content(320, 220, LinkHandler::Cancel)
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_links_wait_for_render_after_immediate_history_change() -> BrowserResult<()> {
        scripted_link_with_deferred_content(0, 350, LinkHandler::Cancel)
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_links_wait_for_history_when_capture_hides_the_click() -> BrowserResult<()> {
        scripted_link_with_deferred_content(400, 100, LinkHandler::StopPropagation)?;
        scripted_link_with_deferred_content(0, 350, LinkHandler::StopPropagation)
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_links_wait_when_the_handler_removes_href_without_cancelling() -> BrowserResult<()> {
        scripted_link_with_deferred_content(400, 100, LinkHandler::RemoveHref)
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn simple_links_wait_for_history_after_a_fast_204() -> BrowserResult<()> {
        scripted_link_with_deferred_content(400, 300, LinkHandler::CaptureWithNoContent)
    }

    fn scripted_link_with_deferred_content(
        route_ms: u32,
        render_ms: u32,
        handler: LinkHandler,
    ) -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_navigation_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                page.track_navigation_announcements();
                page.snapshot()?;
                let no_content = matches!(handler, LinkHandler::CaptureWithNoContent);
                let capture = no_content || matches!(handler, LinkHandler::StopPropagation);
                let remove_href = matches!(handler, LinkHandler::RemoveHref);
                page.eval(&format!(
                    "globalThis.delays = [{route_ms}, {render_ms}, {capture}, {remove_href}, {no_content}]"
                ))?;
                page.eval(
                    r#"(() => {
                    const [routeDelay, renderDelay, capture, removeHref, noContent] = globalThis.delays;
                    const link = document.querySelector('a');
                    if (noContent) link.href = '/empty-route';
                    const destination = link.pathname;
                    globalThis.clicks = 0;
                    const handle = event => {
                        ++globalThis.clicks;
                        if (removeHref) event.currentTarget.removeAttribute('href');
                        else if (!noContent) event.preventDefault();
                        if (capture) event.stopPropagation();
                        const render = () => {
                            history.pushState({}, '', destination);
                            document.body.textContent = 'Loading';
                            setTimeout(() => { document.body.textContent = 'Details loaded'; }, renderDelay);
                        };
                        if (routeDelay) setTimeout(render, routeDelay);
                        else render();
                    };
                    if (capture) window.addEventListener('click', handle, true);
                    else link.onclick = handle;
                    return true;
                })()"#,
                )?;
                let target = offered_control(&page.snapshot()?, "Details")?.unwrap();
                let path = if no_content {
                    "/empty-route"
                } else {
                    "/route-destination"
                };
                let expected = format!("{}{path}", server.url);
                let before = page.phase_timings();
                page.act_guarded_with_precondition(
                    "click",
                    &target,
                    None,
                    Some(super::super::LinkWait::Navigation(&expected)),
                    None,
                    &|| Ok(()),
                )?;
                let after = page.phase_timings();
                // A capturing window listener can stop the event before the
                // document sees the click. Timing must work in either case.
                let route = page.cdp.route_navigation.as_ref().unwrap();
                if capture {
                    assert_eq!(route.click_reports, 0);
                }
                if no_content {
                    assert!(route.network_id.is_some());
                    assert_eq!(
                        server.route_hits.load(std::sync::atomic::Ordering::Acquire),
                        1
                    );
                }
                if !remove_href {
                    assert!(!route.native_default_click);
                }
                // Verify the allowance directly, without putting a renderer
                // timer at its boundary on busy CI hosts.
                assert!(after.settle - before.settle >= super::super::SCRIPTED_RENDER_WINDOW);
                assert!(
                    page.same_document_destination(),
                    "route={route_ms}ms render={render_ms}ms"
                );
                assert!(!page.navigation_committed());
                assert!(!page.native_navigation());
                assert_eq!(page.recovery_evidence().effect_correlation, "unknown");
                assert_eq!(
                    page.can_resume_navigation_settlement(),
                    route.scripted_route == super::super::ScriptedRoute::RenderWindowElapsed
                );
                let state = page.snapshot_after_action_guarded(&|| Ok(()))?;
                assert_eq!(state["url"], expected);
                assert!(
                    state["text"].as_str().unwrap().contains("Details loaded"),
                    "route={route_ms}ms render={render_ms}ms text={}",
                    state["text"]
                );
                assert_eq!(page.eval("globalThis.clicks")?, 1);
                page.eval("history.replaceState({}, '', '/other'); true")?;
                page.cdp.resume_network_settlement(&|| Ok(()))?;
                assert!(!page.same_document_destination());
                assert!(page.saw_same_document_destination());
                // A scroll must still reject a stale URL before any input.
                assert!(page.act("scroll", "down", None).is_err());
                assert!(!page.input_started());
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn same_document_anchor_observation_keeps_exact_fragment() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(&server.url, Duration::from_secs(15), &|| Ok(()), |page| {
            page.cdp.evaluate("document.body.innerHTML='<a href=\"#section\">Section</a><h2 id=section>Section</h2>';true", &page.session)?;
            page.cdp.evaluate("document.body.dataset.clicks=0;document.querySelector('a').addEventListener('click',()=>document.body.dataset.clicks=String(Number(document.body.dataset.clicks)+1));true", &page.session)?;
            let snapshot = page.snapshot()?;
            let context = page
                .observation_context()
                .map(|(world, loader)| (world, loader.to_owned()));
            let target = offered_control(&snapshot, "Section")?.unwrap();
            let choice = snapshot["choices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|choice| choice["id"] == target)
                .unwrap();
            let destination = choice["effect"]["href"].as_str().unwrap().to_owned();
            assert_eq!(destination, format!("{}/#section", server.url));
            page.act("click", &target, None)?;
            let after = page.snapshot()?;
            assert_eq!(after["url"], destination);
            assert_eq!(
                page.observation_context(),
                context
                    .as_ref()
                    .map(|(world, loader)| (*world, loader.as_str()))
            );
            assert_eq!(page.eval("document.body.dataset.clicks")?, "1");
            assert!(page.read_public_checks(&[json!({"kind":"route","expected":destination})])?);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_waits_for_one_slow_direct_get_and_observes_the_destination() -> BrowserResult<()>
    {
        use std::sync::atomic::Ordering;
        let server = HttpProbe::start_with_route_delay(None, Duration::from_millis(3400))?;
        let expected = format!("{}/route-destination", server.url);
        run_navigation_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                page.track_navigation_announcements();
                let initial = page.snapshot()?;
                let target = offered_control(&initial, "Details")?
                    .ok_or_else(|| failure("route control missing"))?;
                page.act_guarded_with_precondition(
                    "click",
                    &target,
                    None,
                    Some(super::super::LinkWait::Navigation(&expected)),
                    None,
                    &|| Ok(()),
                )?;
                assert_eq!(page.input_phase(), "completed");
                // Settlement alone never supplies route verification evidence.
                assert_eq!(page.recovery_evidence().effect_correlation, "unknown");
                assert_eq!(page.recovery_evidence().route_basis, "none");
                let destination = page.snapshot_after_action_guarded(&|| Ok(()))?;
                assert_ne!(destination["url"], initial["url"]);
                assert_eq!(destination["url"], expected);
                assert!(destination.to_string().contains("Exact destination"));
                assert_eq!(
                    page.eval("({press:Number(sessionStorage.press),release:Number(sessionStorage.release)})")?,
                    json!({"press":1,"release":1})
                );
                Ok(())
            },
        )?;
        assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
        assert_eq!(server.posts.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_cannot_resume_on_the_source_after_a_slow_204() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let server = HttpProbe::start_with_route_delay(None, Duration::from_millis(3500))?;
        let expected = format!("{}/empty-route", server.url);
        run_navigation_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(20),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                page.track_navigation_announcements();
                page.snapshot()?;
                page.eval("document.querySelector('#details').href='/empty-route';true")?;
                let target = offered_control(&page.snapshot()?, "Details")?
                    .ok_or_else(|| failure("route control missing"))?;
                let error = page
                    .act_guarded_with_precondition(
                        "click",
                        &target,
                        None,
                        Some(super::super::LinkWait::Navigation(&expected)),
                        None,
                        &|| Ok(()),
                    )
                    .expect_err("a drained 204 does not establish a navigation");
                assert_eq!(page.input_phase(), "completed");
                assert!(
                    browser_diagnostics(error.as_ref())
                        .iter()
                        .any(|d| d.stage == "action_settlement")
                );
                assert_eq!(page.eval("Number(sessionStorage.press)")?, 1);
                Ok(())
            },
        )?;
        assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_waits_for_a_write_started_on_hover_before_press() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let expected = format!("{}/route-destination", server.url);
        run_navigation_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                page.track_navigation_announcements();
                let target = offered_control(&page.snapshot()?, "Details")?
                    .ok_or_else(|| failure("route control missing"))?;
                page.eval(
                    r#"(() => {
                    let ready = false;
                    document.querySelector('#details').addEventListener('mouseenter', () => {
                        fetch('/before-link', {method:'POST'}).then(() => {ready = true;});
                        const end = performance.now() + 75;
                        while (performance.now() < end) {}
                    }, {once: true});
                    document.addEventListener('mousedown', () => {sessionStorage.ready = ready;});
                    return true;
                })()"#,
                )?;
                page.act_guarded_with_precondition(
                    "click",
                    &target,
                    None,
                    Some(super::super::LinkWait::Navigation(&expected)),
                    None,
                    &|| Ok(()),
                )?;
                assert_eq!(
                    page.snapshot_after_action_guarded(&|| Ok(()))?["url"],
                    expected
                );
                assert_eq!(page.eval("sessionStorage.ready")?, "true");
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn navigation_drains_a_write_queued_during_the_decision_before_input() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let server = HttpProbe::start(None)?;
        let expected = format!("{}/route-destination", server.url);
        run_navigation_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            "Open Details",
            true,
            |page| {
                page.track_navigation_announcements();
                let target = offered_control(&page.snapshot()?, "Details")?
                    .ok_or_else(|| failure("route control missing"))?;
                page.eval(
                    r#"(() => {
                    let ready = false;
                    fetch('/before-link',{method:'POST'}).then(() => { ready = true; });
                    document.addEventListener('mousedown', () => {sessionStorage.ready = ready;});
                    return true;
                })()"#,
                )?;
                let deadline = Instant::now() + Duration::from_secs(2);
                // Even a write that completed between polls invalidates the old quiet window.
                while page.cdp.navigation_activity == page.cdp.settled_activity
                    && Instant::now() < deadline
                {
                    page.eval("true")?;
                }
                assert_ne!(page.cdp.navigation_activity, page.cdp.settled_activity);
                page.act_guarded_with_precondition(
                    "click",
                    &target,
                    None,
                    Some(super::super::LinkWait::Navigation(&expected)),
                    None,
                    &|| Ok(()),
                )?;
                let snapshot = page.snapshot_after_action_guarded(&|| Ok(()))?;
                assert_eq!(snapshot["url"], expected);
                assert_eq!(page.eval("sessionStorage.ready")?, "true");
                Ok(())
            },
        )?;
        assert_eq!(server.posts.load(Ordering::Acquire), 1);
        assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn route_reconciliation_keeps_ordinary_completion_when_witness_is_unavailable()
    -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let expected = format!("{}/route-destination", server.url);
        run_task_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(10),
            &|| Ok(()),
            |page| {
                let target = offered_control(&page.snapshot()?, "Details")?
                    .ok_or_else(|| failure("route control missing"))?;
                page.eval("globalThis.setTimeout=()=>undefined;true")?;
                page.act_guarded_for_route("click", &target, None, Some(&expected), &|| Ok(()))?;
                assert!(
                    !page
                        .cdp
                        .route_navigation
                        .as_ref()
                        .unwrap()
                        .native_default_click
                );
                page.snapshot()?;
                assert!(page.read_public_checks(&[
                    json!({"kind":"text","target":"#status","expected":"Exact destination"})
                ])?);
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn route_reconciliation_observes_one_completed_native_anchor_navigation() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let server = HttpProbe::start_with_route_delay(None, Duration::from_millis(6400))?;
        let expected = format!("{}/route-destination", server.url);
        run_task_scenario(
            &format!("{}/route-start", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            |page| {
                let target = offered_control(&page.snapshot()?, "Details")?
                    .ok_or_else(|| failure("route control missing"))?;
                let error = page
                    .act_guarded_for_route("click", &target, None, Some(&expected), &|| Ok(()))
                    .unwrap_err();
                assert_eq!(page.input_phase(), "completed");
                let witness = page.cdp.route_navigation.as_ref().unwrap();
                assert!(witness.anchor_requested && !witness.invalidated);
                assert!(
                    page.reconcile_completed_route(error.as_ref(), &expected, &|| Ok(()))?
                        .is_confirmed()
                );
                let proof = page.recovery_evidence();
                assert_eq!(proof.input_phase, "completed");
                assert_eq!(proof.released_controls, "acknowledged");
                assert_eq!(proof.cdp, "responsive_at_reconciliation");
                assert_eq!(proof.origin_guard, "verified_at_reconciliation");
                assert_eq!(proof.effect_correlation, "exact_native_route");
                assert_eq!(proof.route_basis, "pending_document_commit");
                assert!(
                    !page
                        .reconcile_completed_route(error.as_ref(), &expected, &|| Ok(()))?
                        .is_confirmed()
                );
                page.snapshot()?;
                assert!(page.read_public_checks(&[
                    json!({"kind":"text","target":"#status","expected":"Exact destination"})
                ])?);
                assert_eq!(page.eval("({press:Number(sessionStorage.press),release:Number(sessionStorage.release)})")?, json!({"press":1,"release":1}));
                Ok(())
            },
        )?;
        assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
        assert_eq!(server.posts.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn route_reconciliation_rejects_a_scripted_route_and_wrong_expected_route() -> BrowserResult<()>
    {
        use std::sync::atomic::Ordering;
        for variant in ["wrong_expected", "scripted", "timer_anchor"] {
            let server = HttpProbe::start_with_route_delay(None, Duration::from_millis(6400))?;
            let expected = format!("{}/route-destination", server.url);
            run_task_scenario(
                &format!("{}/route-start", server.url),
                Duration::from_secs(15),
                &|| Ok(()),
                |page| {
                    let target = offered_control(&page.snapshot()?, "Details")?
                        .ok_or_else(|| failure("route control missing"))?;
                    if variant == "scripted" {
                        page.eval("(() => {document.querySelector('#details').onclick=event=>{event.preventDefault();location.href=event.currentTarget.href};return true})()")?;
                    } else if variant == "timer_anchor" {
                        page.eval("(() => {document.querySelector('#details').onclick=event=>{event.preventDefault();const href=event.currentTarget.href;setTimeout(()=>{const other=document.createElement('a');other.href=href;document.body.append(other);other.click()},0)};return true})()")?;
                    }
                    let error = page
                        .act_guarded_for_route("click", &target, None, Some(&expected), &|| Ok(()))
                        .unwrap_err();
                    let requested = if variant == "wrong_expected" {
                        format!("{}/other", server.url)
                    } else {
                        expected.clone()
                    };
                    assert!(
                        !page
                            .reconcile_completed_route(error.as_ref(), &requested, &|| Ok(()))?
                            .is_confirmed()
                    );
                    let proof = page.recovery_evidence();
                    assert_eq!(proof.effect_correlation, "unknown");
                    assert_eq!(proof.cdp, "unknown");
                    assert_eq!(proof.origin_guard, "configured");
                    Ok(())
                },
            )?;
            assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn route_reconciliation_honors_its_bound_and_original_guard() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        for cancelled in [false, true] {
            let server = HttpProbe::start_with_route_delay(None, Duration::from_secs(8))?;
            let expected = format!("{}/route-destination", server.url);
            run_task_scenario(
                &format!("{}/route-start", server.url),
                Duration::from_secs(15),
                &|| Ok(()),
                |page| {
                    let target = offered_control(&page.snapshot()?, "Details")?
                        .ok_or_else(|| failure("route control missing"))?;
                    let error = page
                        .act_guarded_for_route("click", &target, None, Some(&expected), &|| Ok(()))
                        .unwrap_err();
                    let started = Instant::now();
                    let result = page.reconcile_completed_route(error.as_ref(), &expected, &|| {
                        if cancelled {
                            Err(failure("cancelled"))
                        } else {
                            Ok(())
                        }
                    });
                    assert!(result.is_err());
                    assert!(started.elapsed() < Duration::from_millis(1500));
                    assert_eq!(
                        result.unwrap_err().to_string(),
                        if cancelled {
                            "cancelled"
                        } else {
                            "network settlement deadline exceeded"
                        }
                    );
                    Ok(())
                },
            )?;
            assert_eq!(server.route_hits.load(Ordering::Acquire), 1);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_rejects_same_url_reload_before_the_first_capture() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let server = HttpProbe::start(None)?;
        let captured = std::cell::Cell::new(false);
        let result = run_extraction_scenario(
            &format!("{}/extract-reload", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            None,
            None,
            |page| {
                page.capture_extraction("main", &[], &|| Ok(()))?;
                captured.set(true);
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "document_changed");
        assert!(!captured.get());
        assert_eq!(
            server.reloads.load(Ordering::Acquire),
            1,
            "reload reached the origin"
        );

        let server = HttpProbe::start(None)?;
        let mut chrome = OwnedChrome::launch()?;
        let result = (|| {
            let endpoint = chrome.debugging_endpoint(Instant::now() + Duration::from_secs(15))?;
            let result = run_existing_endpoint_with_access(
                &endpoint,
                &format!("{}/extract-reload", server.url),
                Duration::from_secs(15),
                &|| Ok(()),
                (
                    ExistingTabPresentation::Background,
                    PageAccess::Extraction(None),
                ),
                enable_background_focus,
                |page| page.capture_extraction("main", &[], &|| Ok(())),
            );
            assert_eq!(result.unwrap_err().to_string(), "document_changed");
            assert_eq!(
                server.reloads.load(Ordering::Acquire),
                1,
                "reload reached the origin"
            );
            Ok(())
        })();
        let cleanup = chrome.finish();
        combine_owned_cleanup(result, cleanup)
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_rejects_document_open_before_the_first_capture() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let result = run_extraction_scenario(
            &format!("{}/extract-rewrite", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            None,
            None,
            |page| page.capture_extraction("main", &[], &|| Ok(())),
        );
        assert_eq!(result.unwrap_err().to_string(), "document_changed");
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_preserves_the_full_fragment_for_scope_and_strips_it_from_export()
    -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let url = format!("{}/extract#part", server.url);
        let timeout = Duration::from_secs(15);
        run_extraction_scenario(&url, timeout, &|| Ok(()), None, None, |page| {
            let (raw, _) = page.capture_extraction("main", &[], &|| Ok(()))?;
            assert_eq!(raw["url"], url);
            assert_eq!(raw["data"]["text"], "Visible Alpha");
            page.check_extraction_document(&|| Ok(()))?;
            let bytes = crate::page_extraction::encode(&raw, "main", 10000, None)?;
            let artifact: Value = serde_json::from_slice(&bytes)?;
            assert_eq!(artifact["url"], format!("{}/extract", server.url));
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_check_for_appended_value_distinguishes_page_text_from_schema() -> BrowserResult<()>
    {
        use crate::task_runner::{
            ActionMenu, RunControl, TaskExecution, execute_with_existing_tab,
        };
        struct Approve;
        impl RunControl for Approve {
            fn cancelled(&self) -> bool {
                false
            }
            fn approve(&self, proposal: Value) -> Result<(), &'static str> {
                assert_eq!(proposal["append_query"], "stamp");
                Ok(())
            }
        }
        let server = HttpProbe::start(None)?;
        // Supply the grant directly so the HTTP loopback fixture needs no
        // exception to the public HTTPS page-rule parser.
        let run = |query: &str| {
            execute_with_existing_tab(
                &json!({"goal":"Read the result","start_url":format!("{}/stamp?q={query}",server.url),
                    "extract":{"mode":"main"}}),
                TaskExecution::Extract(Some(PageGrant::AppendQuery("stamp".into()))),
                &Approve,
                ExistingTabPresentation::Foreground,
                ActionMenu::All,
            )
        };
        let clean = run("clean");
        assert_eq!(clean.terminal, "completed_unverified", "{:?}", clean.reason);
        let artifact: Value = serde_json::from_slice(&clean.artifacts[0].1)?;
        assert_eq!(artifact["url"], format!("{}/stamp", server.url));
        assert_eq!(artifact["data"]["text"], "Clean");
        let echo = run("echo");
        assert_eq!(echo.reason.as_deref(), Some("privacy_blocked"));
        assert!(echo.artifacts.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_checks_observe_the_same_turn_as_the_capture() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let url = format!("{}/extract", server.url);
        let checks = [json!({"kind":"text","target":"main","expected":"Late result"})];
        run_extraction_scenario(
            &url,
            Duration::from_secs(15),
            &|| Ok(()),
            None,
            None,
            |page| {
                // Run an update at the first microtask boundary. A separate CDP
                // evaluation for the check would already see the late result.
                let expression = extraction_expression("main", &checks)?;
                let raw = page.cdp.evaluate(&format!(
                "queueMicrotask(() => document.querySelector('main').textContent='Late result'); {expression}"
            ), &page.session)?;
                assert_eq!(raw["data"]["data"]["text"], "Visible Alpha");
                assert_eq!(raw["checks"]["results"], json!([false]));
                let (late, verified) = page.capture_extraction("main", &checks, &|| Ok(()))?;
                assert!(verified);
                assert_eq!(late["data"]["text"], "Late result");
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_waits_for_the_allowed_socket_and_blocks_other_paths() -> BrowserResult<()> {
        use std::net::TcpListener;
        // The public configuration requires HTTPS and WSS. Use loopback
        // transports here to exercise Chrome's actual CSP without a test CA.
        let server = HttpProbe::start(None)?;
        let url = format!("{}/extract", server.url);
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let endpoint = format!("ws://{}/results", listener.local_addr()?);
        let timeout = Duration::from_secs(25);
        let attempt = |page: &mut MatrixPage, path: &str| -> BrowserResult<()> {
            let script = format!(
                r#"
                document.addEventListener('securitypolicyviolation', event => {{
                    if (event.violatedDirective === 'connect-src')
                        document.querySelector('main').textContent = 'Denied';
                }});
                new WebSocket({}).onmessage = event => {{
                    setTimeout(() => document.querySelector('main').textContent = event.data, 250);
                }};
                true
            "#,
                json!(path)
            );
            page.cdp.evaluate(&script, &page.session)?;
            Ok(())
        };
        run_extraction_scenario(&url, timeout, &|| Ok(()), None, None, |page| {
            attempt(page, &endpoint)?;
            let (raw, _) = page
                .capture_extraction("main", &[], &|| Ok(()))
                .expect("capture test document");
            assert_eq!(raw["data"]["text"], "Denied");
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            Ok(())
        })?;
        let grant = PageGrant::WebSocket(endpoint.clone());
        run_extraction_scenario(&url, timeout, &|| Ok(()), None, Some(&grant), |page| {
            // A CDP-fulfilled document can have unknown address space. Grant
            // loopback only to this fixture origin in its disposable context.
            let target = page
                .cdp
                .call("Target.getTargetInfo", json!({}), Some(&page.session))?;
            let context = string_field(&target["targetInfo"], "browserContextId")?;
            page.cdp
                .call(
                    "Browser.setPermission",
                    json!({
                        "browserContextId":context,"origin":server.url,
                        "permission":{"name":"loopback-network"},"setting":"granted"
                    }),
                    None,
                )
                .expect("allow loopback in the test context");
            attempt(page, &format!("{endpoint}/other"))?;
            page.cdp
                .settle_network_guarded(&|| Ok(()))
                .expect("settle denied connection");
            assert_eq!(
                page.cdp
                    .evaluate("document.querySelector('main').textContent", &page.session)?,
                "Denied"
            );
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            attempt(page, &endpoint)?;
            let peer = thread::spawn(move || -> BrowserResult<()> {
                let until = Instant::now() + Duration::from_secs(5);
                while Instant::now() < until {
                    let (stream, _) = match listener.accept() {
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(STATE_POLL);
                            continue;
                        }
                        result => result?,
                    };
                    stream.set_nonblocking(false)?;
                    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                    // Chrome can close a speculative connection without a request.
                    if stream.peek(&mut [0])? == 0 {
                        continue;
                    }
                    let mut socket = tungstenite::accept(stream)?;
                    for message in ["Working", "Computed result"] {
                        thread::sleep(Duration::from_millis(400));
                        socket.send(tungstenite::Message::Text(message.into()))?;
                    }
                    return Ok(());
                }
                Err(failure("no socket upgrade"))
            });
            let checks = [json!({"kind":"text","target":"main","expected":"Computed result"})];
            let (raw, verified) = page
                .capture_extraction("main", &checks, &|| Ok(()))
                .expect("capture test document");
            assert!(verified);
            peer.join()
                .unwrap()
                .expect("local websocket handshake and delivery");
            assert_eq!(raw["data"]["text"], "Computed result");
            page.check_extraction_document(&|| Ok(()))
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_captures_the_document_and_rejects_later_navigation() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let server = HttpProbe::start(None)?;
        let url = format!("{}/extract", server.url);
        let timeout = Duration::from_secs(15);
        run_extraction_scenario(&url, timeout, &|| Ok(()), None, None, |page| {
            let (raw, _) = page.capture_extraction("main", &[], &|| Ok(()))?;
            assert_eq!(raw["url"], url);
            assert_eq!(raw["title"], "Extraction");
            assert_eq!(raw["data"]["text"], "Visible Alpha");
            assert!(page.read_public_checks(&[
                json!({"kind":"text","target":"#network","expected":"Blocked"})
            ])?);
            page.check_extraction_document(&|| Ok(()))?;
            assert_eq!(server.posts.load(Ordering::Acquire), 0);
            page.cdp.evaluate(
                "history.pushState({},'', '/changed');history.replaceState({},'', '/extract');true",
                &page.session,
            )?;
            assert_eq!(
                page.check_extraction_document(&|| Ok(()))
                    .unwrap_err()
                    .to_string(),
                "document_changed"
            );
            Ok(())
        })?;
        assert_eq!(server.posts.load(Ordering::Acquire), 0);

        run_extraction_scenario(&url, timeout, &|| Ok(()), None, None, |page| {
            page.capture_extraction("text", &[], &|| Ok(()))?;
            page.cdp
                .call("Page.reload", json!({}), Some(&page.session))?;
            assert_eq!(
                page.check_extraction_document(&|| Ok(()))
                    .unwrap_err()
                    .to_string(),
                "document_changed"
            );
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_existing_session_retains_its_other_targets() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let mut chrome = OwnedChrome::launch()?;
        let result = (|| {
            let endpoint = chrome.debugging_endpoint(Instant::now() + Duration::from_secs(15))?;
            let mut witness = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(20))?;
            let mut before = target_inventory(&mut witness)?;
            before.sort();
            run_existing_endpoint_with_access(
                &endpoint,
                &format!("{}/extract", server.url),
                Duration::from_secs(12),
                &|| Ok(()),
                (
                    ExistingTabPresentation::Background,
                    PageAccess::Extraction(None),
                ),
                enable_background_focus,
                |page| {
                    assert_eq!(
                        page.capture_extraction("main", &[], &|| Ok(()))?.0["data"]["text"],
                        "Visible Alpha"
                    );
                    page.check_extraction_document(&|| Ok(()))
                },
            )?;
            let mut after = target_inventory(&mut witness)?;
            after.sort();
            assert_eq!(before, after);
            assert_eq!(server.posts.load(std::sync::atomic::Ordering::Acquire), 0);
            Ok(())
        })();
        let cleanup = chrome.finish();
        combine_owned_cleanup(result, cleanup)
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn extraction_rejects_same_origin_redirect_before_capture() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        let entered = std::cell::Cell::new(false);
        let result = run_extraction_scenario(
            &format!("{}/extract-redirect", server.url),
            Duration::from_secs(15),
            &|| Ok(()),
            None,
            None,
            |_| {
                entered.set(true);
                Ok(())
            },
        );
        assert!(!entered.get());
        assert_eq!(result.unwrap_err().to_string(), "document_changed");
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn ordinary_observation_does_not_wait_for_sse_or_slow_images() -> BrowserResult<()> {
        let server = HttpProbe::start(None)?;
        run_task_scenario(
            &format!("{}/streaming", server.url),
            Duration::from_secs(20),
            &|| Ok(()),
            |page| {
                let streaming = "window.eventsStream?.readyState === EventSource.OPEN && document.getElementById('slow')?.complete === false";
                let mut awaiting = std::collections::HashSet::from(["/events", "/slow-image"]);
                let setup_deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    // Each CDP call also services the request interception on this session.
                    let browser_streaming = page.cdp.evaluate(streaming, &page.session)? == true;
                    for path in server.held_responses.try_iter() {
                        awaiting.remove(path);
                    }
                    if browser_streaming && awaiting.is_empty() {
                        break;
                    }
                    assert!(
                        Instant::now() < setup_deadline,
                        "stream setup timed out: awaiting {awaiting:?}, browser streaming={browser_streaming}"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
                let started = Instant::now();
                page.snapshot()?;
                assert!(page.read_public_checks(&[
                    json!({"kind":"text","target":"#ready","expected":"ready"})
                ])?);
                assert!(
                    started.elapsed() < Duration::from_secs(4),
                    "observation took {:?}",
                    started.elapsed()
                );
                assert_eq!(page.cdp.evaluate(streaming, &page.session)?, true);
                Ok(())
            },
        )
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn isolated_product_filters_foreign_http_before_network() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let foreign = HttpProbe::start(None)?;
        let origin = HttpProbe::start(Some(foreign.url.clone()))?;
        run_task_scenario(
            &format!("{}/fixture", origin.url),
            Duration::from_secs(15),
            &|| Ok(()),
            |page| {
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    page.snapshot()?;
                    if page.eval("document.body.dataset.probeDone==='true'")? == true {
                        // Invoke native form submission from the test page world to
                        // exercise Fetch independently of semantic action prechecks.
                        let _ = page
                            .cdp
                            .evaluate("document.forms[0].submit(); true", &page.session);
                        for _ in 0..3 {
                            let _ = page.cdp.evaluate("location.href", &page.session);
                        }
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "same-origin fetch failed to settle"
                    );
                }
                Ok(())
            },
        )?;
        assert!(
            origin.hits.load(Ordering::Acquire) >= 2,
            "same-origin page and fetch must reach origin"
        );
        assert_eq!(
            foreign.hits.load(Ordering::Acquire),
            0,
            "foreign image/frame/fetch/form contacted upstream"
        );
        let result = run_task_scenario(
            &format!("{}/redirect", origin.url),
            Duration::from_secs(15),
            &|| Ok(()),
            |_| Ok(()),
        );
        assert!(result.is_err(), "off-origin redirect was accepted");
        assert_eq!(
            foreign.hits.load(Ordering::Acquire),
            0,
            "foreign redirect contacted upstream"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn product_response_policy_blocks_workers_popups_and_foreign_sockets() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let foreign = HttpProbe::start(None)?;
        let origin = HttpProbe::start(Some(foreign.url.clone()))?;
        run_task_scenario(
            &format!("{}/protected", origin.url),
            Duration::from_secs(15),
            &|| Ok(()),
            |page| {
                let state = page.snapshot()?;
                let button = state["choices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|item| item["label"] == "Run probes")
                    .unwrap();
                let mut before = target_inventory(&mut page.cdp)?;
                page.act("click", button["id"].as_str().unwrap(), None)?;
                page.snapshot()?;
                assert_eq!(page.cdp.evaluate("window.popupBlocked===true && window.workerBlocked===true && window.socketBlocked===true", &page.session)?,true);
                let mut after = target_inventory(&mut page.cdp)?;
                before.sort();
                after.sort();
                assert_eq!(before, after);
                Ok(())
            },
        )?;
        // Only the document and a possible favicon may reach the origin. In
        // particular, neither a worker script nor popup navigation is loaded.
        assert!(origin.hits.load(Ordering::Acquire) <= 2);
        assert_eq!(foreign.hits.load(Ordering::Acquire), 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn existing_product_filters_foreign_requests_on_its_owned_tab() -> BrowserResult<()> {
        use std::sync::atomic::Ordering;
        let foreign = HttpProbe::start(None)?;
        let origin = HttpProbe::start(Some(foreign.url.clone()))?;
        let mut chrome = OwnedChrome::launch()?;
        let result = (|| {
            let endpoint = chrome.debugging_endpoint(Instant::now() + Duration::from_secs(15))?;
            run_existing_endpoint(
                &endpoint,
                &format!("{}/fixture", origin.url),
                Duration::from_secs(15),
                &|| Ok(()),
                |page| {
                    page.snapshot()?;
                    assert_eq!(page.eval("document.body.dataset.probeDone==='true'")?, true);
                    Ok(())
                },
            )?;
            assert_eq!(foreign.hits.load(Ordering::Acquire), 0);
            let mut owner = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(3))?;
            let _ = owner.call("Browser.close", json!({}), None);
            Ok(())
        })();
        let cleanup = chrome.finish();
        combine_owned_cleanup(result, cleanup)
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn product_fetch_settles_when_the_page_only_reads_response_headers() -> BrowserResult<()> {
        for case in ["styled_filter", "profile_form"] {
            let fixture = crate::matrix_fixtures::start(case)?;
            run_task_scenario(&fixture.url, Duration::from_secs(15), &|| Ok(()), |page| {
                let actions: &[_] = match case {
                    "styled_filter" => &[("click", "닥터자르트", None)],
                    _ => &[
                        ("fill", "Full name", Some("Ada Lovelace")),
                        ("fill", "Email", Some("ada@example.com")),
                        ("select", "Delivery", Some("Express")),
                        ("submit", "Confirm profile", None),
                    ],
                };
                for (operation, label, value) in actions {
                    let id = offered_control(&page.snapshot()?, label)?
                        .ok_or_else(|| failure(format!("missing {case} control: {label}")))?;
                    page.act(operation, &id, *value)?;
                }
                let expected = &fixture.checks[0]["value"];
                let checks = [
                    json!({"kind":"text","target":"#status","expected":expected}),
                    json!({"kind":"route","expected":fixture.url}),
                ];
                assert!(page.read_public_checks(&checks)?);
                assert!(fixture.verify()?);
                Ok(())
            })?;
        }
        Ok(())
    }

    struct AcceptLocalCounter;
    impl crate::task_runner::RunControl for AcceptLocalCounter {
        fn cancelled(&self) -> bool {
            false
        }
        fn approve(&self, _: Value) -> Result<(), &'static str> {
            Ok(())
        }
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn product_fixture_counter_settles_exactly_three_server_effects() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start("counter")?;
        let checks = fixture
            .checks
            .as_array()
            .unwrap()
            .iter()
            .map(|check| {
                json!({
                    "kind":if check["type"]=="url_equals" {"route"}else{"text"},
                    "target":check["target"].as_str().unwrap_or(""),"expected":check["value"]
                })
            })
            .collect::<Vec<_>>();
        let request = json!({"goal":fixture.goal,"start_url":fixture.url,"values":fixture.values,
            "checks":checks,"limits":{"max_seconds":30.0},"privacy":{}});
        let result = crate::task_runner::execute(
            &request,
            crate::provider::Provider::Fixture,
            &AcceptLocalCounter,
        );
        assert_eq!(result.terminal, "verified", "{:?}", result.reason);
        assert_eq!(result.usage["steps"], 3);
        let oracle = fixture.oracle()?;
        assert_eq!(
            oracle["counter"], 3,
            "page completion lag must not authorize a fourth click"
        );
        assert_eq!(oracle["success"], true);
        Ok(())
    }
}
