//! Retained MCP lifecycle with bounded goal calls and request-bound form admission.
use crate::{
    browser::{ExistingTabPresentation, PageGrant, explicit_existing_chrome_available},
    provider::Provider,
    sha256_hex as sha,
    task_runner::{self, ActionMenu, BatchMode, RunControl, TaskExecution, TaskOutcome},
    tool_contracts,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SIMPLE_WAIT: Duration = Duration::from_secs(60);
const FORM_TTL: Duration = Duration::from_secs(120);
const RETENTION: Duration = Duration::from_secs(120);
const MAX_RETAINED_RUNS: usize = 32;
const MAX_RETAINED_BYTES: usize = 100 * 1024 * 1024;
const MAX_IDEMPOTENCY_KEYS: usize = 4096;
const RANGE: usize = 65536;
const MAX_EVIDENCE_ITEMS: usize = 32;
const EVIDENCE_RECORDS_PREFIX: &str = "evidence_records:v1=";
const PREPARATION_COMPLETION: &str = "preparation_sequence:find_open_verified_v1";
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn result_evidence(evidence: Vec<String>) -> Vec<String> {
    if evidence.len() <= MAX_EVIDENCE_ITEMS {
        return evidence;
    }
    // The bundle retains every original record in order. The remaining slots
    // expose recent diagnostics to clients that only inspect individual lines.
    let records = serde_json::to_string(&evidence).expect("string evidence is JSON serializable");
    // Existing qualification requires exactly one completion marker. Retain a
    // second marker too when present so compaction cannot hide a duplicate.
    let mut completion = evidence
        .iter()
        .filter(|record| *record == PREPARATION_COMPLETION)
        .take(2)
        .cloned()
        .collect::<Vec<_>>();
    let mut summary = evidence
        .iter()
        .filter(|record| !record.starts_with("action_trace:") && *record != PREPARATION_COMPLETION)
        .rev()
        .take(MAX_EVIDENCE_ITEMS - 1 - completion.len())
        .cloned()
        .collect::<Vec<_>>();
    summary.reverse();
    completion.extend(summary);
    completion.insert(0, format!("{EVIDENCE_RECORDS_PREFIX}{records}"));
    completion
}

fn new_id(prefix: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{prefix}-{now:x}-{:x}",
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}
fn body(value: Value, error: bool) -> Value {
    json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":error})
}
fn domain(code: &str) -> Value {
    body(json!({"error":code}), true)
}
fn existing_tab_presentation(admission: &str, request: &Value) -> ExistingTabPresentation {
    if admission == "task_scope" && request["mode"] == "existing_chrome" {
        ExistingTabPresentation::Background
    } else {
        ExistingTabPresentation::Foreground
    }
}
fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn protocol_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

enum Event {
    Input(io::Result<String>),
    Outbound(Value),
    Closed,
    Proposal(Value),
    Finished(Box<TaskOutcome>),
}
struct Gate {
    cancelled: AtomicBool,
    answer: Mutex<Option<Result<(), &'static str>>>,
    action_expires: Mutex<Option<Instant>>,
    proposal_correlation: Mutex<Option<String>>,
    ready: Condvar,
    events: mpsc::Sender<Event>,
    deadline: Instant,
}
impl Gate {
    fn answer(&self, answer: Result<(), &'static str>) {
        *self.answer.lock().expect("admission mutex") = Some(answer);
        self.ready.notify_all();
    }
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.answer(Err("cancelled"));
    }
}
impl RunControl for Gate {
    fn cancellation_flag(&self) -> Option<&AtomicBool> {
        Some(&self.cancelled)
    }
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    fn approve(&self, proposal: Value) -> Result<(), &'static str> {
        if let Ok(mut correlation) = self.proposal_correlation.lock() {
            *correlation = None;
        }
        if self.cancelled() {
            return Err("cancelled");
        }
        *self.answer.lock().map_err(|_| "failed")? = None;
        *self.action_expires.lock().map_err(|_| "failed")? = None;
        self.events
            .send(Event::Proposal(proposal))
            .map_err(|_| "cancelled")?;
        let answer = self.answer.lock().map_err(|_| "failed")?;
        let (mut answer, _) = self
            .ready
            .wait_timeout_while(
                answer,
                FORM_TTL.min(self.deadline.saturating_duration_since(Instant::now())),
                |answer| answer.is_none() && !self.cancelled(),
            )
            .map_err(|_| "failed")?;
        if self.cancelled() {
            return Err("cancelled");
        }
        answer.take().unwrap_or(Err("admission_expired"))
    }

    fn proposal_correlation(&self) -> Option<String> {
        self.proposal_correlation.lock().ok()?.clone()
    }

    fn approve_step(&self, proposal: Value) -> Result<Option<Instant>, &'static str> {
        self.approve(proposal)?;
        // The sole worker consumes the deadline before it can submit another proposal.
        Ok(self.action_expires.lock().map_err(|_| "failed")?.take())
    }
}
struct Pending {
    scope: Value,
    expires: Instant,
    presentation: Option<(Value, Value)>,
}
struct Artifact {
    bytes: Vec<u8>,
    media: String,
}

fn artifact_contains_blocked(bytes: &[u8], blocked: &[String]) -> bool {
    blocked.iter().any(|literal| {
        !literal.is_empty()
            && bytes
                .windows(literal.len())
                .any(|window| window == literal.as_bytes())
    })
}

struct Run {
    id: String,
    result: Value,
    pending: Option<Pending>,
    simple_call: Option<(Value, Instant)>,
    initial_confirmation_pending: bool,
    gate: Arc<Gate>,
    worker: Option<JoinHandle<()>>,
    completed: Option<Instant>,
    artifacts: BTreeMap<String, Artifact>,
    blocked: Vec<String>,
    max_stored: usize,
    extraction: bool,
    isolated: bool,
    admission_denial: Option<&'static str>,
    denied_proposal_evidence: Option<String>,
    admitted_origin: Option<String>,
    admitted_operations: Vec<String>,
}
impl Run {
    fn reject_task_scope(&mut self, operation: Option<&str>, cause: &'static str) {
        // Only protocol vocabulary belongs in retained evidence. A proposal may
        // also contain the page label, target, URLs and provided field values.
        let operation = operation
            .filter(|op| {
                matches!(
                    *op,
                    "navigate"
                        | "click"
                        | "fill"
                        | "select"
                        | "enter"
                        | "submit"
                        | "scroll"
                        | "wait"
                        | "read"
                )
            })
            .unwrap_or("unknown");
        self.denied_proposal_evidence = Some(format!(
            "task_scope_denied operation={operation} cause={cause}"
        ));
        self.gate.answer(Err("task_scope_expansion_required"));
    }

    fn snapshot(&self) -> Value {
        body(
            json!({"result":self.result,"pending_proposal":self.pending.as_ref().map(|pending|&pending.scope)}),
            false,
        )
    }
}
// Only the operator can grant an isolated task one extra capability per page.
#[derive(Default)]
struct PageRules(BTreeMap<String, PageGrant>);

impl PageRules {
    fn exact_url(value: &str, prefix: &str) -> Option<reqwest::Url> {
        // A trailing slash in CSP would grant an entire path prefix.
        let rest = value.strip_prefix(prefix)?;
        if !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_/~".contains(&b))
            || rest.contains("//")
            || rest.ends_with('/')
        {
            return None;
        }
        let url = reqwest::Url::parse(value).ok()?;
        if url.as_str() != value
            || url.domain()?.split('.').any(|label| {
                label.is_empty()
                    || label.contains('_')
                    || label.contains('~')
                    || label.starts_with('-')
                    || label.ends_with('-')
            })
        {
            return None;
        }
        Some(url)
    }

    fn parse(config: &str) -> Option<Self> {
        let mut rules = BTreeMap::new();
        for line in config.lines() {
            let (page, target) = line.split_once(' ')?;
            let source = Self::exact_url(page, "https://")?;
            let grant = if let Some(key) = target.strip_prefix('+') {
                if key.is_empty()
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                {
                    return None;
                }
                PageGrant::AppendQuery(key.to_owned())
            } else if target.starts_with("wss://") {
                Self::exact_url(target, "wss://")?;
                PageGrant::WebSocket(target.to_owned())
            } else {
                let destination = Self::exact_url(target, "https://")?;
                if destination.origin() != source.origin() || target == page {
                    return None;
                }
                PageGrant::Redirect(target.to_owned())
            };
            if rules.insert(page.to_owned(), grant).is_some() {
                return None;
            }
        }
        (!rules.is_empty()).then_some(Self(rules))
    }

    fn grant_for(&self, request: &Value) -> Option<PageGrant> {
        let url = request["start_url"].as_str()?;
        if request.get("mode").is_some_and(|mode| mode != "isolated") || url.contains('#') {
            return None;
        }
        let grant = self.0.get(url.split('?').next()?)?;
        match grant {
            PageGrant::Redirect(_) if url.contains('?') => return None,
            PageGrant::Redirect(_) => {}
            _ if !request["extract"].is_object() => return None,
            PageGrant::AppendQuery(key) => {
                let parsed = reqwest::Url::parse(url).ok()?;
                if parsed.query()?.is_empty()
                    || parsed.query_pairs().any(|(name, _)| name == key.as_str())
                {
                    return None;
                }
            }
            _ => {}
        }
        Some(grant.clone())
    }
}

