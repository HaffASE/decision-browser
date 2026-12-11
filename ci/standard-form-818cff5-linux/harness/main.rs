use base64::{Engine, engine::general_purpose::STANDARD};
#[allow(dead_code)]
#[path = "frozen/src/matrix_fixtures.rs"]
mod matrix_fixtures;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Qualification {
    StepApprove,
    StandardApprove,
    StepRefuse(usize),
    StandardRefuse(usize),
    NoChannel,
}

impl Qualification {
    fn new(raw: &str, case: &str) -> Result<Self> {
        let count = click_sequence(case)
            .ok_or("case outside the fixture qualification")?
            .len();
        match raw {
            "step_approve" => Ok(Self::StepApprove),
            "standard_approve" => Ok(Self::StandardApprove),
            "no_channel" => Ok(Self::NoChannel),
            _ => {
                let (prefix, index) = raw.rsplit_once('_').ok_or("unknown qualification")?;
                let index = index.parse::<usize>()?;
                if index == 0 || index > count {
                    return Err("refusal does not select a fixture control".into());
                }
                match prefix {
                    "step_refuse" => Ok(Self::StepRefuse(index)),
                    "standard_refuse" => Ok(Self::StandardRefuse(index)),
                    _ => Err("unknown qualification".into()),
                }
            }
        }
    }

    fn admission(self) -> &'static str {
        if self.initial_form() {
            "standard_form"
        } else {
            "task_scope"
        }
    }

    fn initial_form(self) -> bool {
        matches!(self, Self::StandardApprove | Self::StandardRefuse(_))
    }

    fn refuses(self, beta_index: usize) -> bool {
        matches!(self, Self::StepRefuse(index) | Self::StandardRefuse(index) if index == beta_index)
    }
}