struct Server {
    batch_mode: BatchMode,
    initialized: bool,
    received_initialize: bool,
    form: bool,
    provider: Option<Provider>,
    page_rules: PageRules,
    mode: String,
    run: Option<Run>,
    retained: BTreeMap<String, Run>,
    instance_id: String,
    idempotency: BTreeMap<String, IdempotencyRecord>,
    events: mpsc::Sender<Event>,
}
struct IdempotencyRecord {
    request_digest: String,
    run_id: String,
}
impl Server {
    fn new(mode: &str, events: mpsc::Sender<Event>) -> Self {
        Self {
            batch_mode: BatchMode::Off,
            initialized: false,
            received_initialize: false,
            form: false,
            provider: Provider::from_production_environment().ok(),
            page_rules: PageRules::default(),
            mode: mode.to_owned(),
            run: None,
            retained: BTreeMap::new(),
            instance_id: format!("{}-{:x}", new_id("server"), std::process::id()),
            idempotency: BTreeMap::new(),
            events,
        }
    }
    fn message(&mut self, message: &Value) -> Option<Value> {
        if message["jsonrpc"] != "2.0" {
            return Some(protocol_error(
                &Value::Null,
                -32600,
                "Invalid JSON-RPC message.",
            ));
        }
        let Some(method) = message["method"].as_str() else {
            return self.form_response(message);
        };
        let args = &message["params"];
        let Some(id) = message.get("id") else {
            if method == "notifications/initialized" && self.received_initialize {
                self.initialized = true;
            }
            if method == "notifications/cancelled" {
                let cancel = self
                    .run
                    .as_ref()
                    .and_then(|run| run.pending.as_ref())
                    .and_then(|p| p.presentation.as_ref())
                    .is_some_and(|(call, _)| args.get("requestId") == Some(call));
                let cancel = cancel
                    || self.run.as_ref().is_some_and(|run| {
                        run.simple_call
                            .as_ref()
                            .is_some_and(|(call, _)| args.get("requestId") == Some(call))
                    });
                if cancel {
                    self.cancel("cancelled");
                }
            }
            return None;
        };
        if !id.is_string() && !id.is_i64() && !id.is_u64() {
            return Some(protocol_error(&Value::Null, -32600, "Invalid request ID."));
        }
        if method == "initialize" {
            if self.received_initialize {
                return Some(protocol_error(id, -32600, "Already initialized."));
            }
            if !args["protocolVersion"].is_string() {
                return Some(protocol_error(id, -32602, "Missing protocol version."));
            }
            self.received_initialize = true;
            self.form = args["capabilities"]["elicitation"]
                .as_object()
                .is_some_and(|caps| {
                    caps.is_empty() || caps.get("form").is_some_and(Value::is_object)
                });
            return Some(reply(
                id,
                json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"decision-browser","version":env!("CARGO_PKG_VERSION")}}),
            ));
        }
        if method == "ping" {
            return Some(reply(id, json!({})));
        }
        if !self.initialized {
            return Some(protocol_error(id, -32002, "Session not initialized."));
        }
        if method == "tools/list" {
            return Some(reply(id, json!({"tools":tool_contracts::tools()})));
        }
        if method != "tools/call" {
            return Some(protocol_error(id, -32601, "Method not found."));
        }
        let name = args["name"].as_str().unwrap_or("");
        let default_args = json!({});
        let params = args.get("arguments").unwrap_or(&default_args);
        if tool_contracts::validate(name, params).is_err() {
            return Some(protocol_error(id, -32602, "Invalid tool arguments."));
        }
        if name == "capabilities" {
            return Some(reply(id, self.capabilities()));
        }
        if name == "start_task" {
            return Some(reply(id, self.start(params)));
        }
        if name == "browser_run" {
            let request = tool_contracts::browser_run_request(params);
            let started = self.start(&json!({"request":request}));
            if started["isError"] == true {
                return Some(reply(id, started));
            }
            self.run.as_mut().expect("started run").simple_call =
                Some((id.clone(), Instant::now() + SIMPLE_WAIT));
            return None;
        }
        self.prune_completed();
        let Some(run) = self.requested_run(params) else {
            return Some(reply(id, domain("unknown")));
        };
        match name {
            "get_task" => Some(reply(id, run.snapshot())),
            "cancel_task" if run.completed.is_some() => Some(reply(id, run.snapshot())),
            "cancel_task" => {
                self.cancel("cancelled");
                Some(reply(id, self.run.as_ref().expect("run").snapshot()))
            }
            "read_artifact" => Some(reply(id, self.artifact(params))),
            "present_admission" if run.completed.is_some() => {
                Some(reply(id, domain("presentation_resolved")))
            }
            "present_admission" => self.present(id, params),
            _ => Some(reply(id, domain("unknown"))),
        }
    }
    fn capabilities(&self) -> Value {
        let modes = if self.mode == "task_scope" && !explicit_existing_chrome_available() {
            &["isolated"][..]
        } else {
            &["isolated", "existing_chrome"][..]
        };
        let mut facts = json!({"modes":modes,"ops":["scroll","wait","navigate","click","fill","select","enter","submit"],"classes":["fixture_mapped","observe_driver","ordinary_admitted","ordinary_task_scoped","ordinary_beta_admitted","consequential","unresolved","owned_loopback_document"],"artifact_read":{"format":"decision-browser-artifact-range-v1","max_chunk_bytes":RANGE,"default_channel":"legacy","channels":["legacy","structured","resource"]},"deferred_consequences":true,"native_human":"NOT_RUN","live_ac10":"NOT_RUN","both_modes":"NOT_RUN","production_ready":false,"admission_mode":self.mode,"human_grant_channel":if self.mode=="standard_form"{json!("standard_mcp_form")}else{Value::Null},"form_candidate_unverified":self.mode=="standard_form"});
        facts["workflows"] = json!({
            "simple":{"tool":"browser_run","wait_seconds":SIMPLE_WAIT.as_secs()},
            "confirmed":{"tool":"start_task","require_confirmation":true}
        });
        facts["server_version"] = json!(env!("CARGO_PKG_VERSION"));
        facts["server_instance_id"] = json!(self.instance_id);
        facts["idempotency"] = json!({
            "scope":"server_instance",
            "max_keys":MAX_IDEMPOTENCY_KEYS,
            "consumed_keys":self.idempotency.len(),
            "key_retention":"process_lifetime",
            "result_retention_seconds":RETENTION.as_secs()
        });
        facts["action_confirmation"] = json!({
            "modes":["isolated"],
            "scope":"single_action",
            "peer_form_supported":self.form,
            "human_grant_channel":if self.form {json!("standard_mcp_form")} else {Value::Null}
        });
        facts["published_form_evidence"] = json!([{
            "release_version": "0.4.0",
            "binary_sha256": "f3282683483d16b9d6db028a17f92bae3fa4a456d76ba0ba3058c34fe475c114",
            "platform": "macos",
            "architecture": "aarch64",
            "client": "codex-cli",
            "client_version": "0.172.0",
            "admission_mode": "standard_form",
            "browser_mode": "isolated",
            "manual_reviewed_values": [true, false],
            "report_path": "docs/benchmarks/2026-12-01-product-0.4.0/report.md"
        }]);
        facts["extract"] = json!({
            "version":1,"modes":["main","text","links","tables"],
            "default_max_bytes":tool_contracts::EXTRACT_DEFAULT_MAX_BYTES,
            "max_bytes":tool_contracts::EXTRACT_MAX_BYTES
        });
        let status = crate::provider::production_provider_status();
        if let Some(status) = status.as_object() {
            for (key, value) in status {
                facts[key] = value.clone();
            }
        }
        facts["live_status"] = json!(if facts["provider_ready"] == true {
            "PREREQUISITES_PRESENT"
        } else {
            "BLOCKED"
        });
        body(facts, false)
    }
    fn requested_run(&self, args: &Value) -> Option<&Run> {
        if let Some(id) = args["run_id"].as_str() {
            return self
                .run
                .as_ref()
                .filter(|run| run.id == id)
                .or_else(|| self.retained.get(id));
        }
        self.run
            .as_ref()
            .or_else(|| self.retained.values().max_by_key(|run| run.completed))
    }
    fn prune_completed(&mut self) {
        let unexpired = |run: &Run| {
            run.completed
                .is_none_or(|completed| completed.elapsed() < RETENTION)
        };
        self.retained.retain(|_, run| unexpired(run));
        if self.run.as_ref().is_some_and(|run| !unexpired(run)) {
            self.run = None;
        }
    }
    fn start(&mut self, args: &Value) -> Value {
        self.prune_completed();
        let request = &args["request"];
        let keyed = args["idempotency_key"]
            .as_str()
            .map(|key| (key.to_owned(), tool_contracts::task_digest(request)));
        if keyed.is_some() && args["server_instance_id"] != self.instance_id {
            return domain("server_instance_mismatch");
        }
        if let Some((key, digest)) = &keyed {
            if let Some(record) = self.idempotency.get(key) {
                if &record.request_digest != digest {
                    return domain("idempotency_conflict");
                }
                return self
                    .requested_run(&json!({"run_id":record.run_id}))
                    .map(Run::snapshot)
                    .unwrap_or_else(|| domain("idempotency_expired"));
            }
            if self.idempotency.len() >= MAX_IDEMPOTENCY_KEYS {
                return domain("idempotency_capacity");
            }
        }
        if self.mode == "task_scope"
            && request["mode"] == "existing_chrome"
            && !explicit_existing_chrome_available()
        {
            return domain("task_scope_existing_chrome_unavailable");
        }
        if self.run.as_ref().is_some_and(|run| run.completed.is_none()) {
            return domain("busy");
        }
        let initial_confirmation_pending = request["require_confirmation"] == true;
        if initial_confirmation_pending && !self.form {
            return domain("no_supported_human_grant_channel");
        }
        let extraction = request.get("extract").is_some();
        let execution = match (extraction, self.provider) {
            (true, _) => TaskExecution::Extract(self.page_rules.grant_for(request)),
            (false, Some(provider)) => {
                let redirect = match self.page_rules.grant_for(request) {
                    Some(PageGrant::Redirect(target)) => Some(target),
                    _ => None,
                };
                TaskExecution::Model(provider, redirect)
            }
            (false, None) => return domain("provider_unavailable"),
        };
        let mut max_stored = request["limits"]["max_stored_bytes"]
            .as_u64()
            .unwrap_or(10485760) as usize;
        if extraction {
            max_stored = max_stored.min(
                request["extract"]["max_bytes"]
                    .as_u64()
                    .unwrap_or(tool_contracts::EXTRACT_DEFAULT_MAX_BYTES) as usize,
            );
        }
        let retained_bytes = self
            .retained
            .values()
            .chain(self.run.iter())
            .flat_map(|run| run.artifacts.values())
            .map(|artifact| artifact.bytes.len())
            .sum::<usize>();
        if self.retained.len() + usize::from(self.run.is_some()) >= MAX_RETAINED_RUNS
            || max_stored > MAX_RETAINED_BYTES.saturating_sub(retained_bytes)
        {
            return domain("retention_limit");
        }
        let id = new_id("run");
        if let Some((key, request_digest)) = keyed {
            self.idempotency.insert(
                key,
                IdempotencyRecord {
                    request_digest,
                    run_id: id.clone(),
                },
            );
        }
        let gate = Arc::new(Gate {
            cancelled: AtomicBool::new(false),
            answer: Mutex::new(None),
            action_expires: Mutex::new(None),
            proposal_correlation: Mutex::new(None),
            ready: Condvar::new(),
            events: self.events.clone(),
            deadline: Instant::now()
                + Duration::from_secs_f64(
                    request["limits"]["max_seconds"].as_f64().unwrap_or(120.0),
                ),
        });
        let presentation = existing_tab_presentation(&self.mode, request);
        let batch_mode = self.batch_mode;
        let menu = if self.mode == "task_scope" && !self.form {
            ActionMenu::WithoutOpaque
        } else {
            ActionMenu::All
        };
        let request = request.clone();
        let isolated = request["mode"] != "existing_chrome";
        let result = json!({"run_id":id,"terminal":"queued","functional":"not_run","visual_diagnostic":if request["visual"]==true{"not_run"}else{"not_requested"},"usage":{"calls":0,"input_bytes":0,"output_bytes":0,"steps":0,"stored_bytes":0},"timings":{},"artifact_ids":[],"reason":"preparing_admission","recovery":null,"admission_class":"unresolved","effect_guarantee":"none","development_only":false,"last_url":null,"evidence":[],"verification":{"page_checks":"not_run","external_effect":"unknown"}});
        let blocked = request["privacy"]["blocked_literals"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let worker_gate = gate.clone();
        let events = self.events.clone();
        let worker = thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                task_runner::execute_with_policy(
                    &request,
                    execution,
                    worker_gate.as_ref(),
                    presentation,
                    menu,
                    batch_mode,
                )
            })).unwrap_or_else(|_| TaskOutcome {
                terminal:"outcome_unknown".to_owned(), functional:"failed".to_owned(), visual_diagnostic:if request["visual"]==true {"not_run".to_owned()} else {"not_requested".to_owned()},
                reason:Some("cleanup_unknown".to_owned()), last_url:None,
                usage:json!({"calls":0,"steps":0,"input_bytes":0,"output_bytes":0,"stored_bytes":0}),
                timings:json!({}), evidence:Vec::new(), recovery:None, artifacts:Vec::new()
            });
            let _ = events.send(Event::Finished(Box::new(outcome)));
        });
        if let Some(previous) = self.run.take() {
            self.retained.insert(previous.id.clone(), previous);
        }
        self.run = Some(Run {
            id,
            result,
            pending: None,
            simple_call: None,
            initial_confirmation_pending,
            gate,
            worker: Some(worker),
            completed: None,
            artifacts: BTreeMap::new(),
            blocked,
            max_stored,
            extraction,
            isolated,
            admission_denial: None,
            denied_proposal_evidence: None,
            admitted_origin: None,
            admitted_operations: Vec::new(),
        });
        self.run.as_ref().expect("run").snapshot()
    }
    fn proposal(&mut self, proposal: Value) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if run.gate.cancelled() {
            run.gate.answer(Err("cancelled"));
            return;
        }
        if Instant::now() >= run.gate.deadline {
            run.gate.answer(Err("admission_expired"));
            return;
        }
        if run.pending.is_some() {
            return;
        }
        if self.mode == "task_scope" {
            let navigation = proposal["kind"] == "alpha";
            if navigation {
                let Some(origin) = proposal["origin"].as_str() else {
                    run.reject_task_scope(Some("navigate"), "origin_not_admitted");
                    return;
                };
                if run
                    .admitted_origin
                    .as_deref()
                    .is_some_and(|admitted| admitted != origin)
                {
                    run.reject_task_scope(Some("navigate"), "origin_not_admitted");
                    return;
                }
                run.admitted_origin = Some(origin.to_owned());
            } else {
                let within_origin = run.admitted_origin.as_deref().is_some_and(|origin| {
                    proposal["document_origin"].as_str() == Some(origin)
                        && proposal["destination_origin"].as_str() == Some(origin)
                });
                let cause = match (within_origin, proposal["classification"].as_str()) {
                    (false, _) => Some("origin_not_admitted"),
                    (true, Some("unresolved"))
                        if run.isolated
                            && proposal["kind"] == "beta"
                            && proposal["action_confirmation_eligible"] == true
                            && matches!(
                                proposal["operation"].as_str(),
                                Some("click" | "fill" | "select" | "enter" | "submit")
                            )
                            && ["url", "destination_url"].into_iter().all(|field| {
                                proposal[field]
                                    .as_str()
                                    .and_then(|url| crate::native_policy::validate_url(url).ok())
                                    .is_some_and(|url| {
                                        Some(url.origin().ascii_serialization().as_str())
                                            == run.admitted_origin.as_deref()
                                    })
                            }) =>
                    {
                        None
                    }
                    (true, Some("unresolved")) => Some("unresolved_effect"),
                    (true, Some("ordinary")) => None,
                    _ => Some("classification_not_admitted"),
                };
                if let Some(cause) = cause {
                    run.reject_task_scope(proposal["operation"].as_str(), cause);
                    return;
                }
            }
            if proposal["classification"] != "unresolved"
                && !(navigation && run.initial_confirmation_pending)
            {
                if run.result["admission_class"] != "ordinary_beta_admitted" {
                    run.result["admission_class"] = json!("ordinary_task_scoped");
                }
                run.result["terminal"] = json!("running");
                run.result["reason"] = Value::Null;
                run.gate.answer(Ok(()));
                return;
            }
            if !self.form {
                run.admission_denial = Some("no_supported_human_grant_channel");
                run.result["terminal"] = json!("blocked");
                run.result["reason"] = json!("no_supported_human_grant_channel");
                run.gate.answer(Err("no_supported_human_grant_channel"));
                return;
            }
        }
        if proposal["classification"] == "consequential" {
            run.gate.answer(Err("consequential_action_blocked"));
            return;
        }
        if proposal["kind"] == "beta" && !run.admitted_operations.is_empty() {
            let within_task = run.admitted_origin.as_deref().is_some_and(|origin| {
                proposal["document_origin"].as_str() == Some(origin)
                    && proposal["destination_origin"].as_str() == Some(origin)
            }) && proposal["operation"].as_str().is_some_and(|operation| {
                run.admitted_operations
                    .iter()
                    .any(|allowed| allowed == operation)
            });
            if !within_task {
                run.gate.answer(Err("task_scope_expansion_required"));
                return;
            }
            if proposal["classification"] == "ordinary" {
                run.result["terminal"] = json!("running");
                run.result["reason"] = Value::Null;
                run.gate.answer(Ok(()));
                return;
            }
        }
        let mut scope = if proposal.is_object() {
            proposal
        } else {
            json!({})
        };
        scope["run_id"] = json!(run.id);
        scope["proposal_id"] = json!(new_id("proposal"));
        if let Ok(mut correlation) = run.gate.proposal_correlation.lock() {
            *correlation = scope["proposal_id"].as_str().map(|id| sha(id.as_bytes()));
        }
        scope["expires_at"] = json!(
            seconds()
                + FORM_TTL
                    .min(run.gate.deadline.saturating_duration_since(Instant::now()))
                    .as_secs_f64()
        );
        scope["deadline"] = scope["expires_at"].clone();
        scope["development_only"] = json!(false);
        scope.as_object_mut().expect("scope").remove("digest");
        scope["digest"] = json!(sha(scope.to_string().as_bytes()));
        run.result["terminal"] = json!("awaiting_human_admission");
        run.result["reason"] = json!("awaiting_human_admission");
        run.pending = Some(Pending {
            scope,
            expires: (Instant::now() + FORM_TTL).min(run.gate.deadline),
            presentation: None,
        });
    }
    fn present(&mut self, id: &Value, args: &Value) -> Option<Value> {
        let run = self.run.as_mut().expect("run");
        let Some(pending) = run.pending.as_mut() else {
            return Some(reply(id, domain("presentation_resolved")));
        };
        if args["run_id"] != pending.scope["run_id"]
            || args["proposal_id"] != pending.scope["proposal_id"]
            || args["digest"] != pending.scope["digest"]
        {
            return Some(reply(id, domain("unknown")));
        }
        if pending.presentation.is_some() {
            return Some(reply(id, domain("presentation_busy")));
        }
        if !self.form {
            run.admission_denial = Some("no_supported_human_grant_channel");
            run.result["terminal"] = json!("blocked");
            run.result["reason"] = json!("no_supported_human_grant_channel");
            run.gate.answer(Err("no_supported_human_grant_channel"));
            run.pending = None;
            return Some(reply(id, domain("no_supported_human_grant_channel")));
        }
        if Instant::now() >= pending.expires {
            return Some(reply(id, domain("presentation_resolved")));
        }
        let form_id = json!(new_id("form"));
        pending.presentation = Some((id.clone(), form_id.clone()));
        let action_confirmation = self.mode == "task_scope" && pending.scope["kind"] == "beta";
        let description = if pending.scope["websocket"].is_string() {
            "The isolated page can send and receive messages through the listed WebSocket endpoint. Its server may receive the page query and other data. Review both destinations before allowing access."
        } else if pending.scope["redirect"].is_string() && pending.scope["provider"] != "none" {
            "Accept the listed destination after one initial HTTP redirect. The browser can make same-origin requests before checking the first page. This scope allows ordinary actions at this origin within the displayed limits. Page handlers can cause external effects."
        } else if pending.scope["redirect"].is_string() {
            "Allow one same-origin redirect to the listed destination before the browser binds the document for extraction."
        } else if pending.scope["append_query"].is_string() {
            "Allow one same-origin redirect that only appends the named query parameter before the browser binds the document for extraction."
        } else if action_confirmation {
            "This confirmation allows one browser input operation on the displayed target. The page-defined handler can cause external effects whose outcome remains unknown until independently verified. The document and target are checked again before input."
        } else if pending.scope["kind"] == "alpha"
            && pending.scope["mode"] == "existing_chrome"
            && self.mode == "task_scope"
        {
            "This scope covers ordinary browser actions at this exact origin within the displayed limits using the existing Chrome profile and its account access. Actions with unresolved effects are blocked in this run."
        } else if pending.scope["kind"] == "alpha" && pending.scope["mode"] == "isolated" {
            "This scope covers ordinary browser actions at this exact origin within the displayed limits. Page handlers may cause effects such as autosave. Eligible actions with unresolved effects require a separate confirmation."
        } else {
            "Review the browser action scope below."
        };
        let permission = if action_confirmation {
            "True allows this one browser input operation."
        } else {
            "True allows this scope for this task."
        };
        let search = if pending.scope["kind"] == "alpha" && pending.scope["find"].is_string() {
            if pending.scope["mode"] == "existing_chrome" {
                " After actions, find can send matching offscreen text and nearby context to the model provider, including signed-in content from this Chrome profile."
            } else {
                " After actions, find can send matching offscreen text and nearby context to the model provider."
            }
        } else {
            ""
        };
        let message = format!(
            "{permission} False stops the task. Submit your choice before the displayed deadline. {description}{search} {}",
            pending.scope
        );
        Some(
            json!({"jsonrpc":"2.0","id":form_id,"method":"elicitation/create","params":{"mode":"form","message":message,"requestedSchema":{"type":"object","properties":{"reviewed":{"type":"boolean","title":"Allow this browser action scope?"}},"required":["reviewed"],"additionalProperties":false}}}),
        )
    }
    fn form_response(&mut self, message: &Value) -> Option<Value> {
        let run = self.run.as_mut()?;
        let pending = run.pending.as_ref()?;
        let (call, form) = pending.presentation.as_ref()?;
        if message.get("id") != Some(form) {
            return None;
        }
        let call = call.clone();
        let accepted = Instant::now() < pending.expires
            && !run.gate.cancelled()
            && message.get("error").is_none()
            && message["result"]["action"] == "accept"
            && message["result"]["content"] == json!({"reviewed":true});
        let reason = if Instant::now() >= pending.expires {
            "admission_expired"
        } else if run.gate.cancelled() || message["result"]["action"] == "cancel" {
            "cancelled"
        } else {
            "admission_declined"
        };
        let is_beta = pending.scope["kind"] == "beta";
        if accepted && is_beta {
            // Publish the exact deadline before waking the waiting worker below.
            *run.gate.action_expires.lock().expect("action expiry mutex") = Some(pending.expires);
        }
        if accepted && pending.scope["kind"] == "alpha" {
            if self.mode == "task_scope" {
                run.initial_confirmation_pending = false;
            }
            run.admitted_origin = None;
            run.admitted_operations.clear();
            if pending.scope["mode"] == "isolated" || self.mode == "task_scope" {
                run.admitted_origin = pending.scope["origin"].as_str().map(str::to_owned);
                run.admitted_operations = pending.scope["operations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
            }
        }
        run.pending = None;
        if accepted {
            run.admission_denial = None;
            run.result["admission_class"] = json!(if is_beta {
                "ordinary_beta_admitted"
            } else {
                "ordinary_admitted"
            });
            run.result["terminal"] = json!("running");
            run.result["reason"] = Value::Null;
            if is_beta {
                run.result["effect_guarantee"] = json!("unknown");
            }
            run.gate.answer(Ok(()));
        } else {
            run.admitted_origin = None;
            run.admitted_operations.clear();
            run.admission_denial = Some(reason);
            run.result["terminal"] = json!(if reason == "cancelled" {
                "cancelled"
            } else {
                "blocked"
            });
            run.result["reason"] = json!(reason);
            run.gate.answer(Err(reason));
        }
        Some(reply(&call, run.snapshot()))
    }
    fn cancel(&mut self, reason: &str) {
        if let Some(run) = self.run.as_mut()
            && run.completed.is_none()
        {
            run.gate.cancel();
            run.admitted_origin = None;
            run.admitted_operations.clear();
            if let Some(pending) = run.pending.take()
                && let Some((id, _)) = pending.presentation
            {
                let _ = self
                    .events
                    .send(Event::Outbound(reply(&id, domain("cancelled"))));
            }
            run.result["reason"] = json!(reason);
            run.result["terminal"] = json!("running");
        }
    }
    fn finished(&mut self, mut outcome: TaskOutcome) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if let Some(worker) = run.worker.take() {
            let _ = worker.join();
        }
        if let Some(pending) = run.pending.take()
            && let Some((call, _)) = pending.presentation
        {
            let _ = self.events.send(Event::Outbound(reply(
                &call,
                domain("presentation_resolved"),
            )));
        }
        run.completed = Some(Instant::now());
        run.result["terminal"] = json!(outcome.terminal);
        run.result["functional"] = json!(outcome.functional);
        run.result["visual_diagnostic"] = json!(outcome.visual_diagnostic);
        run.result["reason"] = json!(outcome.reason);
        run.result["last_url"] = json!(outcome.last_url);
        run.result["usage"] = outcome.usage;
        run.result["timings"] = outcome.timings;
        run.result["recovery"] = outcome.recovery.map_or(Value::Null, |recovery| {
            let mut recovery = recovery.to_value();
            recovery["run_id"] = json!(run.id);
            recovery["continuation_available"] = json!(false);
            if matches!(
                recovery["next_action"].as_str(),
                Some("continue_same_run" | "observe_and_repropose")
            ) {
                recovery["next_action"] = json!("inspect_result");
            }
            recovery
        });
        if let Some(evidence) = run.denied_proposal_evidence.take() {
            outcome.evidence.push(evidence);
        }
        run.result["evidence"] = json!(result_evidence(outcome.evidence));
        if let Some(reason) = run.admission_denial
            && run.result["terminal"] != "outcome_unknown"
        {
            run.result["terminal"] = json!(if reason == "cancelled" {
                "cancelled"
            } else {
                "blocked"
            });
            run.result["reason"] = json!(reason);
            run.result["functional"] =
                json!(if run.result["usage"]["steps"].as_u64().unwrap_or(0) == 0 {
                    "not_run"
                } else {
                    "failed"
                });
        }
        if run.extraction
            && matches!(
                run.result["terminal"].as_str(),
                Some("verified" | "completed_unverified")
            )
        {
            let rejection = if run.gate.cancelled() {
                Some(("cancelled", "cancelled"))
            } else if Instant::now() >= run.gate.deadline {
                Some(("limit_exceeded", "budget_limit"))
            } else {
                match outcome.artifacts.as_slice() {
                    [(_, bytes)] if bytes.len() > run.max_stored => {
                        Some(("limit_exceeded", "storage_limit"))
                    }
                    [(_, bytes)] if artifact_contains_blocked(bytes, &run.blocked) => {
                        Some(("blocked", "privacy_blocked"))
                    }
                    [(media, _)] if media == "application/json" => None,
                    _ => Some(("failed", "execution_failed")),
                }
            };
            if let Some((terminal, reason)) = rejection {
                run.result["terminal"] = json!(terminal);
                run.result["reason"] = json!(reason);
                run.result["functional"] = json!("failed");
                run.result["last_url"] = Value::Null;
                run.result["evidence"] = json!([]);
            }
        }
        let mut stored = 0;
        let mut checked_artifact_published = false;
        let publish = !run.extraction
            || matches!(
                run.result["terminal"].as_str(),
                Some("verified" | "completed_unverified")
            );
        for (media, bytes) in outcome.artifacts.into_iter().filter(|_| publish) {
            if bytes.len() > run.max_stored.saturating_sub(stored) {
                continue;
            }
            if artifact_contains_blocked(&bytes, &run.blocked) {
                continue;
            }
            if !checked_artifact_published && media == "application/json" {
                checked_artifact_published = run.extraction
                    || serde_json::from_slice::<Value>(&bytes).is_ok_and(|artifact| {
                        artifact.as_object().is_some_and(|fields| fields.len() == 1)
                            && artifact["checks_passed"]
                                .as_u64()
                                .is_some_and(|checks| checks > 0)
                    });
            }
            stored += bytes.len();
            run.artifacts
                .insert(new_id("artifact"), Artifact { bytes, media });
        }
        run.result["usage"]["stored_bytes"] = json!(stored);
        run.result["artifact_ids"] = json!(run.artifacts.keys().collect::<Vec<_>>());
        let page_checks = match run.result["functional"].as_str() {
            Some("not_run") => "not_run",
            Some("verified")
                if run.result["terminal"] == "verified" && checked_artifact_published =>
            {
                "verified"
            }
            _ => "not_established",
        };
        run.result["verification"] = json!({"page_checks":page_checks,"external_effect":"unknown"});
    }
    fn simple_response(&mut self) -> Option<Value> {
        let run = self.run.as_mut()?;
        let (_, deadline) = run.simple_call.as_ref()?;
        if run.completed.is_none() && run.pending.is_none() && Instant::now() < *deadline {
            return None;
        }
        let (id, _) = run.simple_call.take().expect("outstanding goal call");
        Some(reply(&id, run.snapshot()))
    }
    fn expire(&mut self) -> Option<Value> {
        self.prune_completed();
        let run = self.run.as_mut()?;
        if !run
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.expires)
        {
            return None;
        }
        let pending = run.pending.take().expect("pending");
        run.admitted_origin = None;
        run.admitted_operations.clear();
        run.admission_denial = Some("admission_expired");
        run.gate.answer(Err("admission_expired"));
        run.result["terminal"] = json!("blocked");
        run.result["reason"] = json!("admission_expired");
        pending
            .presentation
            .map(|(call, _)| reply(&call, run.snapshot()))
    }
    fn artifact(&self, args: &Value) -> Value {
        let Some(run) = self.requested_run(args) else {
            return domain("unknown");
        };
        let Some(artifact) = args["artifact_id"]
            .as_str()
            .and_then(|id| run.artifacts.get(id))
        else {
            return domain("failed");
        };
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let limit = args["limit"].as_u64().unwrap_or(RANGE as u64) as usize;
        if offset > artifact.bytes.len() || limit == 0 || limit > RANGE {
            return domain("bad_range");
        }
        let end = offset.saturating_add(limit).min(artifact.bytes.len());
        let channel = args["channel"].as_str().unwrap_or("legacy");
        if channel == "legacy" && (offset != 0 || end < artifact.bytes.len()) {
            return domain("artifact_range_required");
        }
        let chunk = &artifact.bytes[offset..end];
        let encoded = STANDARD.encode(chunk);
        let digest = sha(&artifact.bytes);
        if channel == "legacy" {
            return body(
                json!({"id":args["artifact_id"],"media_type":artifact.media,"sha256":digest,"content":encoded}),
                false,
            );
        }
        let metadata = json!({"format":"decision-browser-artifact-range-v1","id":args["artifact_id"],"media_type":artifact.media,"sha256":digest,"chunk_sha256":sha(chunk),"total_bytes":artifact.bytes.len(),"offset":offset,"next_offset":if end==artifact.bytes.len(){Value::Null}else{json!(end)},"eof":end==artifact.bytes.len()});
        if channel == "structured" {
            let mut data = metadata.clone();
            data["content"] = json!(encoded);
            return json!({"content":[{"type":"text","text":metadata.to_string()}],"structuredContent":data});
        }
        json!({"content":[{"type":"resource","resource":{"uri":format!("decision-browser-artifact://{}/{}?offset={offset}",run.id,args["artifact_id"].as_str().unwrap_or("")),"mimeType":artifact.media,"blob":encoded}}],"structuredContent":metadata})
    }
}
fn write(stdout: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *stdout, value)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}
pub fn serve(admission_mode: &str) -> io::Result<()> {
    if !["standard_form", "task_scope"].contains(&admission_mode) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid admission mode",
        ));
    }
    let batch_mode = std::env::var_os("DECISION_BROWSER_ACTION_BATCHES")
        .map(|raw| {
            raw.to_str().and_then(BatchMode::parse).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid DECISION_BROWSER_ACTION_BATCHES",
                )
            })
        })
        .transpose()?
        .unwrap_or(BatchMode::Off);
    if batch_mode != BatchMode::Off {
        eprintln!("action_batches: {batch_mode:?}");
    }
    let page_rules = std::env::var_os("DECISION_BROWSER_PAGE_RULES")
        .map(|raw| {
            raw.to_str().and_then(PageRules::parse).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid DECISION_BROWSER_PAGE_RULES",
                )
            })
        })
        .transpose()?;
    let (sender, receiver) = mpsc::channel();
    let reader = sender.clone();
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if reader.send(Event::Input(line)).is_err() {
                return;
            }
        }
        let _ = reader.send(Event::Closed);
    });
    let mut server = Server::new(admission_mode, sender);
    server.batch_mode = batch_mode;
    server.page_rules = page_rules.unwrap_or_default();
    let mut output = io::stdout().lock();
    let mut connected = true;
    loop {
        if connected
            && let Some(response) = server.expire()
            && write(&mut output, &response).is_err()
        {
            connected = false;
            server.cancel("cancelled");
        }
        if connected
            && let Some(response) = server.simple_response()
            && write(&mut output, &response).is_err()
        {
            connected = false;
            server.cancel("cancelled");
        }
        if !connected && server.run.as_ref().is_none_or(|run| run.worker.is_none()) {
            break;
        }
        let event = match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        let response = match event {
            Event::Input(line) => match line {
                Ok(line) => match serde_json::from_str::<Value>(&line) {
                    Ok(value) => server.message(&value),
                    Err(_) => Some(protocol_error(&Value::Null, -32700, "Invalid JSON.")),
                },
                Err(_) => {
                    connected = false;
                    server.cancel("cancelled");
                    None
                }
            },
            Event::Closed => {
                connected = false;
                server.cancel("cancelled");
                None
            }
            Event::Outbound(response) => Some(response),
            Event::Proposal(scope) => {
                server.proposal(scope);
                None
            }
            Event::Finished(outcome) => {
                server.finished(*outcome);
                None
            }
        };
        if connected
            && let Some(response) = response
            && write(&mut output, &response).is_err()
        {
            connected = false;
            server.cancel("cancelled");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server() -> Server {
        let (tx, _) = mpsc::channel();
        Server::new("standard_form", tx)
    }
    fn retained(server: &mut Server) {
        let (tx, _) = mpsc::channel();
        server.run = Some(Run {
            id: "run-test".to_owned(),
            result: json!({"run_id":"run-test","terminal":"queued","usage":{"stored_bytes":0},"admission_class":"unresolved"}),
            pending: None,
            simple_call: None,
            initial_confirmation_pending: false,
            gate: Arc::new(Gate {
                cancelled: AtomicBool::new(false),
                answer: Mutex::new(None),
                action_expires: Mutex::new(None),
                proposal_correlation: Mutex::new(None),
                ready: Condvar::new(),
                events: tx,
                deadline: Instant::now() + FORM_TTL,
            }),
            worker: None,
            completed: None,
            artifacts: BTreeMap::new(),
            blocked: Vec::new(),
            max_stored: 10485760,
            extraction: false,
            isolated: true,
            admission_denial: None,
            denied_proposal_evidence: None,
            admitted_origin: None,
            admitted_operations: Vec::new(),
        });
    }

    #[test]
    fn evidence_within_schema_limit_preserves_the_original_lines() {
        for count in [0, 1, 31, 32] {
            let evidence = (0..count)
                .map(|index| format!("record:{index}"))
                .collect::<Vec<_>>();
            assert_eq!(result_evidence(evidence.clone()), evidence);
        }
    }

    #[test]
    fn evidence_overflow_preserves_completion_marker_cardinality() {
        for marker_count in [0, 1, 2, 3] {
            let mut evidence = vec![PREPARATION_COMPLETION.to_owned(); marker_count];
            evidence.extend((0..1000).map(|index| format!("decision:ordinal={index}")));
            let wire = result_evidence(evidence.clone());
            assert_eq!(wire.len(), MAX_EVIDENCE_ITEMS);
            assert_eq!(
                wire.iter()
                    .filter(|record| *record == PREPARATION_COMPLETION)
                    .count(),
                marker_count.min(2)
            );
            let records = serde_json::from_str::<Vec<String>>(
                wire[0].strip_prefix(EVIDENCE_RECORDS_PREFIX).unwrap(),
            )
            .unwrap();
            assert_eq!(records, evidence);
        }
    }

    #[test]
    fn unconfirmed_route_prerequisite_survives_public_result_compaction() {
        let mut server = server();
        retained(&mut server);
        let reason = crate::browser::RouteReconciliationPrerequisite::FrameLoader.evidence();
        let mut evidence = (0..1000)
            .map(|index| format!("action_trace:decision={index} stage=dispatch status=completed"))
            .collect::<Vec<_>>();
        evidence.push(reason.clone());
        evidence.push("browser:action_ordinal=1".to_owned());
        server.finished(TaskOutcome {
            terminal: "outcome_unknown".to_owned(),
            functional: "failed".to_owned(),
            visual_diagnostic: "not_requested".to_owned(),
            reason: Some("action_outcome_unknown".to_owned()),
            last_url: None,
            usage: json!({"steps":1,"calls":1,"stored_bytes":0}),
            timings: json!({}),
            evidence: evidence.clone(),
            recovery: None,
            artifacts: Vec::new(),
        });
        let run = server.run.as_ref().unwrap();
        let published = run.snapshot();
        let wire = published["structuredContent"]["result"]["evidence"]
            .as_array()
            .unwrap();
        assert!(wire.len() <= MAX_EVIDENCE_ITEMS);
        assert!(wire.iter().any(|value| value == &reason));
        let records: Vec<String> = serde_json::from_str(
            wire[0]
                .as_str()
                .unwrap()
                .strip_prefix(EVIDENCE_RECORDS_PREFIX)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(records, evidence);
        assert_eq!(run.result["terminal"], "outcome_unknown");
        assert_eq!(run.result["reason"], "action_outcome_unknown");
        assert!(run.artifacts.is_empty());
        assert_eq!(
            reason,
            "browser:route_reconciliation_unmet prerequisite=frame_loader"
        );
    }

    #[test]
    fn final_evidence_overflow_retains_denial_and_original_artifact_accounting() {
        let mut server = server();
        retained(&mut server);
        let mut evidence = (0..1000)
            .map(|index| format!("action_trace:decision={index} stage=dispatch status=completed"))
            .collect::<Vec<_>>();
        let diagnostics = [
            "checks_passed:1",
            "browser:input_phase=completed",
            "browser:input_may_have_been_dispatched",
            "recovery:confirmed_exact_route",
        ];
        evidence.extend(diagnostics.iter().map(|record| (*record).to_owned()));
        let denial = "task_scope_denied operation=click cause=origin_not_admitted";
        server.run.as_mut().unwrap().denied_proposal_evidence = Some(denial.to_owned());
        let artifact = br#"{"checks_passed":1}"#.to_vec();
        server.finished(TaskOutcome {
            terminal: "outcome_unknown".to_owned(),
            functional: "failed".to_owned(),
            visual_diagnostic: "not_requested".to_owned(),
            reason: Some("action_outcome_unknown".to_owned()),
            last_url: None,
            usage: json!({"steps":1000,"calls":0,"stored_bytes":artifact.len()}),
            timings: json!({}),
            evidence: evidence.clone(),
            recovery: None,
            artifacts: vec![("application/json".to_owned(), artifact.clone())],
        });
        evidence.push(denial.to_owned());
        let run = server.run.as_ref().unwrap();
        let wire = run.result["evidence"].as_array().unwrap();
        let records = serde_json::from_str::<Vec<String>>(
            wire[0]
                .as_str()
                .unwrap()
                .strip_prefix(EVIDENCE_RECORDS_PREFIX)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(records, evidence);
        assert_eq!(wire.len(), diagnostics.len() + 2);
        for record in diagnostics.into_iter().chain([denial]) {
            assert!(wire.iter().any(|item| item == record), "{wire:?}");
        }
        assert_eq!(run.result["terminal"], "outcome_unknown");
        assert_eq!(run.result["reason"], "action_outcome_unknown");
        assert_eq!(run.result["usage"]["stored_bytes"], artifact.len());
        assert_eq!(run.artifacts.len(), 1);
        assert_eq!(run.artifacts.values().next().unwrap().bytes, artifact);
        for tool in tool_contracts::tools() {
            if let Some(schema) =
                tool["outputSchema"]["$defs"]["TaskResult"]["properties"].get("evidence")
            {
                assert_eq!(schema["maxItems"], MAX_EVIDENCE_ITEMS);
                assert!(wire.len() <= schema["maxItems"].as_u64().unwrap() as usize);
                assert!(wire.iter().all(Value::is_string));
            }
        }
    }

    #[test]
    fn extraction_publication_is_atomic_at_completion() {
        for (condition, terminal, reason, published) in [
            ("success", "verified", None, true),
            ("cancel", "cancelled", Some("cancelled"), false),
            ("deadline", "limit_exceeded", Some("budget_limit"), false),
            ("budget", "limit_exceeded", Some("storage_limit"), false),
            ("private", "blocked", Some("privacy_blocked"), false),
            ("cleanup", "outcome_unknown", Some("cleanup_unknown"), false),
        ] {
            let mut server = server();
            retained(&mut server);
            let run = server.run.as_mut().unwrap();
            run.extraction = true;
            match condition {
                "cancel" => run.gate.cancel(),
                "deadline" => Arc::get_mut(&mut run.gate).unwrap().deadline = Instant::now(),
                "budget" => run.max_stored = 1,
                "private" => run.blocked.push("canary".to_owned()),
                _ => {}
            }
            server.finished(TaskOutcome {
                terminal: if condition == "cleanup" {
                    "outcome_unknown"
                } else {
                    "verified"
                }
                .to_owned(),
                functional: "verified".to_owned(),
                visual_diagnostic: "not_requested".to_owned(),
                reason: (condition == "cleanup").then(|| "cleanup_unknown".to_owned()),
                last_url: None,
                usage: json!({"calls":0,"steps":0,"stored_bytes":0}),
                timings: json!({}),
                evidence: Vec::new(),
                recovery: None,
                artifacts: vec![("application/json".to_owned(), b"\"canary\"".to_vec())],
            });
            let run = server.run.as_ref().unwrap();
            assert_eq!(run.result["terminal"], terminal, "{condition}");
            assert_eq!(run.result["reason"], json!(reason), "{condition}");
            assert_eq!(run.artifacts.len(), usize::from(published), "{condition}");
            assert_eq!(
                run.result["usage"]["stored_bytes"],
                if published { 8 } else { 0 },
                "{condition}"
            );
        }
    }

    #[test]
    fn task_scope_refuses_input_without_emitting_a_form() {
        let mut server = server();
        retained(&mut server);
        server.mode = "task_scope".to_owned();
        server.proposal(json!({"kind":"beta","operation":"private unrecognised operation"}));
        let run = server.run.as_ref().unwrap();
        assert!(run.pending.is_none());
        assert_eq!(
            run.denied_proposal_evidence.as_deref(),
            Some("task_scope_denied operation=unknown cause=origin_not_admitted")
        );
        assert_eq!(
            *run.gate.answer.lock().unwrap(),
            Some(Err("task_scope_expansion_required"))
        );
        server.proposal(json!({"kind":"beta","classification":"ordinary","operation":"click"}));
        assert_eq!(
            *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
            Some(Err("task_scope_expansion_required"))
        );
    }
    #[test]
    fn only_task_scoped_work_in_existing_chrome_uses_a_background_tab() {
        for admission in ["task_scope", "standard_form"] {
            for request in [
                json!({}),
                json!({"mode":"isolated"}),
                json!({"mode":"existing_chrome"}),
            ] {
                assert_eq!(
                    matches!(
                        existing_tab_presentation(admission, &request),
                        ExistingTabPresentation::Background
                    ),
                    admission == "task_scope" && request["mode"] == "existing_chrome",
                );
            }
        }
    }

    #[test]
    fn task_scope_requires_the_recorded_origin_and_ordinary_classification() {
        let mut server = server();
        retained(&mut server);
        server.mode = "task_scope".to_owned();
        server.proposal(
            json!({"kind":"alpha","mode":"existing_chrome","origin":"https://example.org"}),
        );
        assert_eq!(
            *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
            Some(Ok(()))
        );
        for operation in ["click", "click", "click", "submit"] {
            server.proposal(ordinary_action(operation));
            let run = server.run.as_ref().unwrap();
            assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
            assert!(run.pending.is_none());
            assert_eq!(run.result["admission_class"], "ordinary_task_scoped");
        }
        for (classification, destination) in [
            ("ordinary", "https://other.example.org"),
            ("consequential", "https://example.org"),
        ] {
            server.proposal(json!({"kind":"beta","classification":classification,"document_origin":"https://example.org","destination_origin":destination,"operation":"click"}));
            assert_eq!(
                *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
                Some(Err("task_scope_expansion_required"))
            );
        }
    }
    #[test]
    fn task_scope_denial_retains_only_the_operation_and_cause() {
        let mut server = server();
        retained(&mut server);
        server.mode = "task_scope".to_owned();
        server.proposal(json!({"kind":"alpha","origin":"https://example.org"}));
        server.proposal(ordinary_action("select"));
        assert_eq!(
            server
                .run
                .as_ref()
                .unwrap()
                .gate
                .answer
                .lock()
                .unwrap()
                .take(),
            Some(Ok(()))
        );
        let mut proposal = ordinary_action("click");
        proposal["classification"] = json!("unresolved");
        proposal["description"] = json!("private label");
        proposal["target"] = json!("private selector");
        proposal["destination_url"] = json!("https://example.org/private-path");
        server.proposal(proposal);
        assert_eq!(
            server
                .run
                .as_ref()
                .unwrap()
                .gate
                .answer
                .lock()
                .unwrap()
                .take(),
            Some(Err("task_scope_expansion_required"))
        );
        server.finished(TaskOutcome {
            terminal: "blocked".into(),
            functional: "not_run".into(),
            visual_diagnostic: "not_requested".into(),
            reason: Some("task_scope_expansion_required".into()),
            last_url: None,
            usage: json!({"steps":1,"stored_bytes":0}),
            timings: json!({}),
            evidence: vec!["Existing observation".into()],
            recovery: None,
            artifacts: vec![],
        });
        let result = &server.run.as_ref().unwrap().snapshot()["structuredContent"]["result"];
        assert_eq!(result["reason"], "task_scope_expansion_required");
        assert_eq!(
            result["evidence"],
            json!([
                "Existing observation",
                "task_scope_denied operation=click cause=unresolved_effect"
            ])
        );
    }
    fn accept_task(server: &mut Server, mode: &str) {
        server.form = true;
        server.proposal(json!({
            "kind":"alpha", "mode":mode, "origin":"https://example.org",
            "operations":["click","fill","wait"]
        }));
        let scope = server
            .run
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .scope
            .clone();
        let form = server
            .present(
                &json!(10),
                &json!({
                    "run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]
                }),
            )
            .unwrap();
        if mode == "isolated" {
            assert!(
                form["params"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("for this task")
            );
        }
        let response = server
            .form_response(&json!({
                "id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}
            }))
            .unwrap();
        assert_eq!(
            response["result"]["structuredContent"]["result"]["terminal"],
            "running"
        );
    }
    fn ordinary_action(operation: &str) -> Value {
        json!({"kind":"beta","classification":"ordinary","operation":operation,
            "document_origin":"https://example.org","destination_origin":"https://example.org"})
    }

    fn start_task_scope(server: &mut Server) {
        retained(server);
        server.mode = "task_scope".to_owned();
        server.proposal(json!({"kind":"alpha","mode":"isolated","origin":"https://example.org"}));
        let run = server.run.as_ref().unwrap();
        assert!(run.pending.is_none());
        assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
    }

    fn confirmable_action() -> Value {
        let mut action = ordinary_action("click");
        action["classification"] = json!("unresolved");
        action["url"] = json!("https://example.org/calendar");
        action["destination_url"] = json!("https://example.org/calendar");
        action["action_confirmation_eligible"] = json!(true);
        action
    }

    fn pending_form(server: &mut Server, call_id: u64) -> Value {
        let scope = server
            .run
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .scope
            .clone();
        server.present(&json!(call_id), &json!({
            "run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]
        })).unwrap()
    }

    #[test]
    fn task_scope_confirmation_resumes_only_the_pending_action_in_the_same_run() {
        let mut server = server();
        server.form = true;
        start_task_scope(&mut server);
        let deadline = server.run.as_ref().unwrap().gate.deadline;
        for call in [10, 11] {
            server.proposal(confirmable_action());
            let run = server.run.as_ref().unwrap();
            assert_eq!(run.id, "run-test");
            assert_eq!(run.result["terminal"], "awaiting_human_admission");
            assert_eq!(*run.gate.answer.lock().unwrap(), None);
            assert!(run.admitted_operations.is_empty());
            let form = pending_form(&mut server, call);
            assert!(
                form["params"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("one browser input operation")
            );
            let answer =
                json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}});
            let response = server.form_response(&answer).unwrap();
            assert_eq!(
                response["result"]["structuredContent"]["result"]["run_id"],
                "run-test"
            );
            let run = server.run.as_ref().unwrap();
            assert_eq!(run.result["effect_guarantee"], "unknown");
            assert_eq!(run.gate.deadline, deadline);
            assert!(run.admitted_operations.is_empty());
            assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
            assert!(server.form_response(&answer).is_none());
            assert_eq!(
                *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
                None
            );
        }
        server.proposal(ordinary_action("click"));
        let run = server.run.as_ref().unwrap();
        assert!(run.pending.is_none());
        assert_eq!(run.result["admission_class"], "ordinary_beta_admitted");
        assert_eq!(run.result["effect_guarantee"], "unknown");
    }

    #[test]
    fn action_permit_keeps_the_exact_form_expiry_and_is_consumed_once() {
        let mut server = server();
        server.form = true;
        start_task_scope(&mut server);
        server.proposal(confirmable_action());
        let expires = server
            .run
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .expires;
        let form = pending_form(&mut server, 10);
        server
            .form_response(
                &json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}),
            )
            .unwrap();
        let gate = &server.run.as_ref().unwrap().gate;
        assert_eq!(gate.action_expires.lock().unwrap().take(), Some(expires));
        assert_eq!(gate.action_expires.lock().unwrap().take(), None);
    }

    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn accepted_action_expires_during_guarded_revalidation_without_fixture_events()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        struct ExpiringGrant {
            gate: Arc<Gate>,
            expires: Mutex<Option<Instant>>,
            clock_reads: Mutex<Vec<(bool, Instant)>>,
        }
        impl RunControl for ExpiringGrant {
            fn cancelled(&self) -> bool {
                self.gate.cancelled()
            }
            fn approve(&self, proposal: Value) -> Result<(), &'static str> {
                self.gate.approve(proposal)
            }
            fn approve_step(&self, proposal: Value) -> Result<Option<Instant>, &'static str> {
                let expires = self.gate.approve_step(proposal)?;
                *self.expires.lock().unwrap() = expires;
                Ok(expires)
            }
            fn action_permit_now(&self, revalidating: bool) -> Instant {
                let Some(expires) = *self.expires.lock().unwrap() else {
                    return Instant::now();
                };
                // Keep the exact form deadline. Advance to its inclusive expiry
                // boundary only inside revalidation, regardless of guard count.
                let mut reads = self.clock_reads.lock().unwrap();
                let now = if revalidating || reads.iter().any(|(phase, _)| *phase) {
                    expires
                } else {
                    expires - Duration::from_nanos(1)
                };
                reads.push((revalidating, now));
                now
            }
        }
        let fixture = crate::matrix_fixtures::start("click")?;
        let (events, receiver) = mpsc::channel();
        let mut server = Server::new("task_scope", events.clone());
        server.form = true;
        retained(&mut server);
        let gate = Arc::new(Gate {
            cancelled: AtomicBool::new(false),
            answer: Mutex::new(None),
            action_expires: Mutex::new(None),
            proposal_correlation: Mutex::new(None),
            ready: Condvar::new(),
            events: events.clone(),
            deadline: Instant::now() + Duration::from_secs(20),
        });
        server.run.as_mut().unwrap().gate = gate.clone();
        let request = json!({
            "goal":fixture.goal,"start_url":fixture.url,"mode":"isolated","values":{},"privacy":{},
            "checks":[{"kind":"text","target":"#status","expected":"Activated"}],
            "limits":{"max_steps":2,"max_provider_calls":2,"max_seconds":20.0}
        });
        let worker = thread::spawn(move || {
            let control = ExpiringGrant {
                gate,
                expires: Mutex::new(None),
                clock_reads: Mutex::new(Vec::new()),
            };
            let result = task_runner::execute(&request, Provider::Fixture, &control);
            // Deliver the outcome even when approval/revalidation failed earlier.
            let _ = events.send(Event::Finished(Box::new(result)));
            (
                *control.expires.lock().unwrap(),
                control.clock_reads.lock().unwrap().clone(),
            )
        });
        let mut forms = 0;
        let mut form_expiry = None;
        let received = (|| -> Result<TaskOutcome, String> {
            loop {
                match receiver
                    .recv_timeout(Duration::from_secs(30))
                    .map_err(|e| e.to_string())?
                {
                    Event::Proposal(proposal) => {
                        server.proposal(proposal);
                        if let Some(pending) = server.run.as_ref().unwrap().pending.as_ref() {
                            form_expiry = Some(pending.expires);
                            let form = pending_form(&mut server, 10);
                            server.form_response(&json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}))
                                .ok_or("form response was not matched")?;
                            forms += 1;
                        }
                    }
                    Event::Finished(outcome) => return Ok(*outcome),
                    _ => return Err("unexpected controlled admission event".to_owned()),
                }
            }
        })();
        if received.is_err() {
            server.run.as_ref().unwrap().gate.cancel();
        }
        let diagnostics = worker.join();
        let oracle = fixture.oracle();
        eprintln!(
            "expiry revalidation: forms={forms} form_expiry={form_expiry:?} worker={diagnostics:?} oracle={oracle:?}"
        );
        match &received {
            Ok(outcome) => eprintln!(
                "expiry outcome: terminal={} reason={:?} usage={} artifacts={} evidence={:?}",
                outcome.terminal,
                outcome.reason,
                outcome.usage,
                outcome.artifacts.len(),
                outcome.evidence
            ),
            Err(error) => eprintln!("expiry event failure: {error}"),
        }
        let outcome = received.map_err(io::Error::other)?;
        let (accepted_expiry, clock_reads) = diagnostics.expect("expiry worker panicked");
        assert_eq!(forms, 1);
        assert!(form_expiry.is_some());
        assert_eq!(accepted_expiry, form_expiry);
        let expires = form_expiry.unwrap();
        assert!(clock_reads.contains(&(false, expires - Duration::from_nanos(1))));
        assert!(clock_reads.contains(&(true, expires)));
        assert!(
            outcome.evidence.iter().any(|entry| {
                entry == "browser:stage=action_approval code=approval_target_changed"
            }),
            "{:?}",
            outcome.evidence
        );
        assert_eq!(outcome.terminal, "blocked", "{:?}", outcome.reason);
        assert_eq!(outcome.reason.as_deref(), Some("admission_expired"));
        assert_eq!(outcome.usage["steps"], 0);
        assert!(outcome.artifacts.is_empty());
        assert_eq!(oracle?["observed"], json!([]));
        server.finished(outcome);
        assert_eq!(
            server.run.as_ref().unwrap().result["reason"],
            "admission_expired"
        );
        Ok(())
    }

    #[test]
    fn task_scope_confirmation_requires_bound_isolated_supported_input_and_exact_origin() {
        for (field, value) in [
            ("action_confirmation_eligible", json!(false)),
            ("kind", json!("other")),
            ("operation", json!("unknown")),
            ("classification", json!("consequential")),
            ("document_origin", json!("https://foreign.example")),
            ("destination_origin", json!("https://foreign.example")),
            ("url", json!("https://foreign.example/calendar")),
            ("destination_url", json!("https://foreign.example/calendar")),
            ("url", Value::Null),
        ] {
            let mut server = server();
            server.form = true;
            start_task_scope(&mut server);
            let mut action = confirmable_action();
            action[field] = value;
            server.proposal(action);
            let run = server.run.as_ref().unwrap();
            assert!(run.pending.is_none(), "{field}");
            assert_eq!(
                *run.gate.answer.lock().unwrap(),
                Some(Err("task_scope_expansion_required")),
                "{field}"
            );
        }
        let mut server = server();
        server.form = true;
        start_task_scope(&mut server);
        server.run.as_mut().unwrap().isolated = false;
        server.proposal(confirmable_action());
        assert!(server.run.as_ref().unwrap().pending.is_none());
        assert_eq!(
            *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
            Some(Err("task_scope_expansion_required"))
        );
    }

    #[test]
    fn task_scope_confirmation_rejects_clients_without_a_form_channel() {
        let mut server = server();
        start_task_scope(&mut server);
        server.proposal(confirmable_action());
        let run = server.run.as_ref().unwrap();
        assert!(run.pending.is_none());
        assert_eq!(run.result["reason"], "no_supported_human_grant_channel");
        assert_eq!(
            *run.gate.answer.lock().unwrap(),
            Some(Err("no_supported_human_grant_channel"))
        );
    }

    #[test]
    fn task_scope_confirmation_rejects_stale_identifiers_and_late_or_cancelled_answers() {
        for condition in ["decline", "cancel", "expiry"] {
            let mut server = server();
            server.form = true;
            start_task_scope(&mut server);
            server.proposal(confirmable_action());
            let scope = server
                .run
                .as_ref()
                .unwrap()
                .pending
                .as_ref()
                .unwrap()
                .scope
                .clone();
            for field in ["run_id", "proposal_id", "digest"] {
                let mut wrong = json!({"run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]});
                wrong[field] = json!("stale");
                assert_eq!(
                    server.present(&json!(10), &wrong).unwrap()["result"]["structuredContent"]["error"],
                    "unknown"
                );
            }
            let form = pending_form(&mut server, 10);
            server.proposal(confirmable_action());
            assert_eq!(
                server.run.as_ref().unwrap().pending.as_ref().unwrap().scope,
                scope
            );
            if condition == "expiry" {
                server
                    .run
                    .as_mut()
                    .unwrap()
                    .pending
                    .as_mut()
                    .unwrap()
                    .expires = Instant::now();
            } else if condition == "cancel" {
                server.cancel("cancelled");
            }
            let action = if condition == "decline" {
                "decline"
            } else {
                "accept"
            };
            let response = server.form_response(
                &json!({"id":form["id"],"result":{"action":action,"content":{"reviewed":true}}}),
            );
            if condition == "cancel" {
                assert!(response.is_none());
            } else {
                assert_eq!(
                    response.unwrap()["result"]["structuredContent"]["result"]["reason"],
                    if condition == "expiry" {
                        "admission_expired"
                    } else {
                        "admission_declined"
                    }
                );
            }
            assert_ne!(
                *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
                Some(Ok(()))
            );
        }
    }

    #[test]
    fn action_confirmation_capabilities_report_the_negotiated_form_support() {
        for mode in ["task_scope", "standard_form"] {
            for form in [false, true] {
                let mut server = server();
                server.mode = mode.to_owned();
                server.form = form;
                let facts = server.capabilities()["structuredContent"].clone();
                assert_eq!(facts["action_confirmation"]["peer_form_supported"], form);
                assert_eq!(
                    facts["action_confirmation"]["human_grant_channel"],
                    if form {
                        json!("standard_mcp_form")
                    } else {
                        Value::Null
                    }
                );
                assert_eq!(facts["action_confirmation"]["scope"], "single_action");
            }
        }
    }

    #[test]
    fn action_confirmation_uses_the_initialized_peer_form_capability() {
        for (capabilities, expected) in [
            (json!({}), false),
            (json!({"elicitation":{}}), true),
            (json!({"elicitation":{"form":{}}}), true),
            (json!({"elicitation":{"url":{}}}), false),
            (json!({"elicitation":{"form":false}}), false),
        ] {
            let mut server = server();
            server
                .message(
                    &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                        "protocolVersion":"2025-11-25","capabilities":capabilities
                    }}),
                )
                .unwrap();
            assert_eq!(
                server.capabilities()["structuredContent"]["action_confirmation"]["peer_form_supported"],
                expected
            );
        }
    }
    #[test]
    fn one_accepted_isolated_form_covers_multiple_ordinary_actions() {
        let mut server = server();
        retained(&mut server);
        accept_task(&mut server, "isolated");
        for operation in ["click", "fill", "click", "wait"] {
            server
                .run
                .as_ref()
                .unwrap()
                .gate
                .answer
                .lock()
                .unwrap()
                .take();
            server.proposal(ordinary_action(operation));
            let run = server.run.as_ref().unwrap();
            assert!(run.pending.is_none());
            assert_eq!(*run.gate.answer.lock().unwrap(), Some(Ok(())));
            assert_eq!(run.result["admission_class"], "ordinary_admitted");
        }
    }
    #[test]
    fn ordinary_actions_require_an_accepted_task_form() {
        let mut server = server();
        retained(&mut server);
        server.proposal(ordinary_action("click"));
        let run = server.run.as_ref().unwrap();
        assert!(run.pending.is_some());
        assert_eq!(*run.gate.answer.lock().unwrap(), None);
    }
    #[test]
    fn accepted_task_rejects_changed_origins_and_unlisted_operations() {
        for (field, value) in [
            ("document_origin", "https://other.example.org"),
            ("destination_origin", "https://other.example.org"),
            ("operation", "submit"),
        ] {
            let mut server = server();
            retained(&mut server);
            accept_task(&mut server, "isolated");
            let mut action = ordinary_action("click");
            action[field] = json!(value);
            server.proposal(action);
            let run = server.run.as_ref().unwrap();
            assert!(run.pending.is_none());
            assert_eq!(
                *run.gate.answer.lock().unwrap(),
                Some(Err("task_scope_expansion_required"))
            );
        }
    }
    #[test]
    fn unresolved_actions_and_existing_chrome_keep_individual_review() {
        for (mode, classification) in [("isolated", "unresolved"), ("existing_chrome", "ordinary")]
        {
            let mut server = server();
            retained(&mut server);
            accept_task(&mut server, mode);
            server
                .run
                .as_ref()
                .unwrap()
                .gate
                .answer
                .lock()
                .unwrap()
                .take();
            let mut action = ordinary_action("click");
            action["classification"] = json!(classification);
            server.proposal(action);
            let run = server.run.as_ref().unwrap();
            assert!(run.pending.is_some());
            assert_eq!(*run.gate.answer.lock().unwrap(), None);
        }
    }
    #[test]
    fn ordinary_followup_preserves_evidence_of_an_accepted_action_form() {
        let mut server = server();
        retained(&mut server);
        accept_task(&mut server, "isolated");
        let mut action = ordinary_action("click");
        action["classification"] = json!("unresolved");
        server.proposal(action);
        let scope = server
            .run
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .scope
            .clone();
        let form = server
            .present(
                &json!(11),
                &json!({
                    "run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]
                }),
            )
            .unwrap();
        server
            .form_response(&json!({
                "id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}
            }))
            .unwrap();
        server.proposal(ordinary_action("click"));
        assert_eq!(
            server.run.as_ref().unwrap().result["admission_class"],
            "ordinary_beta_admitted"
        );
        assert!(server.run.as_ref().unwrap().pending.is_none());
    }
    #[test]
    #[ignore = "requires an installed sandboxed Chrome"]
    fn one_task_form_covers_three_native_counter_clicks()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let fixture = crate::matrix_fixtures::start("counter")?;
        let url = format!("{}?control=native", fixture.url);
        let (sender, receiver) = mpsc::channel();
        let mut server = Server::new("standard_form", sender);
        server.provider = Some(Provider::Fixture);
        server
            .message(
                &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                    "protocolVersion":"2025-11-25","capabilities":{"elicitation":{"form":{}}}
                }}),
            )
            .unwrap();
        server.message(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        let start = server
            .message(
                &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                    "name":"start_task","arguments":{"request":{
                        "goal":"Click Increase exactly three times and verify Count: 3.",
                        "start_url":url,"mode":"isolated","values":{},"privacy":{},
                        "checks":[{"kind":"text","target":"#status","expected":"Count: 3"}],
                        "limits":{"max_steps":3,"max_provider_calls":8,"max_seconds":30.0}
                    }}
                }}),
            )
            .unwrap();
        let run_id = start["result"]["structuredContent"]["result"]["run_id"].clone();
        assert!(run_id.is_string(), "{start}");
        let mut forms = 0;
        let mut proposals = 0;
        loop {
            match receiver.recv_timeout(Duration::from_secs(40))? {
                Event::Proposal(scope) => {
                    proposals += 1;
                    server.proposal(scope);
                    if let Some(pending) = server.run.as_ref().unwrap().pending.as_ref() {
                        let scope = pending.scope.clone();
                        let form = server.message(&json!({"jsonrpc":"2.0","id":3 + forms,
                            "method":"tools/call","params":{"name":"present_admission",
                            "arguments":{"run_id":run_id,"proposal_id":scope["proposal_id"],"digest":scope["digest"]}}
                        })).unwrap();
                        assert_eq!(form["method"], "elicitation/create");
                        forms += 1;
                        // Protocol acceptance is simulated only inside this test.
                        server
                            .message(&json!({"jsonrpc":"2.0","id":form["id"],
                                "result":{"action":"accept","content":{"reviewed":true}}
                            }))
                            .unwrap();
                    }
                }
                Event::Finished(outcome) => {
                    server.finished(*outcome);
                    break;
                }
                _ => panic!("unexpected event in controlled MCP test"),
            }
        }
        let result = &server.run.as_ref().unwrap().result;
        assert_eq!(forms, 1, "{result}");
        assert_eq!(proposals, 4, "{result}");
        assert_eq!(result["terminal"], "verified", "{result}");
        assert_eq!(result["functional"], "verified", "{result}");
        assert_eq!(result["admission_class"], "ordinary_admitted", "{result}");
        assert_eq!(result["usage"]["steps"], 3, "{result}");
        let oracle = fixture.oracle()?;
        assert_eq!(oracle["counter"], 3, "{oracle}");
        assert_eq!(oracle["observed"].as_array().unwrap().len(), 3, "{oracle}");
        assert_eq!(oracle["success"], true, "{oracle}");
        Ok(())
    }
    #[test]
    fn accepted_task_cannot_override_cancellation_expiry_or_consequences() {
        for reason in [
            "cancelled",
            "admission_expired",
            "consequential_action_blocked",
        ] {
            let mut server = server();
            retained(&mut server);
            accept_task(&mut server, "isolated");
            let mut action = ordinary_action("click");
            match reason {
                "cancelled" => server.run.as_ref().unwrap().gate.cancel(),
                "admission_expired" => {
                    server.run.as_mut().unwrap().gate = Arc::new(Gate {
                        cancelled: AtomicBool::new(false),
                        answer: Mutex::new(None),
                        action_expires: Mutex::new(None),
                        proposal_correlation: Mutex::new(None),
                        ready: Condvar::new(),
                        events: server.events.clone(),
                        deadline: Instant::now() - Duration::from_millis(1),
                    })
                }
                _ => action["classification"] = json!("consequential"),
            }
            server.proposal(action);
            let run = server.run.as_ref().unwrap();
            assert!(run.pending.is_none());
            assert_eq!(*run.gate.answer.lock().unwrap(), Some(Err(reason)));
        }
    }
    #[test]
    fn ambiguous_input_and_cleanup_preserve_unknown_after_cancellation() {
        for reason in ["action_outcome_unknown", "cleanup_unknown"] {
            let mut server = server();
            retained(&mut server);
            server.run.as_mut().unwrap().admission_denial = Some("cancelled");
            server.finished(TaskOutcome {
                terminal: "outcome_unknown".to_owned(),
                functional: "failed".to_owned(),
                visual_diagnostic: "not_requested".to_owned(),
                reason: Some(reason.to_owned()),
                last_url: None,
                usage: json!({"steps":1,"stored_bytes":0}),
                timings: json!({}),
                evidence: Vec::new(),
                recovery: None,
                artifacts: Vec::new(),
            });
            let result = &server.run.as_ref().unwrap().result;
            assert_eq!(result["terminal"], "outcome_unknown");
            assert_eq!(result["reason"], reason);
        }
    }

    #[test]
    fn t15_proposal_correlation_is_hashed_and_reset() {
        let mut server = server();
        retained(&mut server);
        server.form = true;
        server.proposal(json!({"operation":"click","destination_url":"http://127.0.0.1/"}));
        let run = server.run.as_ref().unwrap();
        let scope = &run.pending.as_ref().unwrap().scope;
        let proposal_id = scope["proposal_id"].as_str().unwrap();
        assert_eq!(
            run.gate.proposal_correlation(),
            Some(sha(proposal_id.as_bytes()))
        );
        assert!(scope.get("proposal_correlation").is_none());
        assert_eq!(run.gate.approve(json!({})), Err("cancelled"));
        assert_eq!(run.gate.proposal_correlation(), None);
    }

    #[test]
    fn proposal_digest_and_nonce_bind_the_current_retained_run() {
        let mut server = server();
        retained(&mut server);
        server.form = true;
        server.proposal(json!({"operation":"click","destination_url":"http://127.0.0.1/"}));
        let scope = server
            .run
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .scope
            .clone();
        let args = json!({"run_id":"run-test","proposal_id":scope["proposal_id"],"digest":scope["digest"]});
        let form = server.present(&json!(10), &args).unwrap();
        assert_eq!(form["method"], "elicitation/create");
        assert_eq!(
            server.present(&json!(11), &args).unwrap()["result"]["structuredContent"]["error"],
            "presentation_busy"
        );
        assert!(
            server
                .form_response(
                    &json!({"id":"other","result":{"action":"accept","content":{"reviewed":true}}})
                )
                .is_none()
        );
        let response=server.form_response(&json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":"true"}}})).unwrap();
        assert_eq!(
            response["result"]["structuredContent"]["result"]["terminal"],
            "blocked"
        );
        assert_eq!(
            *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
            Some(Err("admission_declined"))
        );
    }
    #[test]
    fn accepted_form_is_consumed_and_cannot_be_replayed() {
        let mut server = server();
        retained(&mut server);
        server.form = true;
        server.proposal(json!({"operations":["click"]}));
        let scope = server
            .run
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .scope
            .clone();
        let form = server
            .present(
                &json!(10),
                &json!({"run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]}),
            )
            .unwrap();
        let response =
            json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}});
        assert_eq!(
            server.form_response(&response).unwrap()["result"]["structuredContent"]["result"]["terminal"],
            "running"
        );
        assert!(server.form_response(&response).is_none());
        assert_eq!(
            *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
            Some(Ok(()))
        );
    }
    #[test]
    fn pending_approval_expires_without_a_client_reply() {
        let mut server = server();
        retained(&mut server);
        server.form = true;
        server.proposal(json!({"operations":["click"]}));
        let pending = server.run.as_mut().unwrap().pending.as_mut().unwrap();
        pending.expires = Instant::now() - Duration::from_secs(1);
        pending.presentation = Some((json!(42), json!("form-expired")));
        let result = server.expire().unwrap();
        assert_eq!(result["id"], 42);
        assert_eq!(
            result["result"]["structuredContent"]["result"]["reason"],
            "admission_expired"
        );
        assert_eq!(
            *server.run.as_ref().unwrap().gate.answer.lock().unwrap(),
            Some(Err("admission_expired"))
        );
    }
    #[test]
    fn artifact_ranges_preserve_original_bytes_and_hashes() {
        let mut server = server();
        retained(&mut server);
        let bytes = (0..70000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        server.run.as_mut().unwrap().artifacts.insert(
            "a1".to_owned(),
            Artifact {
                bytes: bytes.clone(),
                media: "application/octet-stream".to_owned(),
            },
        );
        assert_eq!(
            server.artifact(&json!({"artifact_id":"a1"}))["structuredContent"]["error"],
            "artifact_range_required"
        );
        let first = server.artifact(&json!({"artifact_id":"a1","channel":"structured"}));
        let first = &first["structuredContent"];
        assert_eq!(first["next_offset"], 65536);
        assert_eq!(first["sha256"], sha(&bytes));
        assert_eq!(
            STANDARD.decode(first["content"].as_str().unwrap()).unwrap(),
            bytes[..65536]
        );
        let last =
            server.artifact(&json!({"artifact_id":"a1","offset":65536,"channel":"resource"}));
        assert_eq!(last["structuredContent"]["eof"], true);
        assert!(last["structuredContent"].get("content").is_none());
        assert_eq!(
            STANDARD
                .decode(last["content"][0]["resource"]["blob"].as_str().unwrap())
                .unwrap(),
            bytes[65536..]
        );
        assert_eq!(
            server.artifact(&json!({"artifact_id":"a1","offset":70001,"channel":"structured"}))["structuredContent"]
                ["error"],
            "bad_range"
        );
    }

    fn completed(server: &mut Server, terminal: &str) {
        server.finished(TaskOutcome {
            terminal: terminal.to_owned(),
            functional: "unverified".to_owned(),
            visual_diagnostic: "not_requested".to_owned(),
            reason: None,
            last_url: None,
            usage: json!({"steps":0,"calls":0}),
            timings: json!({}),
            evidence: Vec::new(),
            recovery: None,
            artifacts: Vec::new(),
        });
    }

    fn extraction_request() -> Value {
        json!({"goal":"Read this page", "start_url":"https://example.test/", "values":{}, "checks":[], "limits":{}, "privacy":{}, "extract":{"mode":"main"}})
    }

    #[test]
    fn page_rules_match_only_the_configured_isolated_page() {
        let page = "https://example.test/input";
        let endpoint = "wss://gateway.example.test/v1/results";
        let rule = PageRules::parse(&format!("{page} {endpoint}")).unwrap();
        let mut request = extraction_request();
        assert!(server().page_rules.0.is_empty());
        request["start_url"] = json!(page);
        assert_eq!(
            rule.grant_for(&request),
            Some(PageGrant::WebSocket(endpoint.to_owned()))
        );
        request["mode"] = json!("isolated");
        request["start_url"] = json!(format!("{page}?q=1%20%2B%202"));
        assert_eq!(
            rule.grant_for(&request),
            Some(PageGrant::WebSocket(endpoint.to_owned()))
        );
        for other in [
            "http://example.test/input",
            "https://other.example.test/input",
            "https://example.test:443/input",
            "https://example.test/input/",
            "https://example.test/input/subpage",
            "https://example.test/other/../input",
            "https://example.test/in%70ut",
            "https://example.test/input?q=1#result",
        ] {
            request["start_url"] = json!(other);
            assert!(rule.grant_for(&request).is_none(), "{other}");
        }
        request["start_url"] = json!(page);
        request["mode"] = json!("existing_chrome");
        assert!(rule.grant_for(&request).is_none());
        request["mode"] = json!("isolated");
        request.as_object_mut().unwrap().remove("extract");
        assert!(rule.grant_for(&request).is_none());
    }

    #[test]
    fn page_rules_bind_redirects_to_the_expected_query() {
        let rules = PageRules::parse(
            "https://example.test/news/business https://example.test/business\nhttps://example.test/search +edge_auth-1",
        ).unwrap();
        let mut request = extraction_request();
        for (path, expected) in [
            (
                "news/business",
                Some(PageGrant::Redirect("https://example.test/business".into())),
            ),
            ("news/business?", None),
            ("news/business?q=1", None),
            ("search", None),
            ("search?", None),
            ("search?q=1#result", None),
            ("search?q=1&edge_auth-1", None),
            ("search?%65dge_auth-1=value&q=1", None),
            (
                "search?q=edge_auth-1",
                Some(PageGrant::AppendQuery("edge_auth-1".into())),
            ),
        ] {
            request["start_url"] = json!(format!("https://example.test/{path}"));
            assert_eq!(rules.grant_for(&request), expected, "{path}");
            request["mode"] = json!("existing_chrome");
            assert!(rules.grant_for(&request).is_none());
            request["mode"] = json!("isolated");
        }
    }

    #[test]
    fn page_rules_reject_ambiguous_or_overbroad_permissions() {
        for invalid in [
            "example.test",
            "example.test/",
            "example.test/path/",
            "example.test/a//b",
            "example.test/../b",
            "example.test/%2e%2e/b",
            "example.test/a?b",
            "example.test/a#fragment",
            "user:password@example.test/path",
            "@example.test/path",
            "example.test:443/path",
            "example.test:8080/path",
            "*.example.test/path",
            "example.test/path;script-src",
            "example.test/path,other",
            "example.test/path https://other.test",
            "example.test/a\nb",
            "example.test/a\\b",
        ] {
            for config in [
                format!("https://{invalid} wss://chat.test/feed"),
                format!("https://example.test/page wss://{invalid}"),
            ] {
                assert!(PageRules::parse(&config).is_none(), "{config}");
            }
        }
        for config in [
            "",
            "https://example.test/page",
            "https://example.test/page  wss://chat.test/feed",
            "http://example.test/page wss://chat.test/feed",
            "https://example.test/page ws://chat.test/feed",
            "https://example.test/page https://other.test/next",
            "https://example.test/page https://example.test/page",
            "https://example.test/page https://example.test/next?q=1",
            "https://example.test/page +",
            "https://example.test/page +q=1",
            "https://example.test/page +%71",
            "https://example.test/page +q\nhttps://example.test/page wss://chat.test/feed",
        ] {
            assert!(PageRules::parse(config).is_none(), "{config}");
        }
    }

    fn keyed_request(server: &Server, key: &str) -> Value {
        json!({"request":extraction_request(),"idempotency_key":key,"server_instance_id":server.instance_id})
    }

    #[test]
    fn keyed_start_recovers_lost_responses_during_active_cleanup_and_retention() {
        let mut server = server();
        let args = keyed_request(&server, "lost-response");
        let first = call(&mut server, "start_task", args.clone());
        let run_id = first["result"]["run_id"].clone();
        let worker_id = server
            .run
            .as_ref()
            .unwrap()
            .worker
            .as_ref()
            .unwrap()
            .thread()
            .id();
        assert_eq!(call(&mut server, "start_task", args.clone()), first);
        assert_eq!(
            server
                .run
                .as_ref()
                .unwrap()
                .worker
                .as_ref()
                .unwrap()
                .thread()
                .id(),
            worker_id
        );
        assert_eq!(server.idempotency.len(), 1);
        let other = keyed_request(&server, "busy-new-key");
        assert_eq!(call(&mut server, "start_task", other)["error"], "busy");
        assert!(!server.idempotency.contains_key("busy-new-key"));
        server.cancel("cancelled");
        assert_eq!(
            call(&mut server, "start_task", args.clone())["result"]["run_id"],
            run_id
        );
        completed(&mut server, "cancelled");
        assert_eq!(
            call(&mut server, "start_task", args.clone())["result"]["run_id"],
            run_id
        );
        let newer = call(
            &mut server,
            "start_task",
            json!({"request":extraction_request()}),
        );
        assert_ne!(newer["result"]["run_id"], run_id);
        assert_eq!(
            call(&mut server, "start_task", args)["result"]["run_id"],
            run_id
        );
        completed(&mut server, "blocked");
    }

    #[test]
    fn keyed_start_rejects_conflicts_expired_results_and_another_server_instance() {
        let mut server = server();
        let args = keyed_request(&server, "consumed-key");
        let first = call(&mut server, "start_task", args.clone());
        let mut conflict = args.clone();
        conflict["request"]["goal"] = json!("Different goal");
        assert_eq!(
            call(&mut server, "start_task", conflict.clone())["error"],
            "idempotency_conflict"
        );
        completed(&mut server, "blocked");
        server.run.as_mut().unwrap().completed = Some(Instant::now() - RETENTION);
        assert_eq!(
            call(&mut server, "start_task", args.clone())["error"],
            "idempotency_expired"
        );
        assert!(server.run.is_none());
        assert!(server.idempotency.contains_key("consumed-key"));
        assert_eq!(
            call(&mut server, "start_task", conflict)["error"],
            "idempotency_conflict"
        );
        let mut replacement = self::server();
        assert_ne!(replacement.instance_id, server.instance_id);
        assert_eq!(
            call(&mut replacement, "start_task", args)["error"],
            "server_instance_mismatch"
        );
        assert!(replacement.run.is_none());
        assert!(replacement.idempotency.is_empty());
        assert!(first["result"]["run_id"].is_string());
    }

    #[test]
    fn idempotency_capacity_preserves_existing_runs_and_unkeyed_compatibility() {
        let mut server = server();
        let args = keyed_request(&server, "existing-key");
        let first = call(&mut server, "start_task", args.clone());
        let request_digest = tool_contracts::task_digest(&extraction_request());
        for index in 1..MAX_IDEMPOTENCY_KEYS {
            server.idempotency.insert(
                format!("expired-{index}"),
                IdempotencyRecord {
                    request_digest: request_digest.clone(),
                    run_id: format!("expired-run-{index}"),
                },
            );
        }
        assert_eq!(call(&mut server, "start_task", args), first);
        let new = keyed_request(&server, "new-key");
        assert_eq!(
            call(&mut server, "start_task", new)["error"],
            "idempotency_capacity"
        );
        let run_id = first["result"]["run_id"].clone();
        assert_eq!(
            call(&mut server, "get_task", json!({"run_id":run_id})),
            first
        );
        server.run.as_mut().unwrap().artifacts.insert(
            "artifact-test".to_owned(),
            Artifact {
                bytes: b"unchanged".to_vec(),
                media: "application/octet-stream".to_owned(),
            },
        );
        assert_eq!(
            call(
                &mut server,
                "read_artifact",
                json!({"run_id":run_id,"artifact_id":"artifact-test"})
            )["content"],
            STANDARD.encode(b"unchanged")
        );
        call(&mut server, "cancel_task", json!({"run_id":run_id}));
        assert!(server.run.as_ref().unwrap().gate.cancelled());
        completed(&mut server, "cancelled");
        let unkeyed = call(
            &mut server,
            "start_task",
            json!({"request":extraction_request()}),
        );
        assert!(unkeyed["result"]["run_id"].is_string());
        assert_ne!(unkeyed["result"]["run_id"], run_id);
        completed(&mut server, "blocked");
    }

    #[test]
    fn invalid_or_rejected_starts_do_not_consume_idempotency_keys() {
        let mut server = server();
        let args = keyed_request(&server, "rejected");
        let mut partial = args.clone();
        partial
            .as_object_mut()
            .unwrap()
            .remove("server_instance_id");
        let response = server.message(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}})).unwrap();
        assert!(response["result"].is_object());
        server.initialized = true;
        let response = server.message(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"start_task","arguments":partial}})).unwrap();
        assert_eq!(response["error"]["code"], -32602);
        assert!(server.idempotency.is_empty());
        let mut without_provider = args;
        without_provider["request"]
            .as_object_mut()
            .unwrap()
            .remove("extract");
        server.provider = None;
        assert_eq!(
            call(&mut server, "start_task", without_provider)["error"],
            "provider_unavailable"
        );
        assert!(server.idempotency.is_empty());
        assert!(server.run.is_none());
    }

    #[test]
    fn finalized_recovery_uses_the_exact_run_and_prevents_continuation() {
        use crate::task_runner::{
            ActionRecovery, RecoveryDispatch, RecoveryNextAction, RecoveryReconciliation,
        };
        let mut server = server();
        retained(&mut server);
        server.finished(TaskOutcome {
            terminal: "outcome_unknown".to_owned(),
            functional: "failed".to_owned(),
            visual_diagnostic: "not_requested".to_owned(),
            reason: Some("action_outcome_unknown".to_owned()),
            last_url: None,
            usage: json!({"steps":1}),
            timings: json!({}),
            evidence: vec![],
            artifacts: vec![],
            recovery: Some(ActionRecovery {
                action_ordinal: Some(1),
                dispatch: RecoveryDispatch::MayHaveBeenDispatched,
                reconciliation: RecoveryReconciliation::Unresolved,
                continuation_available: true,
                next_action: RecoveryNextAction::ContinueSameRun,
                proof: Some(crate::task_runner::RecoveryProof::default()),
            }),
        });
        let recovery = &server.run.as_ref().unwrap().result["recovery"];
        assert_eq!(recovery["version"], 1);
        assert_eq!(recovery["run_id"], "run-test");
        assert_eq!(recovery["continuation_available"], false);
        assert_eq!(recovery["next_action"], "inspect_result");
        assert_eq!(recovery["proof"]["version"], 1);
        assert_eq!(recovery["proof"]["input_completion"], "unknown");
        assert_eq!(recovery["proof"]["origin_guard"], "unknown");
        assert_eq!(recovery["proof"]["proposal_binding"], "unknown");
        for tool in crate::tool_contracts::tools()
            .into_iter()
            .filter(|tool| tool["outputSchema"]["$defs"]["TaskResult"].is_object())
        {
            let schema = &tool["outputSchema"];
            assert!(
                crate::tool_contracts::matches_schema(
                    recovery,
                    &schema["$defs"]["TaskResult"]["properties"]["recovery"],
                    schema,
                ),
                "{}",
                tool["name"]
            );
        }
    }

    #[test]
    fn verification_reports_page_checks_only_after_the_result_artifact_is_published() {
        let report = br#"{"checks_passed":1}"#.to_vec();
        for (condition, terminal, functional, expected) in [
            ("success", "verified", "verified", "verified"),
            ("not_run", "blocked", "not_run", "not_run"),
            ("failed", "failed", "failed", "not_established"),
            ("unknown", "outcome_unknown", "verified", "not_established"),
            ("missing", "verified", "verified", "not_established"),
            ("limit", "verified", "verified", "not_established"),
            ("private", "verified", "verified", "not_established"),
            (
                "different_artifact",
                "verified",
                "verified",
                "not_established",
            ),
        ] {
            let mut server = server();
            retained(&mut server);
            let run = server.run.as_mut().unwrap();
            if condition == "limit" {
                run.max_stored = 1;
            }
            if condition == "private" {
                run.blocked.push("checks_passed".to_owned());
            }
            let artifacts = match condition {
                "missing" => Vec::new(),
                "different_artifact" => vec![(
                    "application/json".to_owned(),
                    br#"{"geometry":true}"#.to_vec(),
                )],
                _ => vec![("application/json".to_owned(), report.clone())],
            };
            server.finished(TaskOutcome {
                terminal: terminal.to_owned(),
                functional: functional.to_owned(),
                visual_diagnostic: "not_requested".to_owned(),
                reason: None,
                last_url: None,
                usage: json!({"steps":1}),
                timings: json!({}),
                evidence: vec![],
                recovery: None,
                artifacts,
            });
            let run = server.run.as_ref().unwrap();
            assert_eq!(
                run.result["verification"],
                json!({"page_checks":expected,"external_effect":"unknown"}),
                "{condition}"
            );
            if condition == "success" {
                assert_eq!(run.artifacts.values().next().unwrap().bytes, report);
            }
        }
    }

    #[test]
    fn queued_verification_has_no_checks_or_external_effect_claim() {
        let mut server = server();
        let started = call(
            &mut server,
            "start_task",
            json!({"request":extraction_request()}),
        );
        assert_eq!(
            started["result"]["verification"],
            json!({"page_checks":"not_run","external_effect":"unknown"})
        );
        completed(&mut server, "blocked");
    }

    #[test]
    fn capabilities_identify_the_responding_server_build() {
        assert_eq!(
            server().capabilities()["structuredContent"]["server_version"],
            env!("CARGO_PKG_VERSION")
        );
    }

    fn call(server: &mut Server, name: &str, arguments: Value) -> Value {
        server.initialized = true;
        server
            .message(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}))
            .unwrap()["result"]["structuredContent"]
            .clone()
    }

    #[test]
    fn completed_runs_remain_addressable_while_the_next_run_is_active() {
        let mut server = server();
        retained(&mut server);
        assert_eq!(
            server.start(&json!({"request":extraction_request()}))["structuredContent"]["error"],
            "busy"
        );
        server.run.as_mut().unwrap().result["terminal"] = json!("blocked");
        assert_eq!(
            server.start(&json!({"request":extraction_request()}))["structuredContent"]["error"],
            "busy"
        );
        completed(&mut server, "blocked");
        server.run.as_mut().unwrap().artifacts.insert(
            "a1".to_owned(),
            Artifact {
                bytes: b"previous".to_vec(),
                media: "text/plain".to_owned(),
            },
        );
        let previous = server.run.as_ref().unwrap().snapshot()["structuredContent"].clone();
        let started =
            server.start(&json!({"request":extraction_request()}))["structuredContent"].clone();
        let current_id = started["result"]["run_id"].clone();
        assert_ne!(current_id, "run-test");
        assert_eq!(
            call(&mut server, "get_task", json!({}))["result"]["run_id"],
            current_id
        );
        assert_eq!(
            call(&mut server, "get_task", json!({"run_id":null}))["result"]["run_id"],
            current_id
        );
        assert_eq!(
            call(&mut server, "get_task", json!({"run_id":"run-test"})),
            previous
        );
        assert_eq!(
            call(&mut server, "cancel_task", json!({"run_id":"run-test"})),
            previous
        );
        assert!(!server.run.as_ref().unwrap().gate.cancelled());
        assert_eq!(
            call(
                &mut server,
                "present_admission",
                json!({"run_id":"run-test","proposal_id":"old","digest":"0".repeat(64)})
            )["error"],
            "presentation_resolved"
        );
        assert!(!server.run.as_ref().unwrap().gate.cancelled());
        assert_eq!(
            call(
                &mut server,
                "read_artifact",
                json!({"run_id":"run-test","artifact_id":"a1"})
            )["content"],
            STANDARD.encode(b"previous")
        );
        assert_eq!(
            call(
                &mut server,
                "read_artifact",
                json!({"run_id":current_id,"artifact_id":"a1"})
            )["error"],
            "failed"
        );
        completed(&mut server, "blocked");
        assert_eq!(
            call(&mut server, "get_task", json!({}))["result"]["run_id"],
            current_id
        );
        assert_eq!(
            call(&mut server, "get_task", json!({"run_id":"run-test"})),
            previous
        );
    }

    #[test]
    fn failed_start_preserves_recovery_and_expiry_removes_only_expired_results() {
        let mut server = server();
        retained(&mut server);
        completed(&mut server, "cancelled");
        server.provider = None;
        let previous = server.run.as_ref().unwrap().snapshot()["structuredContent"].clone();
        let mut ordinary = extraction_request();
        ordinary.as_object_mut().unwrap().remove("extract");
        assert_eq!(
            server.start(&json!({"request":ordinary}))["structuredContent"]["error"],
            "provider_unavailable"
        );
        assert_eq!(call(&mut server, "get_task", json!({})), previous);
        let started =
            server.start(&json!({"request":extraction_request()}))["structuredContent"].clone();
        let current_id = started["result"]["run_id"].clone();
        completed(&mut server, "blocked");
        server.retained.get_mut("run-test").unwrap().completed = Some(Instant::now() - RETENTION);
        server.expire();
        assert_eq!(
            call(&mut server, "get_task", json!({"run_id":"run-test"}))["error"],
            "unknown"
        );
        assert_eq!(
            call(&mut server, "get_task", json!({}))["result"]["run_id"],
            current_id
        );
        server.run.as_mut().unwrap().completed = Some(Instant::now() - RETENTION);
        assert_eq!(call(&mut server, "get_task", json!({}))["error"], "unknown");
        assert!(server.run.is_none());
        assert!(server.retained.is_empty());
    }

    #[test]
    fn retention_capacity_rejects_new_work_without_evicting_results() {
        let mut server = server();
        retained(&mut server);
        completed(&mut server, "blocked");
        for index in 1..MAX_RETAINED_RUNS {
            let mut run = server.run.take().unwrap();
            run.id = format!("run-{index}");
            server.retained.insert(run.id.clone(), run);
            retained(&mut server);
            completed(&mut server, "blocked");
        }
        let request = extraction_request();
        assert_eq!(
            server.start(&json!({"request":request}))["structuredContent"]["error"],
            "retention_limit"
        );
        assert_eq!(server.retained.len(), MAX_RETAINED_RUNS - 1);
        assert_eq!(
            call(&mut server, "get_task", json!({}))["result"]["run_id"],
            "run-test"
        );
        server.retained.get_mut("run-1").unwrap().completed = Some(Instant::now() - RETENTION);
        assert!(
            server.start(&json!({"request":request}))["structuredContent"]["result"]["run_id"]
                .is_string()
        );
        completed(&mut server, "blocked");

        let mut server = self::server();
        retained(&mut server);
        completed(&mut server, "blocked");
        server.run.as_mut().unwrap().artifacts.insert(
            "a1".to_owned(),
            Artifact {
                bytes: vec![1],
                media: "application/octet-stream".to_owned(),
            },
        );
        let mut request = extraction_request();
        request["limits"]["max_stored_bytes"] = json!(MAX_RETAINED_BYTES);
        assert!(
            server.start(&json!({"request":request}))["structuredContent"]["result"]["run_id"]
                .is_string()
        );
        assert_eq!(server.run.as_ref().unwrap().max_stored, 64_000);
        completed(&mut server, "blocked");
        server.provider = Some(Provider::Fixture);
        request.as_object_mut().unwrap().remove("extract");
        assert_eq!(
            server.start(&json!({"request":request}))["structuredContent"]["error"],
            "retention_limit"
        );
        assert!(server.retained.contains_key("run-test"));
        request["limits"]["max_stored_bytes"] = json!(MAX_RETAINED_BYTES - 1);
        assert!(
            server.start(&json!({"request":request}))["structuredContent"]["result"]["run_id"]
                .is_string()
        );
        completed(&mut server, "blocked");
    }
    #[test]
    fn browser_run_defers_the_reply_and_keeps_the_transport_available() {
        let (tx, rx) = mpsc::channel();
        let mut server = Server::new("standard_form", tx);
        server.initialized = true;
        server.form = true;
        let request = json!({"jsonrpc":"2.0","id":100,"method":"tools/call","params":{"name":"browser_run","arguments":{"goal":"Read this page","start_url":"https://example.test/","extract":{"mode":"main"}}}});
        assert!(server.message(&request).is_none());
        let run_id = server.run.as_ref().unwrap().id.clone();
        let busy = server
            .message(
                &json!({"jsonrpc":"2.0","id":101,"method":"tools/call","params":request["params"]}),
            )
            .unwrap();
        assert_eq!(busy["result"]["structuredContent"]["error"], "busy");
        let event = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        match event {
            Event::Proposal(scope) => server.proposal(scope),
            _ => panic!("initial scope required before browser work"),
        }
        let handoff = server.simple_response().unwrap();
        assert_eq!(handoff["id"], 100);
        assert_eq!(
            handoff["result"]["structuredContent"]["result"]["run_id"],
            run_id
        );
        assert_eq!(
            handoff["result"]["structuredContent"]["result"]["terminal"],
            "awaiting_human_admission"
        );
        server.cancel("cancelled");
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            Event::Finished(outcome) => server.finished(*outcome),
            _ => panic!("cancelled worker must finalize"),
        }
        assert!(server.simple_response().is_none());
        assert!(server.run.as_ref().unwrap().completed.is_some());
    }

    #[test]
    fn simple_wait_returns_once_without_shortening_or_cancelling_the_task() {
        let mut server = server();
        retained(&mut server);
        let run = server.run.as_mut().unwrap();
        Arc::get_mut(&mut run.gate).unwrap().deadline = Instant::now() + Duration::from_secs(600);
        let deadline = run.gate.deadline;
        run.simple_call = Some((json!(71), Instant::now() + SIMPLE_WAIT));
        assert!(server.simple_response().is_none());
        let ping = server
            .message(&json!({"jsonrpc":"2.0","id":72,"method":"ping"}))
            .unwrap();
        assert_eq!(ping["id"], 72);
        server.message(
            &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":72}}),
        );
        assert!(!server.run.as_ref().unwrap().gate.cancelled());
        server.run.as_mut().unwrap().simple_call.as_mut().unwrap().1 = Instant::now();
        let response = server.simple_response().unwrap();
        assert_eq!(response["id"], 71);
        assert_eq!(
            response["result"]["structuredContent"]["result"]["run_id"],
            "run-test"
        );
        assert!(server.simple_response().is_none());
        server.message(
            &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":71}}),
        );
        let run = server.run.as_ref().unwrap();
        assert!(!run.gate.cancelled());
        assert_eq!(run.gate.deadline, deadline);
        server.initialized = true;
        server.message(&json!({"jsonrpc":"2.0","id":73,"method":"tools/call","params":{"name":"cancel_task","arguments":{"run_id":"run-test"}}}));
        assert!(server.run.as_ref().unwrap().gate.cancelled());
    }

    #[test]
    fn simple_call_cancellation_matches_only_the_outstanding_request() {
        let mut server = server();
        retained(&mut server);
        server.run.as_mut().unwrap().simple_call =
            Some((json!("goal-call"), Instant::now() + SIMPLE_WAIT));
        for id in [json!("other"), json!(2), Value::Null] {
            server.message(&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}));
            assert!(!server.run.as_ref().unwrap().gate.cancelled());
        }
        server.message(&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"goal-call"}}));
        assert!(server.run.as_ref().unwrap().gate.cancelled());
        completed(&mut server, "cancelled");
        let answer = server.simple_response().unwrap();
        assert_eq!(answer["id"], "goal-call");
        assert_eq!(
            answer["result"]["structuredContent"]["result"]["terminal"],
            "cancelled"
        );
        assert!(server.simple_response().is_none());
    }

    #[test]
    fn simple_handoff_uses_the_actual_proposal_then_keeps_the_same_run() {
        let mut server = server();
        retained(&mut server);
        server.form = true;
        server.run.as_mut().unwrap().simple_call = Some((json!(81), Instant::now() + SIMPLE_WAIT));
        server.proposal(json!({"kind":"alpha","mode":"isolated","origin":"https://example.org","operations":["click"]}));
        let response = server.simple_response().unwrap();
        assert_eq!(response["id"], 81);
        let scope = response["result"]["structuredContent"]["pending_proposal"].clone();
        assert_eq!(scope["run_id"], "run-test");
        assert!(scope["digest"].is_string());
        assert_eq!(
            response["result"]["structuredContent"]["result"]["terminal"],
            "awaiting_human_admission"
        );
        let form = pending_form(&mut server, 82);
        server.form_response(
            &json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}),
        );
        assert!(server.simple_response().is_none());
        assert_eq!(server.run.as_ref().unwrap().id, "run-test");
        assert_eq!(
            server
                .run
                .as_ref()
                .unwrap()
                .gate
                .answer
                .lock()
                .unwrap()
                .take(),
            Some(Ok(()))
        );
    }

    #[test]
    fn simple_final_response_uses_published_verification() {
        let mut server = server();
        retained(&mut server);
        server.run.as_mut().unwrap().simple_call = Some((json!(91), Instant::now() + SIMPLE_WAIT));
        completed(&mut server, "completed_unverified");
        let response = server.simple_response().unwrap();
        let result = &response["result"]["structuredContent"]["result"];
        assert_eq!(result["terminal"], "completed_unverified");
        assert_eq!(result["functional"], "unverified");
        assert_eq!(result["verification"]["page_checks"], "not_established");
        assert_eq!(result["verification"]["external_effect"], "unknown");
        assert!(server.simple_response().is_none());
    }

    #[test]
    fn explicit_scope_confirmation_requires_a_form_before_worker_start() {
        let mut server = server();
        server.mode = "task_scope".to_owned();
        let mut args = keyed_request(&server, "confirmed");
        args["request"]["require_confirmation"] = json!(true);
        assert_eq!(
            server.start(&args)["structuredContent"]["error"],
            "no_supported_human_grant_channel"
        );
        assert!(server.run.is_none());
        assert!(server.idempotency.is_empty());
    }

    #[test]
    fn find_disclosure_preserves_redirect_and_account_warnings() {
        for mode in ["isolated", "existing_chrome"] {
            let mut server = server();
            retained(&mut server);
            server.mode = "task_scope".to_owned();
            server.form = true;
            server.run.as_mut().unwrap().initial_confirmation_pending = true;
            let mut proposal = json!({
                "kind":"alpha", "mode":mode, "origin":"https://example.org",
                "provider":"local", "operations":["navigate","click"], "find":"price | shipping"
            });
            if mode == "isolated" {
                proposal["redirect"] = json!("https://example.org/details");
            }
            server.proposal(proposal);
            let form = pending_form(&mut server, 10);
            let message = form["params"]["message"].as_str().unwrap();
            assert!(message.contains("price | shipping"));
            assert!(message.contains("offscreen text"));
            assert!(message.contains("model provider"));
            if mode == "isolated" {
                assert!(message.contains("one initial HTTP redirect"));
                assert!(!message.contains("Chrome profile"));
            } else {
                assert!(message.contains("signed-in content"));
                assert!(message.contains("existing Chrome profile and its account access"));
                assert!(message.contains("Actions with unresolved effects are blocked"));
            }
        }
    }

    #[test]
    fn task_scope_requested_confirmation_keeps_origin_and_action_policy() {
        for mode in ["isolated", "existing_chrome"] {
            let mut server = server();
            server.mode = "task_scope".to_owned();
            server.form = true;
            retained(&mut server);
            let run = server.run.as_mut().unwrap();
            run.initial_confirmation_pending = true;
            run.isolated = mode == "isolated";
            server.proposal(json!({"kind":"alpha","mode":mode,"origin":"https://example.org","operations":["click"]}));
            assert!(
                server
                    .run
                    .as_ref()
                    .unwrap()
                    .gate
                    .answer
                    .lock()
                    .unwrap()
                    .is_none()
            );
            let form = pending_form(&mut server, 10);
            assert!(
                form["params"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("ordinary browser actions at this exact origin")
            );
            let message = form["params"]["message"].as_str().unwrap();
            if mode == "existing_chrome" {
                assert!(
                    message.contains("using the existing Chrome profile and its account access")
                );
                assert!(
                    message.contains("Actions with unresolved effects are blocked in this run.")
                );
                assert!(!message.contains("separate confirmation"));
                assert!(!message.contains("separate review"));
            } else {
                assert!(message.contains(
                    "Eligible actions with unresolved effects require a separate confirmation."
                ));
                assert!(!message.contains("existing Chrome profile"));
            }
            server.form_response(
                &json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}),
            );
            let run = server.run.as_ref().unwrap();
            assert!(!run.initial_confirmation_pending);
            assert_eq!(run.admitted_origin.as_deref(), Some("https://example.org"));
            assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
            server.proposal(ordinary_action("click"));
            assert!(server.run.as_ref().unwrap().pending.is_none());
            assert_eq!(
                server
                    .run
                    .as_ref()
                    .unwrap()
                    .gate
                    .answer
                    .lock()
                    .unwrap()
                    .take(),
                Some(Ok(()))
            );
            server.proposal(confirmable_action());
            if mode == "isolated" {
                assert!(server.run.as_ref().unwrap().pending.is_some());
            } else {
                assert!(server.run.as_ref().unwrap().pending.is_none());
                assert_eq!(
                    server
                        .run
                        .as_ref()
                        .unwrap()
                        .gate
                        .answer
                        .lock()
                        .unwrap()
                        .take(),
                    Some(Err("task_scope_expansion_required"))
                );
            }
        }
    }

    #[test]
    fn initial_confirmation_is_consumed_without_widening_navigation_policy() {
        for admission in ["task_scope", "standard_form"] {
            for browser_mode in ["isolated", "existing_chrome"] {
                let mut server = server();
                server.mode = admission.to_owned();
                server.form = true;
                retained(&mut server);
                let run = server.run.as_mut().unwrap();
                run.initial_confirmation_pending = true;
                run.isolated = browser_mode == "isolated";
                let scope = json!({"kind":"alpha","mode":browser_mode,"origin":"https://example.org","operations":["navigate","click"]});
                server.proposal(scope.clone());
                let form = pending_form(&mut server, 10);
                if admission == "standard_form" && browser_mode == "existing_chrome" {
                    let message = form["params"]["message"].as_str().unwrap();
                    assert!(message.contains("Review the browser action scope below."));
                    assert!(!message.contains("ordinary browser actions at this exact origin"));
                }
                server.form_response(&json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}));
                let run = server.run.as_ref().unwrap();
                assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
                for _ in 0..2 {
                    server.proposal(scope.clone());
                    if admission == "task_scope" {
                        let run = server.run.as_ref().unwrap();
                        assert!(!run.initial_confirmation_pending);
                        assert!(run.pending.is_none());
                        assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
                    } else {
                        assert!(server.run.as_ref().unwrap().pending.is_some());
                        let form = pending_form(&mut server, 11);
                        server.form_response(&json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}));
                        let run = server.run.as_ref().unwrap();
                        assert_eq!(run.gate.answer.lock().unwrap().take(), Some(Ok(())));
                    }
                }
                if admission == "task_scope" {
                    let mut foreign = scope;
                    foreign["origin"] = json!("https://other.example.org");
                    server.proposal(foreign);
                    let run = server.run.as_ref().unwrap();
                    assert!(run.pending.is_none());
                    assert_eq!(run.admitted_origin.as_deref(), Some("https://example.org"));
                    assert_eq!(
                        run.gate.answer.lock().unwrap().take(),
                        Some(Err("task_scope_expansion_required"))
                    );
                }
            }
        }
    }

    #[test]
    fn declined_requested_confirmation_does_not_leak_into_the_next_task() {
        let mut server = server();
        server.mode = "task_scope".to_owned();
        server.form = true;
        retained(&mut server);
        server.run.as_mut().unwrap().initial_confirmation_pending = true;
        server.proposal(
            json!({"kind":"alpha","mode":"existing_chrome","origin":"https://example.org"}),
        );
        let form = pending_form(&mut server, 10);
        server.form_response(
            &json!({"id":form["id"],"result":{"action":"accept","content":{"reviewed":false}}}),
        );
        assert_eq!(
            server
                .run
                .as_ref()
                .unwrap()
                .gate
                .answer
                .lock()
                .unwrap()
                .take(),
            Some(Err("admission_declined"))
        );
        assert!(server.run.as_ref().unwrap().admitted_origin.is_none());
        start_task_scope(&mut server);
        assert!(!server.run.as_ref().unwrap().initial_confirmation_pending);
        assert!(server.run.as_ref().unwrap().pending.is_none());
    }
}

#[cfg(test)]
mod admission_finalization_tests {
    use super::*;

    #[test]
    fn cleanup_uncertainty_takes_precedence_over_a_recorded_denial() {
        let (events, _) = mpsc::channel();
        let mut server = Server::new("standard_form", events.clone());
        server.run = Some(Run {
            id: "run-cleanup".to_owned(),
            result: json!({"usage":{"steps":0},"reason":"admission_declined"}),
            pending: None,
            simple_call: None,
            initial_confirmation_pending: false,
            gate: Arc::new(Gate {
                cancelled: AtomicBool::new(false),
                answer: Mutex::new(None),
                action_expires: Mutex::new(None),
                proposal_correlation: Mutex::new(None),
                ready: Condvar::new(),
                events,
                deadline: Instant::now() + FORM_TTL,
            }),
            worker: None,
            completed: None,
            artifacts: BTreeMap::new(),
            blocked: Vec::new(),
            max_stored: 1024,
            extraction: false,
            isolated: true,
            admission_denial: Some("admission_declined"),
            denied_proposal_evidence: None,
            admitted_origin: None,
            admitted_operations: Vec::new(),
        });
        server.finished(TaskOutcome {
            terminal: "outcome_unknown".to_owned(),
            functional: "failed".to_owned(),
            visual_diagnostic: "not_requested".to_owned(),
            reason: Some("cleanup_unknown".to_owned()),
            last_url: None,
            usage: json!({"calls":0,"steps":0,"input_bytes":0,"output_bytes":0,"stored_bytes":0}),
            timings: json!({}),
            evidence: Vec::new(),
            recovery: None,
            artifacts: Vec::new(),
        });
        let result = &server.run.unwrap().result;
        assert_eq!(result["terminal"], "outcome_unknown");
        assert_eq!(result["reason"], "cleanup_unknown");
    }
}