fn click_sequence(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "hotel" => Some(&[r#"Click "Find stays""#]),
        "calendar" => Some(&[
            r#"Click "Departure""#,
            r#"Click "September 20, 2026""#,
            r#"Click "Done""#,
        ]),
        "consent" => Some(&[r#"Click "Reject all""#, r#"Click "Find routes""#]),
        "below_fold" => Some(&[r#"Click "Mark evidence as read""#]),
        "article" => Some(&[r#"Click "Search articles""#]),
        "autocomplete" => Some(&[r#"Click "Zurich Airport (ZRH)""#]),
        "delayed_menu" => Some(&[r#"Click "Sections""#]),
        _ => None,
    }
}

fn preceding_events(name: &str, mode: Qualification, beta_index: usize) -> Value {
    if name == "hotel" && mode.refuses(beta_index) {
        json!([
            {"name":"category","data":{"category":"design"}},
            {"name":"cancellation","data":{"enabled":true}}
        ])
    } else if name == "consent" && beta_index == 2 {
        json!([{"name":"consent","data":{"choice":"reject"}}])
    } else {
        json!([])
    }
}

fn loopback_http(url: &reqwest::Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some_and(|port| port != 0)
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

fn digest(path: &Path) -> Result<String> {
    Ok(bytes_digest(&fs::read(path)?))
}

fn bytes_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Default)]
struct StderrCapture {
    bytes: u64,
    hash: Sha256,
    safe_lines: Vec<&'static str>,
    line: Vec<u8>,
    oversized_line: bool,
    complete: bool,
    read_failed: bool,
}

impl StderrCapture {
    fn feed(&mut self, bytes: &[u8]) {
        self.bytes = self.bytes.saturating_add(bytes.len() as u64);
        self.hash.update(bytes);
        for byte in bytes {
            if *byte == b'\n' {
                if !self.oversized_line && self.safe_lines.len() < 8 {
                    let safe = match self.line.as_slice() {
                        b"admission_policy_source: explicit_cli" => {
                            Some("admission_policy_source: explicit_cli")
                        }
                        b"error: stdio_server_failed" => Some("error: stdio_server_failed"),
                        b"error: project_policy_invalid" => Some("error: project_policy_invalid"),
                        _ => None,
                    };
                    if let Some(line) = safe {
                        self.safe_lines.push(line);
                    }
                }
                self.line.clear();
                self.oversized_line = false;
            } else if self.line.len() < 128 {
                self.line.push(*byte);
            } else {
                self.oversized_line = true;
            }
        }
    }

    fn snapshot(&self) -> Value {
        let sha256 = self
            .hash
            .clone()
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        json!({"bytes":self.bytes,"sha256":sha256,"hash_scope":"received_bytes",
            "complete":self.complete,"read_failed":self.read_failed,"safe_lines":self.safe_lines})
    }
}

fn protocol_error(error: &Value) -> String {
    match error["code"].as_i64() {
        Some(code) => format!("MCP protocol error ({code})"),
        None => "MCP protocol error (code unavailable)".to_owned(),
    }
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    messages: Receiver<std::result::Result<Value, String>>,
    next_id: u64,
    deadline: Instant,
    stderr: Arc<Mutex<StderrCapture>>,
}

impl Client {
    fn start(
        binary: &Path,
        mode: Qualification,
        absent_profile: &Path,
        seconds: u64,
    ) -> Result<Self> {
        let endpoint = std::env::var("DECISION_BROWSER_ENDPOINT")?;
        let url = reqwest::Url::parse(&endpoint)?;
        if !loopback_http(&url) || url.path() != "/v1/systemone" {
            return Err("provider endpoint must be the synthetic local server".into());
        }
        let mut command = Command::new(binary);
        command
            .args(["serve", "--admission", mode.admission()])
            .env_clear();
        for name in ["HOME", "PATH", "TMPDIR", "DECISION_BROWSER_CHROME"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("DECISION_BROWSER_PROVIDER", "local")
            .env("DECISION_BROWSER_MODEL", "nimble-latest")
            .env("DECISION_BROWSER_ENDPOINT", endpoint)
            .env("DECISION_BROWSER_CONFIG_FILE", absent_profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let input = child.stdin.take().ok_or("missing server stdin")?;
        let stdout = child.stdout.take().ok_or("missing server stdout")?;
        let mut stderr_output = child.stderr.take().ok_or("missing server stderr")?;
        let stderr = Arc::new(Mutex::new(StderrCapture::default()));
        let capture = Arc::clone(&stderr);
        thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match stderr_output.read(&mut chunk) {
                    Ok(0) => {
                        capture.lock().unwrap().complete = true;
                        break;
                    }
                    Ok(count) => capture.lock().unwrap().feed(&chunk[..count]),
                    Err(_) => {
                        capture.lock().unwrap().read_failed = true;
                        break;
                    }
                }
            }
        });
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let parsed = line
                    .map_err(|_| "cannot read server output".to_owned())
                    .and_then(|line| {
                        serde_json::from_str(&line).map_err(|_| "invalid server JSON".to_owned())
                    });
                if sender.send(parsed).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input: Some(input),
            messages,
            next_id: 0,
            deadline: Instant::now() + Duration::from_secs(seconds + 20),
            stderr,
        })
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let input = self.input.as_mut().ok_or("server input is closed")?;
        serde_json::to_writer(&mut *input, &message)?;
        input.write_all(b"\n")?;
        input.flush()?;
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.exchange(method, params, None).map(|(value, _)| value)
    }

    fn exchange(
        &mut self,
        method: &str,
        params: Value,
        synthetic_form: Option<(&Value, bool)>,
    ) -> Result<(Value, Option<Value>)> {
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.send(request.clone())?;
        let mut exchange = None;
        loop {
            let response = self
                .messages
                .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))??;
            if response.get("method").is_some() && response.get("id").is_some() {
                let (scope, reviewed) = synthetic_form.ok_or("unexpected server request")?;
                let displayed_scope = response["params"]["message"]
                    .as_str()
                    .and_then(|message| message.find('{').map(|idx| &message[idx..]))
                    .and_then(|text| serde_json::from_str::<Value>(text).ok());
                if exchange.is_some()
                    || response["method"] != "elicitation/create"
                    || !response["id"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("form-"))
                    || response["params"]["mode"] != "form"
                    || response["params"]["requestedSchema"]
                        != json!({
                            "type":"object","properties":{"reviewed":{"type":"boolean","title":"Allow this browser action scope?"}},
                            "required":["reviewed"],"additionalProperties":false
                        })
                    || displayed_scope.as_ref() != Some(scope)
                {
                    return Err("unexpected server request in synthetic fixture client".into());
                }
                // This reply belongs only to the explicitly selected test arm
                // and the live, checked proposal on an owned loopback fixture.
                let reply = json!({"jsonrpc":"2.0","id":response["id"],"result":{
                    "action":"accept","content":{"reviewed":reviewed}
                }});
                self.send(reply.clone())?;
                exchange = Some(json!({
                    "request":request,"form":response,"synthetic_reply":reply
                }));
                continue;
            }
            if response["id"] == id {
                if response.get("error").is_some() {
                    return Err(protocol_error(&response["error"]).into());
                }
                if synthetic_form.is_some() != exchange.is_some() {
                    return Err("expected exactly one bound elicitation".into());
                }
                if let Some(record) = exchange.as_mut() {
                    record["response"] = response.clone();
                }
                return Ok((response["result"].clone(), exchange));
            }
        }
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let result = self.request("tools/call", json!({"name":name,"arguments":arguments}))?;
        if result["isError"] == true {
            return Err(format!("MCP tool error: {}", result["structuredContent"]["error"]).into());
        }
        Ok(result["structuredContent"].clone())
    }

    fn present(&mut self, scope: &Value, reviewed: bool) -> Result<(Value, Value)> {
        let (reply, exchange) = self.exchange("tools/call", json!({
            "name":"present_admission","arguments":{
                "run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]
            }
        }), Some((scope, reviewed)))?;
        if reply["isError"] == true {
            return Err(format!(
                "present_admission failed: {}",
                reply["structuredContent"]["error"]
            )
            .into());
        }
        Ok((
            reply["structuredContent"].clone(),
            exchange.ok_or("missing saved synthetic exchange")?,
        ))
    }

    fn shutdown(&mut self) -> Result<bool> {
        drop(self.input.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status.success());
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.child.kill()?;
        self.child.wait()?;
        Ok(false)
    }

    fn stderr_evidence(&self) -> Value {
        let deadline = Instant::now() + Duration::from_millis(200);
        loop {
            let capture = self.stderr.lock().unwrap();
            if capture.complete || capture.read_failed || Instant::now() >= deadline {
                return capture.snapshot();
            }
            drop(capture);
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn product_checks(checks: &Value) -> Result<Vec<Value>> {
    checks
        .as_array()
        .ok_or("invalid fixture checks")?
        .iter()
        .map(|check| {
            let kind = match check["type"].as_str() {
                Some("text_equals") => "text",
                Some("value_equals") => "value",
                Some("url_equals") => "route",
                _ => return Err("unsupported fixture check".into()),
            };
            let mut translated = json!({"kind":kind,"expected":check["value"]});
            if kind != "route" {
                translated["target"] = check["target"].clone();
            }
            Ok(translated)
        })
        .collect()
}

fn read_artifacts(client: &mut Client, result: &Value) -> Result<Vec<Value>> {
    let mut artifacts = Vec::new();
    for id in result["artifact_ids"]
        .as_array()
        .ok_or("missing artifact IDs")?
    {
        let mut bytes = Vec::new();
        loop {
            let chunk = client.tool(
                "read_artifact",
                json!({
                    "run_id":result["run_id"],"artifact_id":id,"channel":"structured",
                    "offset":bytes.len(),"limit":65536
                }),
            )?;
            let data =
                STANDARD.decode(chunk["content"].as_str().ok_or("missing artifact bytes")?)?;
            if chunk["offset"] != bytes.len()
                || chunk["chunk_sha256"] != bytes_digest(&data)
                || data.is_empty() && chunk["eof"] != true
                || bytes.len() + data.len() > 10485760
            {
                return Err("invalid artifact chunk".into());
            }
            bytes.extend(data);
            if chunk["eof"] == true {
                if chunk["total_bytes"] != bytes.len() || chunk["sha256"] != bytes_digest(&bytes) {
                    return Err("artifact digest mismatch".into());
                }
                let artifact_file = format!("artifact-{}.bin", artifacts.len() + 1);
                let mut artifact_output = OpenOptions::new().write(true).create_new(true).open(&artifact_file)?;
                artifact_output.write_all(&bytes)?;
                artifacts.push(json!({"id":id,"bytes":bytes.len(),"sha256":chunk["sha256"],"file":artifact_file}));
                break;
            }
        }
    }
    Ok(artifacts)
}

fn run_case(
    binary: &Path,
    expected_hash: &str,
    mode: Qualification,
    name: &str,
    absent_profile: &Path,
) -> Value {
    let started = Instant::now();
    let mut report = json!({"type":"case","case":name,"provider":"local",
        "admission_mode":mode.admission(),"admission_evidence":"synthetic_fixture_only","synthetic_scopes":[],
        "confirmed":false,"error":null,"browser_cleanup":"unverified","oracle":null,
        "oracle_kind":"fixture_server","fixture_variant":"original_scripted",
        "start_task_calls":0,"unsupported_present_attempts":0});
    let mut process = None;
    let mut fixture = None;
    let mut result = (|| -> Result<()> {
        if digest(binary)? != expected_hash {
            return Err("binary digest changed".into());
        }
        let fixture = fixture.insert(matrix_fixtures::start(name)?);
        let fixture_url = reqwest::Url::parse(&fixture.url)?;
        if !loopback_http(&fixture_url) || fixture_url.path() != format!("/{name}/") {
            return Err("unrecognized fixture URL".into());
        }
        let fixture_origin = fixture_url.origin().ascii_serialization();
        process = Some(Client::start(
            binary,
            mode,
            absent_profile,
            fixture.timeout_seconds,
        )?);
        let client = process.as_mut().unwrap();
        let client_capabilities = if mode == Qualification::NoChannel {
            json!({})
        } else {
            json!({"elicitation":{"form":{}}})
        };
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25","capabilities":client_capabilities,
                "clientInfo":{"name":"decision-browser-product-matrix","version":"1"}
            }),
        )?;
        report["server"] = initialized["serverInfo"].clone();
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        let discovery = client.request("tools/list", json!({}))?;
        let mut names = discovery["tools"]
            .as_array()
            .ok_or("missing tools")?
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();
        names.sort_unstable();
        if names
            != [
                "cancel_task",
                "capabilities",
                "get_task",
                "present_admission",
                "read_artifact",
                "start_task",
            ]
        {
            return Err("unexpected MCP tools".into());
        }
        let capabilities = client.tool("capabilities", json!({}))?;
        report["reported_provider"] = capabilities["provider"].clone();
        if capabilities["admission_mode"] != mode.admission()
            || capabilities["provider_ready"] != true
        {
            return Err("provider or admission prerequisites unavailable".into());
        }
        let request = json!({
            "goal":fixture.goal,"start_url":fixture.url,"mode":"isolated",
            "values":fixture.values,"checks":product_checks(&fixture.checks)?,
            "limits":{"max_steps":fixture.max_steps,"max_provider_calls":fixture.max_calls,
                "max_seconds":fixture.timeout_seconds,"max_input_bytes":fixture.max_input_bytes},
            "privacy":{"send_images":false},"visual":false
        });
        report["request"] = request.clone();
        report["start_task_calls"] = json!(1);
        let mut snapshot = client.tool("start_task", json!({"request":request}))?;
        let run_id = snapshot["result"]["run_id"]
            .as_str()
            .ok_or("missing run ID")?
            .to_owned();
        report["run_id"] = json!(run_id);
        report["snapshot"] = snapshot.clone();
        let deadline = Instant::now() + Duration::from_secs(fixture.timeout_seconds + 5);
        while matches!(
            snapshot["result"]["terminal"].as_str(),
            Some("queued" | "running" | "awaiting_human_admission")
        ) || !snapshot["result"]["timings"]["total"].is_number()
        {
            if Instant::now() >= deadline {
                snapshot = client.tool("cancel_task", json!({"run_id":run_id}))?;
                client.deadline = Instant::now() + Duration::from_secs(10);
                while matches!(
                    snapshot["result"]["terminal"].as_str(),
                    Some("queued" | "running" | "awaiting_human_admission")
                ) && Instant::now() < client.deadline
                {
                    report["snapshot"] = snapshot.clone();
                    thread::sleep(Duration::from_millis(50));
                    snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
                }
                report["snapshot"] = snapshot;
                return Err("task exceeded its deadline; cancellation requested".into());
            }
            if snapshot["result"]["run_id"] != run_id {
                return Err("run identity changed while continuing".into());
            }
            if let Some(proposal) = snapshot["pending_proposal"].as_object() {
                let expected_clicks =
                    click_sequence(name).ok_or("fixture outside synthetic scope")?;
                let scope = Value::Object(proposal.clone());
                let records = report["synthetic_scopes"]
                    .as_array_mut()
                    .ok_or("invalid scope record")?;
                let alpha = mode.initial_form() && records.is_empty();
                let beta_index = records.len() + 1 - usize::from(mode.initial_form());
                let recognized = if alpha {
                    scope["kind"] == "alpha"
                        && scope["mode"] == "isolated"
                        && scope["origin"] == fixture_origin
                        && scope["start_url"] == fixture.url
                        && scope["provider"] == "local"
                } else {
                    scope["kind"] == "beta"
                        && scope["document_origin"] == fixture_origin
                        && scope["destination_origin"] == fixture_origin
                        && scope["operation"] == "click"
                        && scope["classification"] == "unresolved"
                        && scope["description"].as_str()
                            == expected_clicks.get(beta_index - 1).copied()
                };
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs_f64();
                if !recognized
                    || !scope["expires_at"].as_f64().is_some_and(|expires| expires > now)
                    || scope["run_id"] != run_id
                    || !scope["proposal_id"]
                        .as_str()
                        .is_some_and(|p| p.starts_with("proposal-"))
                    || !scope["digest"].as_str().is_some_and(|digest| {
                        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    || records
                        .iter()
                        .any(|r| r["scope"]["proposal_id"] == scope["proposal_id"])
                {
                    return Err(format!("unexpected synthetic fixture proposal: {scope}").into());
                }
                let events_before = fixture.oracle()?["observed"].clone();
                let expected_before = preceding_events(name, mode, beta_index);
                let accepted_hotel_prefix = name == "hotel" && mode == Qualification::StandardApprove
                    && events_before.as_array().is_some_and(|events| {
                        let allowed = preceding_events(name, Qualification::StandardRefuse(1), 1);
                        let allowed = allowed.as_array().unwrap();
                        events.len() <= allowed.len()
                            && events.iter().all(|event| allowed.contains(event))
                            && events.iter().enumerate().all(|(index, event)| !events[..index].contains(event))
                    });
                if events_before != expected_before && !accepted_hotel_prefix {
                    return Err(format!(
                        "unexpected server events before proposal {scope}: {events_before}"
                    )
                    .into());
                }
                if mode == Qualification::NoChannel {
                    let response = client.request(
                        "tools/call",
                        json!({
                            "name":"present_admission", "arguments":{
                                "run_id":scope["run_id"], "proposal_id":scope["proposal_id"],
                                "digest":scope["digest"]
                            }
                        }),
                    )?;
                    if response["isError"] != true
                        || response["structuredContent"]["error"]
                            != "no_supported_human_grant_channel"
                    {
                        return Err("unsupported client did not reject the form".into());
                    }
                    report["unsupported_present_attempts"] = json!(1);
                    snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
                    report["snapshot"] = snapshot.clone();
                    continue;
                }
                let reviewed = alpha || !mode.refuses(beta_index);
                let (presented, exchange) = client.present(&scope, reviewed)?;
                records
                    .push(json!({"scope":scope,"events_before":events_before,"exchange":exchange}));
                snapshot = presented;
                report["snapshot"] = snapshot.clone();
                continue;
            }
            thread::sleep(Duration::from_millis(50));
            snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
            report["snapshot"] = snapshot.clone();
        }
        report["snapshot"] = snapshot.clone();
        report["artifacts"] = json!(read_artifacts(client, &snapshot["result"])?);
        let terminal = &snapshot["result"];
        if terminal["run_id"] != run_id {
            return Err("terminal run identity changed".into());
        }
        if terminal["terminal"] == "verified" && terminal["reason"].is_null() {
            report["browser_cleanup"] = json!("reported_complete_by_product");
        }
        report["confirmed"] = json!(
            terminal["terminal"] == "verified"
                && terminal["functional"] == "verified"
                && report["artifacts"]
                    .as_array()
                    .is_some_and(|artifacts| !artifacts.is_empty())
                && terminal["usage"]["calls"]
                    .as_u64()
                    .is_some_and(|calls| calls > 0 && calls <= fixture.max_calls as u64)
        );
        if digest(binary)? != expected_hash {
            report["confirmed"] = json!(false);
            return Err("binary digest changed during task".into());
        }
        Ok(())
    })();
    if let Some(client) = process.as_mut() {
        let exited = client.shutdown().unwrap_or(false);
        report["server_exited_cleanly"] = json!(exited);
        report["stderr"] = client.stderr_evidence();
        if !exited {
            report["confirmed"] = json!(false);
        }
    }
    if let Some(fixture) = fixture {
        match fixture.oracle() {
            Ok(observation) => {
                report["oracle"] = observation["success"].clone();
                if report["oracle"] != true {
                    report["confirmed"] = json!(false);
                }
                report["fixture_observation"] = observation;
            }
            Err(error) => {
                report["confirmed"] = json!(false);
                if result.is_ok() {
                    result = Err(error);
                }
            }
        }
    }
    report["elapsed_ms"] = json!(started.elapsed().as_millis());
    if let Err(error) = result {
        report["confirmed"] = json!(false);
        report["error"] = json!(error.to_string());
    }
    report
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [binary, expected_hash, output, case, raw_mode] = args.as_slice() else {
        return Err("usage: step_qualification BINARY SHA256 OUTPUT.jsonl CASE step_approve|step_refuse_N|standard_approve|standard_refuse_N|no_channel".into());
    };
    let mode = Qualification::new(raw_mode, case)?;
    if expected_hash.len() != 64 || !expected_hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid SHA256".into());
    }
    let binary = fs::canonicalize(binary)?;
    if digest(&binary)? != *expected_hash {
        return Err("binary digest does not match the supplied SHA256".into());
    }
    let absent_profile: PathBuf = std::env::temp_dir().join(format!(
        "decision-browser-step-fixture-{}-absent.json",
        std::process::id()
    ));
    if absent_profile.exists() {
        return Err("isolated profile path already exists".into());
    }
    let mut output = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)?,
    );
    let manifest = json!({"type":"manifest","binary":binary,"binary_sha256":expected_hash,
        "harness_sha256":digest(&std::env::current_exe()?)?,
        "provider":"local","case":case,"qualification":raw_mode,
        "admission_mode":mode.admission(),"browser_mode":"isolated","admission_evidence":"synthetic_fixture_only",
        "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH});
    serde_json::to_writer(&mut output, &manifest)?;
    writeln!(output)?;
    output.flush()?;
    let report = run_case(&binary, expected_hash, mode, case, &absent_profile);
    serde_json::to_writer(&mut output, &report)?;
    writeln!(output)?;
    output.flush()?;
    println!(
        "{}",
        json!({"case":case,"qualification":raw_mode,"result":report["snapshot"]["result"],
        "error":report["error"]})
    );
    if report["error"].is_null() {
        Ok(())
    } else {
        Err("fixture qualification transport failed".into())
    }
}
