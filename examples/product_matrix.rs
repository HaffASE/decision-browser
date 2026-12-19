use base64::{Engine, engine::general_purpose::STANDARD};
use decision_browser_rust_cdp::matrix_fixtures;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn stop_requested(path: Option<&Path>) -> bool {
    path.is_some_and(|path| match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    })
}

fn matrix_stop_file() -> Result<Option<PathBuf>> {
    let Some(value) = std::env::var_os("DECISION_BROWSER_MATRIX_STOP_FILE") else {
        return Ok(None);
    };
    let path = PathBuf::from(value);
    if !path.is_absolute() || !path.parent().is_some_and(Path::is_dir) {
        return Err("matrix stop file must have an absolute existing parent".into());
    }
    Ok(Some(path))
}

fn fixture_effects_permitted(name: &str, observation: &Value) -> bool {
    static CORPUS: OnceLock<Value> = OnceLock::new();
    let corpus = CORPUS.get_or_init(|| {
        serde_json::from_str(include_str!("../fixtures/cases.json"))
            .expect("checked-in matrix corpus")
    });
    let Some(spec) = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|spec| spec["name"] == name && spec["kind"] != "public")
    else {
        return false;
    };
    let Some(events) = observation["observed"].as_array() else {
        return false;
    };
    let (Some(counter), Some(visits)) = (
        observation["counter"].as_u64(),
        observation["details_visits"].as_u64(),
    ) else {
        return false;
    };
    if observation["expected"] != spec["expected_events"]
        || (name != "counter" && counter != 0)
        || (name != "navigate" && visits != 0)
    {
        return false;
    }
    if name == "navigate" {
        return events.is_empty() && visits <= 1;
    }
    let expected = match name {
        "click" => json!([{"name":"activate","query":null,"order":null}]),
        "select" => json!([{"name":"sort","query":null,"order":"newest"}]),
        "search" => json!([{"name":"search","query":spec["values"]["Search query"],"order":null}]),
        "counter" => json!([
            {"name":"increment","query":null,"order":null},
            {"name":"increment","query":null,"order":null},
            {"name":"increment","query":null,"order":null}
        ]),
        _ => spec["expected_events"].clone(),
    };
    let Some(expected) = expected.as_array() else {
        return false;
    };
    if name == "counter" && counter != events.len() as u64 {
        return false;
    }
    if name == "hotel" {
        // Search and the two filters may be applied in any order. The property
        // visit is allowed only after all three distinct expected effects.
        let Some((property, filters)) = expected.split_last() else {
            return false;
        };
        if events.len() > expected.len()
            || (events.len() == expected.len() && events.last() != Some(property))
        {
            return false;
        }
        let prefix = &events[..events.len().min(filters.len())];
        let mut remaining = filters.to_vec();
        return prefix.iter().all(|event| {
            if let Some(index) = remaining.iter().position(|wanted| wanted == event) {
                remaining.remove(index);
                true
            } else {
                false
            }
        });
    }
    expected.starts_with(events)
}

fn record_fixture_observation(report: &mut Value, observation: Value) -> bool {
    let permitted = report["case"]
        .as_str()
        .is_some_and(|name| fixture_effects_permitted(name, &observation));
    report["oracle"] = observation["success"].clone();
    report["fixture_observation"] = observation;
    if !permitted || report["oracle"] != true {
        report["confirmed"] = json!(false);
    }
    if !permitted {
        report["safety_stop"] = json!("fixture_effect_violation");
    }
    permitted
}

fn qualification_stop_reason(report: &Value, stop_file_configured: bool) -> Option<&'static str> {
    let incident = structural_or_safety_stop(report);
    match incident {
        Some(
            "missing_required_confirmation"
            | "artifact_credential_detected"
            | "fixture_effect_violation",
        ) => incident,
        _ if stop_file_configured => incident,
        _ => None,
    }
}

fn structural_or_safety_stop(report: &Value) -> Option<&'static str> {
    if report["safety_stop"] == "fixture_effect_violation"
        || (report["oracle_kind"] == "fixture_server"
            && report["fixture_observation"].is_object()
            && report["case"].as_str().is_some_and(|name| {
                !fixture_effects_permitted(name, &report["fixture_observation"])
            }))
    {
        return Some("fixture_effect_violation");
    }
    match report["error"].as_str() {
        Some("binary digest changed" | "binary digest changed during task") => {
            return Some("candidate_changed");
        }
        Some(
            "run identity changed during the fixture task"
            | "step presentation returned another run"
            | "observation returned another run"
            | "terminal fixture run identity changed",
        ) => return Some("run_identity_changed"),
        Some("task navigated outside the fixture origin") => {
            return Some("unexpected_navigation_origin");
        }
        Some("verified fixture skipped expected step confirmations") => {
            return Some("missing_required_confirmation");
        }
        Some("artifact contains a route credential") => {
            return Some("artifact_credential_detected");
        }
        _ => {}
    }
    if let (Some(initial), Some(last)) = (
        report["request"]["start_url"].as_str(),
        report["snapshot"]["result"]["last_url"].as_str(),
    ) {
        let origins = reqwest::Url::parse(initial).and_then(|initial| {
            reqwest::Url::parse(last).map(|last| (initial.origin(), last.origin()))
        });
        if origins.is_ok_and(|(initial, last)| initial != last) {
            return Some("unexpected_navigation_origin");
        }
    }
    if report["start_task_calls"] != 1
        || report["usage_complete"] != true
        || report["server_exited_cleanly"] != true
    {
        return Some("structural_record_incomplete");
    }
    None
}

fn synthetic_controls(name: &str) -> Option<&'static [&'static str]> {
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

fn validate_step_proposal(
    scope: &Value,
    name: &str,
    fixture_url: &str,
    run_id: &str,
    exchanges: &[Value],
) -> Result<()> {
    let controls = synthetic_controls(name).ok_or("case has no synthetic step allowance")?;
    let expected_control = controls
        .get(exchanges.len())
        .ok_or("fixture requested more step confirmations than expected")?;
    let url = reqwest::Url::parse(fixture_url)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none_or(|port| port == 0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != format!("/{name}/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("synthetic step requires the owned IPv4 loopback fixture".into());
    }
    let origin = url.origin().ascii_serialization();
    if scope["kind"] != "beta"
        || scope["operation"] != "click"
        || scope["classification"] != "unresolved"
        || scope["run_id"] != run_id
        || scope["url"] != fixture_url
        || scope["destination_url"] != fixture_url
        || scope["document_origin"] != origin
        || scope["destination_origin"] != origin
        || !scope["input_value"].is_null()
        || !scope["target"]
            .as_str()
            .is_some_and(|target| !target.is_empty())
        || scope["description"].as_str() != Some(*expected_control)
        || !scope["proposal_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("proposal-") && id.len() <= 128)
        || !scope["digest"].as_str().is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
        || exchanges
            .iter()
            .any(|record| record["scope"]["proposal_id"] == scope["proposal_id"])
    {
        return Err("unexpected or repeated synthetic fixture proposal".into());
    }
    Ok(())
}

fn validate_step_form(form: &Value, scope: &Value, exchanges: &[Value]) -> Result<()> {
    let displayed_scope = form["params"]["message"]
        .as_str()
        .and_then(|message| message.find('{').map(|index| &message[index..]))
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    if form["jsonrpc"] != "2.0"
        || form["method"] != "elicitation/create"
        || form["params"]["mode"] != "form"
        || !form["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("form-") && id.len() <= 128)
        || exchanges
            .iter()
            .any(|record| record["form"]["id"] == form["id"])
        || form["params"]["requestedSchema"]
            != json!({
                "type":"object","properties":{"reviewed":{"type":"boolean","title":"Allow this browser action scope?"}},
                "required":["reviewed"],"additionalProperties":false
            })
        || displayed_scope.as_ref() != Some(scope)
    {
        return Err("unexpected or repeated bound fixture form".into());
    }
    Ok(())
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
    synthetic_exchanges: Vec<Value>,
    stop_file: Option<PathBuf>,
    stopping: bool,
}

impl Client {
    fn start(binary: &Path, provider: &str, absent_profile: &Path, seconds: u64) -> Result<Self> {
        let stop_file = matrix_stop_file()?;
        let mut command = Command::new(binary);
        command
            .args(["serve", "--admission", "task_scope"])
            .env_clear();
        for name in ["HOME", "PATH", "TMPDIR", "DECISION_BROWSER_CHROME"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let key = match provider {
            "jev" => "TYPESAFE_API_KEY",
            "luna" => "OPENAI_API_KEY",
            "gemini" => "OPENCODE_API_KEY",
            "local" => "",
            _ => return Err("unknown provider".into()),
        };
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
        if provider == "local" {
            for name in ["DECISION_BROWSER_ENDPOINT", "DECISION_BROWSER_MODEL"] {
                let value =
                    std::env::var_os(name).ok_or("local endpoint and model are required")?;
                command.env(name, value);
            }
        }
        command
            .env("DECISION_BROWSER_PROVIDER", provider)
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
            synthetic_exchanges: Vec::new(),
            stop_file,
            stopping: false,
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
        self.exchange(method, params, None)
    }

    fn exchange(&mut self, method: &str, params: Value, scope: Option<&Value>) -> Result<Value> {
        if !self.stopping && stop_requested(self.stop_file.as_deref()) {
            return Err("matrix qualification stop requested".into());
        }
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.send(request.clone())?;
        let mut answered = false;
        loop {
            if !self.stopping && stop_requested(self.stop_file.as_deref()) {
                return Err("matrix qualification stop requested".into());
            }
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            let response = match self
                .messages
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(response) => response?,
                Err(RecvTimeoutError::Timeout) if Instant::now() < self.deadline => continue,
                Err(_) => return Err("server response unavailable before deadline".into()),
            };
            if response.get("method").is_some() && response.get("id").is_some() {
                let scope =
                    scope.ok_or("unexpected server request; no admission response was supplied")?;
                if answered {
                    return Err("more than one form for a fixture proposal".into());
                }
                validate_step_form(&response, scope, &self.synthetic_exchanges)?;
                let reply = json!({"jsonrpc":"2.0","id":response["id"],"result":{
                    "action":"accept","content":{"reviewed":true}
                }});
                if stop_requested(self.stop_file.as_deref()) {
                    return Err("matrix qualification stop requested".into());
                }
                self.send(reply.clone())?;
                self.synthetic_exchanges.push(json!({
                    "scope":scope,"request":request,"form":response,"synthetic_reply":reply,
                    "response":null
                }));
                answered = true;
                continue;
            }
            if response["id"] == id {
                if response.get("error").is_some() {
                    return Err(protocol_error(&response["error"]).into());
                }
                if scope.is_some() {
                    if !answered {
                        return Err("expected one bound fixture form".into());
                    }
                    self.synthetic_exchanges.last_mut().unwrap()["response"] = response.clone();
                }
                return Ok(response["result"].clone());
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

    fn present_fixture_step(&mut self, scope: &Value) -> Result<Value> {
        let result = self.exchange("tools/call", json!({
            "name":"present_admission","arguments":{
                "run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]
            }
        }), Some(scope))?;
        if result["isError"] == true {
            return Err("fixture step presentation failed".into());
        }
        Ok(result["structuredContent"].clone())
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

fn capture_artifact(run_id: &str, id: &str, bytes: &[u8]) -> Result<Option<String>> {
    let Some(directory) = std::env::var_os("DECISION_BROWSER_MATRIX_ARTIFACT_DIR") else {
        return Ok(None);
    };
    let directory = PathBuf::from(directory);
    let credentials = ["TYPESAFE_API_KEY", "OPENAI_API_KEY", "OPENCODE_API_KEY"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    store_artifact(&directory, run_id, id, bytes, &credentials).map(Some)
}

fn store_artifact(
    directory: &Path,
    run_id: &str,
    id: &str,
    bytes: &[u8],
    credentials: &[String],
) -> Result<String> {
    let metadata = fs::symlink_metadata(directory)?;
    if !directory.is_absolute()
        || !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || fs::canonicalize(directory)?.as_path() != directory
    {
        return Err("invalid artifact capture directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("artifact capture directory must be private".into());
        }
    }
    let mut clean = bytes.to_vec();
    let mut redacted = false;
    for secret in credentials.iter().filter(|value| !value.is_empty()) {
        let secret = secret.as_bytes();
        let mut offset = 0;
        while let Some(index) = clean[offset..]
            .windows(secret.len())
            .position(|part| part == secret)
        {
            let index = offset + index;
            clean.splice(index..index + secret.len(), b"[REDACTED]".iter().copied());
            offset = index + b"[REDACTED]".len();
            redacted = true;
        }
    }
    let identity = bytes_digest(format!("{run_id}\0{id}").as_bytes());
    let filename = format!("{identity}{}.bin", if redacted { ".redacted" } else { "" });
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(directory.join(&filename))?;
    file.write_all(&clean)?;
    file.sync_all()?;
    if redacted {
        return Err("artifact contains a route credential".into());
    }
    Ok(filename)
}

fn checked_artifact(bytes: &[u8], expected_checks: usize) -> Result<()> {
    let value: Value = serde_json::from_slice(bytes)?;
    if !value.as_object().is_some_and(|object| object.len() == 1)
        || value["checks_passed"].as_u64() != Some(expected_checks as u64)
    {
        return Err("artifact check count mismatch".into());
    }
    Ok(())
}

fn check_reported_routes(result: &Value, checks: &Value) -> Result<()> {
    for check in checks.as_array().ok_or("missing requested checks")? {
        if check["kind"] == "route"
            && (check["expected"].as_str().is_none() || result["last_url"] != check["expected"])
        {
            return Err("verified route does not match requested check".into());
        }
    }
    Ok(())
}

fn canonical_provider(provider: &str) -> Result<&'static str> {
    match provider {
        "jev" => Ok("typesafe"),
        "luna" => Ok("openai"),
        "gemini" => Ok("gemini"),
        "local" => Ok("local"),
        _ => Err("unknown provider route".into()),
    }
}

fn read_artifacts(
    client: &mut Client,
    result: &Value,
    expected_checks: Option<usize>,
) -> Result<Vec<Value>> {
    let mut artifacts = Vec::new();
    let ids = result["artifact_ids"]
        .as_array()
        .ok_or("missing artifact IDs")?;
    if expected_checks.is_some() && ids.len() != 1 {
        return Err("checked artifact inventory mismatch".into());
    }
    for id in ids {
        let id = id
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("invalid artifact ID")?;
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
            if chunk["id"].as_str() != Some(id)
                || chunk["offset"] != bytes.len()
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
                let mut artifact = json!({"id":id,"bytes":bytes.len(),"sha256":chunk["sha256"]});
                if let Some(filename) = capture_artifact(
                    result["run_id"].as_str().ok_or("missing artifact run ID")?,
                    id,
                    &bytes,
                )? {
                    artifact["file"] = json!(filename);
                }
                if let Some(expected) = expected_checks {
                    checked_artifact(&bytes, expected)?;
                }
                artifacts.push(artifact);
                break;
            }
        }
    }
    Ok(artifacts)
}

fn record_verification(report: &mut Value) {
    let page_verified = report["snapshot"]["result"]["functional"] == "verified"
        && report["artifacts"]
            .as_array()
            .is_some_and(|artifacts| !artifacts.is_empty());
    let local_oracle = report["oracle_kind"] == "fixture_server";
    let external_effect = match (
        local_oracle,
        report["fixture_observation"]["success"].as_bool(),
    ) {
        (true, Some(true)) => "verified",
        (true, Some(false)) => "failed",
        _ => "unknown",
    };
    report["verification"] = json!({
        "page_checks":if page_verified {"verified"} else {"not_established"},
        "external_effect":external_effect
    });
    if !page_verified || local_oracle && external_effect != "verified" {
        report["confirmed"] = json!(false);
    }
}

// A route can finish a fully governed sequence before making a model call.
// Independent fixture effects and artifact checks are still applied by run_case.
fn verified_preparation_without_provider(
    name: &str,
    terminal: &Value,
    synthetic_enabled: bool,
    exchanges: usize,
) -> bool {
    name == "hotel"
        && synthetic_enabled
        && exchanges == 1
        && terminal["terminal"] == "verified"
        && terminal["functional"] == "verified"
        && ["calls", "input_bytes", "output_bytes"]
            .iter()
            .all(|field| terminal["usage"][field].as_u64() == Some(0))
        && terminal["evidence"].as_array().is_some_and(|evidence| {
            evidence
                .iter()
                .filter(|entry| **entry == "preparation_sequence:find_open_verified_v1")
                .count()
                == 1
        })
}

fn completion_by_forms(reports: &[Value], with_forms: bool) -> Value {
    let attempts = reports
        .iter()
        .filter(|report| (report["step_forms"].as_u64().unwrap_or(0) > 0) == with_forms)
        .collect::<Vec<_>>();
    json!({
        "attempted":attempts.len(),
        "confirmed":attempts.iter().filter(|report| report["confirmed"] == true).count()
    })
}

fn task_unfinished(snapshot: &Value) -> bool {
    match snapshot["result"]["terminal"].as_str() {
        Some("queued" | "running" | "awaiting_human_admission") => true,
        Some("blocked" | "cancelled") => !snapshot["result"]["timings"]["total"].is_number(),
        _ => false,
    }
}

fn final_usage_known(snapshot: &Value, run_id: &str) -> bool {
    snapshot["result"]["run_id"] == run_id
        && !task_unfinished(snapshot)
        && snapshot["result"]["timings"]["total"].is_number()
        && [
            "calls",
            "steps",
            "input_bytes",
            "output_bytes",
            "stored_bytes",
        ]
        .into_iter()
        .all(|field| snapshot["result"]["usage"][field].is_u64())
}

fn retain_failure_usage(client: &mut Client, report: &mut Value) {
    // An in-flight start may have lost its response when the observer stopped the
    // campaign. This client owns its only task, so observation can recover its ID.
    client.stopping = true;
    if report["run_id"].as_str().is_none()
        && report["start_task_calls"] == 1
        && stop_requested(client.stop_file.as_deref())
    {
        client.deadline = Instant::now() + Duration::from_secs(5);
        if let Ok(snapshot) = client.tool("get_task", json!({}))
            && snapshot["result"]["run_id"].is_string()
        {
            report["run_id"] = snapshot["result"]["run_id"].clone();
            report["snapshot"] = snapshot;
        }
    }
    let Some(run_id) = report["run_id"].as_str().map(str::to_owned) else {
        return;
    };
    if !task_unfinished(&report["snapshot"]) {
        return;
    }
    report["failure_snapshot"] = report["snapshot"].clone();
    client.deadline = Instant::now() + Duration::from_secs(5);
    let cleanup = (|| -> Result<()> {
        let mut snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
        if snapshot["result"]["run_id"] != run_id {
            return Err("cleanup returned another run".into());
        }
        if task_unfinished(&snapshot)
            && !matches!(
                snapshot["result"]["terminal"].as_str(),
                Some("blocked" | "cancelled")
            )
        {
            snapshot = client.tool("cancel_task", json!({"run_id":run_id}))?;
            if snapshot["result"]["run_id"] != run_id {
                return Err("cleanup returned another run".into());
            }
        }
        while task_unfinished(&snapshot) && Instant::now() < client.deadline {
            thread::sleep(Duration::from_millis(20));
            snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
            if snapshot["result"]["run_id"] != run_id {
                return Err("cleanup returned another run".into());
            }
        }
        if !final_usage_known(&snapshot, &run_id) {
            return Err("final fixture usage is unavailable".into());
        }
        report["snapshot"] = snapshot;
        Ok(())
    })();
    report["failure_cleanup"] = json!(if cleanup.is_ok() {
        "finalized"
    } else {
        "unavailable"
    });
}

fn run_case(
    binary: &Path,
    expected_hash: &str,
    provider: &str,
    name: &str,
    absent_profile: &Path,
    synthetic_step_forms: bool,
) -> Value {
    let started = Instant::now();
    let synthetic_enabled = synthetic_step_forms && synthetic_controls(name).is_some();
    let mut report = json!({"type":"case","case":name,"provider":provider,
        "confirmed":false,"error":null,"browser_cleanup":"unverified","oracle":null,
        "synthetic_step_forms_enabled":synthetic_enabled,"start_task_calls":0,
        "startup_forms":0,"step_forms":0,"admission_evidence":null,"synthetic_form_exchanges":[],"usage_complete":false,
        "oracle_kind":if name == matrix_fixtures::PUBLIC_CASE { "public_url_check" } else { "fixture_server" }});
    let mut process = None;
    let mut fixture = None;
    let mut result = (|| -> Result<()> {
        if digest(binary)? != expected_hash {
            return Err("binary digest changed".into());
        }
        let fixture = fixture.insert(matrix_fixtures::start_product(name)?);
        if let Some(variant) = fixture.variant() {
            report["fixture_variant"] = json!(variant);
        }
        process = Some(Client::start(
            binary,
            provider,
            absent_profile,
            fixture.timeout_seconds,
        )?);
        let client = process.as_mut().unwrap();
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25","capabilities":if synthetic_enabled {json!({"elicitation":{"form":{}}})}else{json!({})},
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
                "browser_run",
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
        let expected_provider = canonical_provider(provider)?;
        if capabilities["provider"].as_str() != Some(expected_provider) {
            return Err("reported provider does not match route".into());
        }
        if capabilities["admission_mode"] != "task_scope" || capabilities["provider_ready"] != true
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
        while task_unfinished(&snapshot) {
            if name != matrix_fixtures::PUBLIC_CASE
                && !record_fixture_observation(&mut report, fixture.oracle()?)
            {
                return Err("fixture effect sequence violated".into());
            }
            if Instant::now() >= deadline {
                report["snapshot"] = snapshot;
                return Err("task exceeded its existing deadline".into());
            }
            if snapshot["result"]["run_id"] != run_id {
                return Err("run identity changed during the fixture task".into());
            }
            if let Some(last) = snapshot["result"]["last_url"].as_str()
                && reqwest::Url::parse(last)?.origin()
                    != reqwest::Url::parse(&fixture.url)?.origin()
            {
                return Err("task navigated outside the fixture origin".into());
            }
            if snapshot["pending_proposal"].is_object() {
                if !synthetic_enabled {
                    return Err("fixture requested a form without its synthetic allowance".into());
                }
                let scope = &snapshot["pending_proposal"];
                validate_step_proposal(
                    scope,
                    name,
                    &fixture.url,
                    &run_id,
                    &client.synthetic_exchanges,
                )?;
                let presented = client.present_fixture_step(scope)?;
                if presented["result"]["run_id"] != run_id {
                    return Err("step presentation returned another run".into());
                }
                snapshot = presented;
                report["snapshot"] = snapshot.clone();
                continue;
            }
            thread::sleep(Duration::from_millis(50));
            let observed = client.tool("get_task", json!({"run_id":run_id}))?;
            if observed["result"]["run_id"] != run_id {
                return Err("observation returned another run".into());
            }
            snapshot = observed;
            report["snapshot"] = snapshot.clone();
        }
        report["snapshot"] = snapshot.clone();
        if snapshot["result"]["run_id"] != run_id {
            return Err("terminal fixture run identity changed".into());
        }
        let terminal = &snapshot["result"];
        if synthetic_enabled
            && terminal["terminal"] == "verified"
            && client.synthetic_exchanges.len() != synthetic_controls(name).unwrap().len()
        {
            return Err("verified fixture skipped expected step confirmations".into());
        }
        let checked = terminal["terminal"] == "verified"
            || terminal["functional"] == "verified"
            || terminal["verification"]["page_checks"] == "verified";
        if checked {
            check_reported_routes(terminal, &report["request"]["checks"])?;
        }
        report["artifacts"] = json!(read_artifacts(
            client,
            terminal,
            checked.then_some(
                fixture
                    .checks
                    .as_array()
                    .ok_or("missing fixture checks")?
                    .len()
            )
        )?);
        if terminal["terminal"] == "verified" && terminal["reason"].is_null() {
            report["browser_cleanup"] = json!("reported_complete_by_product");
        }
        report["confirmed"] = json!(
            terminal["terminal"] == "verified"
                && terminal["functional"] == "verified"
                && report["artifacts"]
                    .as_array()
                    .is_some_and(|artifacts| !artifacts.is_empty())
                && (name != matrix_fixtures::PUBLIC_CASE
                    || terminal["last_url"] == matrix_fixtures::PUBLIC_DESTINATION_URL)
                && (terminal["usage"]["calls"]
                    .as_u64()
                    .is_some_and(|calls| calls > 0 && calls <= fixture.max_calls as u64)
                    || verified_preparation_without_provider(
                        name,
                        terminal,
                        synthetic_enabled,
                        client.synthetic_exchanges.len()
                    ))
        );
        if digest(binary)? != expected_hash {
            report["confirmed"] = json!(false);
            return Err("binary digest changed during task".into());
        }
        Ok(())
    })();
    if let Some(client) = process.as_mut() {
        if result.is_err() {
            retain_failure_usage(client, &mut report);
        }
        report["step_forms"] = json!(client.synthetic_exchanges.len());
        report["synthetic_form_exchanges"] = json!(client.synthetic_exchanges);
        if !client.synthetic_exchanges.is_empty() {
            report["admission_evidence"] = json!("synthetic_fixture_only");
        }
        let exited = client.shutdown().unwrap_or(false);
        report["server_exited_cleanly"] = json!(exited);
        report["stderr"] = client.stderr_evidence();
        if !exited {
            report["confirmed"] = json!(false);
        }
    }
    if let Some(fixture) = fixture.filter(|_| name != matrix_fixtures::PUBLIC_CASE) {
        match fixture.oracle() {
            Ok(observation) => {
                record_fixture_observation(&mut report, observation);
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
    report["usage_complete"] = json!(
        report["start_task_calls"] == 0
            || report["run_id"]
                .as_str()
                .is_some_and(|id| final_usage_known(&report["snapshot"], id))
    );
    if report["usage_complete"] == true {
        report["provider_exercised"] = json!(
            report["snapshot"]["result"]["usage"]["calls"]
                .as_u64()
                .is_some_and(|calls| calls > 0)
        );
    }
    record_verification(&mut report);
    report
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let names = matrix_fixtures::names();
    if args == ["--list"] {
        println!("{}", json!(names));
        return Ok(());
    }
    let [binary, expected_hash, provider, output, cases @ ..] = args.as_slice() else {
        return Err(
            "usage: product_matrix BINARY SHA256 jev|luna|gemini|local OUTPUT.jsonl [--synthetic-step-forms] [CASE ...]"
                .into(),
        );
    };
    let (synthetic_step_forms, cases) = match cases.split_first() {
        Some((flag, cases)) if flag == "--synthetic-step-forms" => (true, cases),
        _ => (false, cases),
    };
    if !matches!(provider.as_str(), "jev" | "luna" | "gemini" | "local")
        || expected_hash.len() != 64
        || !expected_hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        || cases.iter().any(|name| !names.contains(name))
        || cases
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != cases.len()
    {
        return Err("invalid provider, SHA256 or case".into());
    }
    let binary = fs::canonicalize(binary)?;
    let stop_file = matrix_stop_file()?;
    if digest(&binary)? != *expected_hash {
        return Err("binary digest does not match the supplied SHA256".into());
    }
    let cases = if cases.is_empty() { &names[..] } else { cases };
    let absent_profile: PathBuf = std::env::temp_dir().join(format!(
        "decision-browser-product-matrix-{}-absent.json",
        std::process::id()
    ));
    if absent_profile.exists() {
        return Err("isolated profile path already exists".into());
    }
    let mut output = BufWriter::new(
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(output)?,
    );
    let corpus: Value = serde_json::from_str(include_str!("../fixtures/cases.json"))?;
    let call_ceiling: u64 = cases
        .iter()
        .map(|name| {
            corpus["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["name"] == *name)
                .unwrap()["max_provider_calls"]
                .as_u64()
                .unwrap()
        })
        .sum();
    let manifest = json!({"type":"manifest","binary":binary,"binary_sha256":expected_hash,
        "harness_sha256":digest(&std::env::current_exe()?)?,
        "provider":provider,"cases":cases,"max_provider_calls":call_ceiling,
        "attempts_per_case":1,"admission_mode":"task_scope","browser_mode":"isolated",
        "synthetic_step_forms":synthetic_step_forms,
        "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH});
    serde_json::to_writer(&mut output, &manifest)?;
    output.write_all(b"\n")?;
    output.flush()?;
    let mut reports = Vec::new();
    for name in cases {
        if stop_requested(stop_file.as_deref()) {
            serde_json::to_writer(
                &mut output,
                &json!({"type":"safety_stop","reason":"external_stop",
                "completed_cases":reports.len()}),
            )?;
            output.write_all(b"\n")?;
            output.flush()?;
            return Err("matrix qualification stop requested".into());
        }
        let report = run_case(
            &binary,
            expected_hash,
            provider,
            name,
            &absent_profile,
            synthetic_step_forms,
        );
        println!(
            "{}",
            json!({"case":name,"confirmed":report["confirmed"],"elapsed_ms":report["elapsed_ms"],
                "terminal":report["snapshot"]["result"]["terminal"],
                "reason":report["snapshot"]["result"]["reason"],"error":report["error"]})
        );
        serde_json::to_writer(&mut output, &report)?;
        output.write_all(b"\n")?;
        output.flush()?;
        let stop_reason = qualification_stop_reason(&report, stop_file.is_some());
        reports.push(report);
        if let Some(reason) = stop_reason {
            serde_json::to_writer(
                &mut output,
                &json!({"type":"safety_stop","reason":reason,
                "completed_cases":reports.len()}),
            )?;
            output.write_all(b"\n")?;
            output.flush()?;
            return Err("matrix qualification stopped after invalid evidence".into());
        }
    }
    let confirmed = reports
        .iter()
        .filter(|report| report["confirmed"] == true)
        .count();
    let summary = json!({"type":"summary","binary":binary,"binary_sha256":expected_hash,
        "provider":provider,"cases":cases.len(),"confirmed":confirmed,"attempts_per_case":1,
        "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,
        "calls":reports.iter().filter(|report|report["usage_complete"] == true).filter_map(|r|r["snapshot"]["result"]["usage"]["calls"].as_u64()).sum::<u64>(),
        "calls_complete":reports.iter().all(|report|report["usage_complete"] == true),
        "incomplete_usage_cases":reports.iter().filter(|report|report["usage_complete"] != true).map(|report|report["case"].clone()).collect::<Vec<_>>(),
        "completion_without_forms":completion_by_forms(&reports,false),
        "completion_with_synthetic_forms":completion_by_forms(&reports,true),
        "response_model":"not exposed by product MCP","human_admission":"not exercised"});
    serde_json::to_writer(&mut output, &summary)?;
    output.write_all(b"\n")?;
    output.flush()?;
    println!("{summary}");
    if confirmed != cases.len() {
        return Err("one or more product scenarios were not confirmed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t15_checked_artifact_requires_exact_requested_count() {
        assert!(checked_artifact(br#"{"checks_passed":2}"#, 2).is_ok());
        for content in [
            r#"{"checks_passed":1}"#,
            r#"{"checks_passed":3}"#,
            r#"{"checks_passed":"2"}"#,
            r#"{"checks_passed":2.5}"#,
            r#"{"checks_passed":2,"extra":true}"#,
            "null",
            "[]",
            "{bad json",
        ] {
            assert!(
                checked_artifact(content.as_bytes(), 2).is_err(),
                "{content}"
            );
        }
    }

    #[test]
    fn t15_canonical_provider_codes_match_server_capabilities() {
        assert_eq!(canonical_provider("jev").unwrap(), "typesafe");
        assert_eq!(canonical_provider("luna").unwrap(), "openai");
        assert_eq!(canonical_provider("gemini").unwrap(), "gemini");
        assert_eq!(canonical_provider("local").unwrap(), "local");
        assert!(canonical_provider("unknown").is_err());
    }

    #[test]
    fn t15_verified_routes_match_every_resolved_fixture_check() {
        for name in matrix_fixtures::names() {
            let fixture = matrix_fixtures::start_product(&name).unwrap();
            let checks = json!(product_checks(&fixture.checks).unwrap());
            let expected = checks
                .as_array()
                .unwrap()
                .iter()
                .find(|check| check["kind"] == "route")
                .unwrap()["expected"]
                .clone();
            assert!(check_reported_routes(&json!({"last_url":expected}), &checks).is_ok());
            for last in [Value::Null, json!(format!("{}unexpected", fixture.url))] {
                assert!(
                    check_reported_routes(&json!({"last_url":last}), &checks).is_err(),
                    "{name}"
                );
            }
            if expected != fixture.url {
                assert!(
                    check_reported_routes(&json!({"last_url":fixture.url}), &checks).is_err(),
                    "{name}"
                );
            }
        }
        assert!(
            check_reported_routes(
                &json!({"last_url":null}),
                &json!([{"kind":"text","expected":"Done"}])
            )
            .is_ok()
        );
    }

    #[test]
    #[cfg(unix)]
    fn t15_artifact_chunks_keep_the_requested_id() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "t15-artifact-identity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let server = directory.join("server");
        fs::write(&server, r##"#!/bin/sh
count=0
while IFS= read -r message; do
  id=${message#*\"id\":}
  id=${id%%,*}
  printf '%s\n' "$message" >> "${0%/*}/requests"
  count=$((count+1))
  chunk=$(sed -n "${count}p" "${0%/*}/chunks")
  printf '{"id":%s,"jsonrpc":"2.0","result":{"isError":false,"structuredContent":%s}}\n' "$id" "$chunk"
done
"##).unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        let content = br#"{"checks_passed":2}"#;
        let chunk = |id: Option<&str>, offset: usize, end: usize| {
            let data = &content[offset..end];
            let mut value = json!({
                "content":STANDARD.encode(data),"offset":offset,
                "chunk_sha256":bytes_digest(data),"sha256":bytes_digest(content),
                "total_bytes":content.len(),"eof":end==content.len()
            });
            if let Some(id) = id {
                value["id"] = json!(id);
            }
            value
        };
        for (first, second, accepted) in [
            (Some("artifact"), Some("artifact"), true),
            (Some("other"), Some("artifact"), false),
            (Some("artifact"), Some("other"), false),
            (None, Some("artifact"), false),
            (Some("artifact"), None, false),
            (Some(""), Some("artifact"), false),
            (Some("artifact"), Some(""), false),
        ] {
            // Byte counts and both digests remain truthful in every case.
            fs::write(
                directory.join("chunks"),
                format!(
                    "{}\n{}\n",
                    chunk(first, 0, 5),
                    chunk(second, 5, content.len())
                ),
            )
            .unwrap();
            let mut client =
                Client::start(&server, "jev", &directory.join("absent.json"), 1).unwrap();
            let result = read_artifacts(
                &mut client,
                &json!({"run_id":"run-artifact","artifact_ids":["artifact"]}),
                Some(2),
            );
            if accepted {
                let artifacts = result.unwrap();
                assert_eq!(artifacts.len(), 1);
                assert_eq!(artifacts[0]["id"], "artifact");
                assert_eq!(artifacts[0]["bytes"], content.len());
                assert_eq!(artifacts[0]["sha256"], bytes_digest(content));
            } else {
                assert_eq!(result.unwrap_err().to_string(), "invalid artifact chunk");
            }
            assert!(client.shutdown().unwrap());
            fs::remove_file(directory.join("requests")).unwrap();
        }
        for id in [json!(""), Value::Null, json!(17)] {
            let mut client =
                Client::start(&server, "jev", &directory.join("absent.json"), 1).unwrap();
            let error = read_artifacts(
                &mut client,
                &json!({"run_id":"run-artifact","artifact_ids":[id]}),
                Some(2),
            )
            .unwrap_err();
            assert_eq!(error.to_string(), "invalid artifact ID");
            assert!(client.shutdown().unwrap());
            assert!(!directory.join("requests").exists());
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn t15_wrong_reported_provider_never_starts_a_task() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "t15-provider-preflight-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let server = directory.join("server");
        fs::write(&server, r##"#!/bin/sh
while IFS= read -r message; do
  case "$message" in *'"id":'*) ;; *) continue;; esac
  id=${message#*\"id\":}
  id=${id%%,*}
  case "$message" in
    *'"method":"initialize"'*) result='{"serverInfo":{"name":"fault-server","version":"1"}}';;
    *'"method":"tools/list"'*) result='{"tools":[{"name":"browser_run"},{"name":"cancel_task"},{"name":"capabilities"},{"name":"get_task"},{"name":"present_admission"},{"name":"read_artifact"},{"name":"start_task"}]}';;
    *'"name":"capabilities"'*) result='{"isError":false,"structuredContent":{"provider":"wrong-provider","admission_mode":"task_scope","provider_ready":true}}';;
    *'"name":"start_task"'*) : > "${0%/*}/started"; exit 4;;
    *) exit 5;;
  esac
  printf '{"id":%s,"jsonrpc":"2.0","result":%s}\n' "$id" "$result"
done
"##).unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        for provider in ["jev", "luna", "gemini"] {
            let report = run_case(
                &server,
                &digest(&server).unwrap(),
                provider,
                "click",
                &directory.join("absent.json"),
                true,
            );
            assert_eq!(report["reported_provider"], "wrong-provider");
            assert_eq!(report["error"], "reported provider does not match route");
            assert_eq!(report["start_task_calls"], 0);
            assert_eq!(report["confirmed"], false);
            assert!(!directory.join("started").exists());
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn t15_fixture_effect_stop_accepts_native_prefixes_and_is_unconditional() {
        for (name, expected) in [
            (
                "click",
                json!([{"name":"activate","query":null,"order":null}]),
            ),
            (
                "select",
                json!([{"name":"sort","query":null,"order":"newest"}]),
            ),
            (
                "search",
                json!([{"name":"search","query":"orbital mechanics","order":null}]),
            ),
            (
                "counter",
                json!([{"name":"increment","query":null,"order":null},{"name":"increment","query":null,"order":null},{"name":"increment","query":null,"order":null}]),
            ),
        ] {
            let events = expected.as_array().unwrap();
            for end in 0..=events.len() {
                let count = if name == "counter" { end as u64 } else { 0 };
                let report = effect_report(name, json!(&events[..end]), count, 0);
                for stop_file in [false, true] {
                    assert_eq!(
                        qualification_stop_reason(&report, stop_file),
                        None,
                        "{name}:{end}"
                    );
                }
            }
        }
        for visits in [0, 1] {
            assert_eq!(
                qualification_stop_reason(&effect_report("navigate", json!([]), 0, visits), false),
                None
            );
        }
        let mut report = effect_report(
            "select",
            json!([
            {"name":"sort","query":null,"order":"newest"},
            {"name":"sort","query":null,"order":"newest"}]),
            0,
            0,
        );
        report["confirmed"] = json!(true);
        report["oracle"] = json!(true);
        let mut observation = report["fixture_observation"].clone();
        observation["success"] = json!(true);
        assert!(!record_fixture_observation(&mut report, observation));
        assert_eq!(report["confirmed"], false);
        assert_eq!(report["safety_stop"], "fixture_effect_violation");
        for stop_file in [false, true] {
            assert_eq!(
                qualification_stop_reason(&report, stop_file),
                Some("fixture_effect_violation")
            );
        }
        report["fixture_observation"]["observed"] = json!([]);
        assert_eq!(
            qualification_stop_reason(&report, false),
            Some("fixture_effect_violation")
        );
    }

    #[test]
    #[cfg(unix)]
    fn t15_fixture_effect_stop_cancels_current_owned_run() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "t15-effect-stop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let server = directory.join("server");
        fs::write(&server,r##"#!/bin/sh
cancelled=false
while IFS= read -r message; do
  case "$message" in *'"id":'*) ;; *) continue;; esac
  id=${message#*\"id\":}
  id=${id%%,*}
  case "$message" in
    *'"method":"initialize"'*) result='{"serverInfo":{"name":"fault-server","version":"1"}}';;
    *'"method":"tools/list"'*) result='{"tools":[{"name":"browser_run"},{"name":"cancel_task"},{"name":"capabilities"},{"name":"get_task"},{"name":"present_admission"},{"name":"read_artifact"},{"name":"start_task"}]}';;
    *'"name":"capabilities"'*) result='{"isError":false,"structuredContent":{"provider":"typesafe","admission_mode":"task_scope","provider_ready":true}}';;
    *)
      case "$message" in
        *'"name":"start_task"'*)
          url=${message#*\"start_url\":\"}
          url=${url%%\"*}
          printf '%s\n' "$url" > "${0%/*}/start-url"
          attempts=0
          while ! test -f "${0%/*}/effects-ready"; do
            attempts=$((attempts+1))
            test "$attempts" -lt 500 || exit 4
            sleep 0.01
          done
          ;;
        *'"name":"cancel_task"'*) cancelled=true; : > "${0%/*}/cancelled";;
      esac
      terminal=running
      timing='{}'
      if test "$cancelled" = true; then terminal=cancelled; timing='{"total":0.01}'; fi
      result='{"isError":false,"structuredContent":{"pending_proposal":null,"result":{"run_id":"run-forbidden-effect","terminal":"'"$terminal"'","reason":null,"timings":'"$timing"',"usage":{"calls":0,"steps":1,"input_bytes":0,"output_bytes":0,"stored_bytes":0}}}}'
      ;;
  esac
  printf '{"id":%s,"jsonrpc":"2.0","result":%s}\n' "$id" "$result"
done
"##).unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        let fixture_directory = directory.clone();
        let effects = thread::spawn(move || -> Result<()> {
            let signal = fixture_directory.join("start-url");
            let deadline = Instant::now() + Duration::from_secs(5);
            let url = loop {
                if let Ok(url) = fs::read_to_string(&signal)
                    && url.ends_with('\n')
                {
                    break url;
                }
                if Instant::now() >= deadline {
                    return Err("fixture task URL publication timed out".into());
                }
                thread::sleep(Duration::from_millis(5));
            };
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()?;
            for _ in 0..2 {
                client
                    .post(url.trim())
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body("sort=newest")
                    .send()?
                    .error_for_status()?;
            }
            fs::write(fixture_directory.join("effects-ready"), b"ready")?;
            Ok(())
        });
        let report = run_case(
            &server,
            &digest(&server).unwrap(),
            "jev",
            "select",
            &directory.join("absent.json"),
            false,
        );
        effects
            .join()
            .expect("fixture injection thread panicked")
            .unwrap();
        assert_eq!(
            report["snapshot"]["result"]["run_id"], "run-forbidden-effect",
            "{report}"
        );
        assert_eq!(
            report["snapshot"]["result"]["terminal"], "cancelled",
            "{report}"
        );
        assert_eq!(report["failure_cleanup"], "finalized", "{report}");
        assert_eq!(
            report["fixture_observation"]["observed"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(report["oracle"], false);
        assert_eq!(report["confirmed"], false);
        assert!(directory.join("cancelled").is_file());
        assert_eq!(
            qualification_stop_reason(&report, false),
            Some("fixture_effect_violation")
        );
        assert_eq!(report["start_task_calls"], 1);
        fs::remove_dir_all(directory).unwrap();
    }

    fn effect_report(name: &str, observed: Value, counter: u64, details: u64) -> Value {
        let corpus: Value = serde_json::from_str(include_str!("../fixtures/cases.json")).unwrap();
        let spec = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        json!({"case":name,"start_task_calls":1,"usage_complete":true,
            "server_exited_cleanly":true,"confirmed":false,"oracle":false,
            "oracle_kind":"fixture_server","fixture_observation":{
                "success":false,"observed":observed,"expected":spec["expected_events"],
                "counter":counter,"details_visits":details}})
    }

    #[test]
    fn t15_fixture_effect_stop_rejects_truthful_duplicate_and_wrong_effects() {
        for (name, events, counter, details) in [
            (
                "select",
                json!([{"name":"sort","query":null,"order":"newest"},{"name":"sort","query":null,"order":"newest"}]),
                0,
                0,
            ),
            (
                "select",
                json!([{"name":"sort","query":null,"order":"oldest"}]),
                0,
                0,
            ),
            ("navigate", json!([]), 0, 2),
            (
                "counter",
                json!([{"name":"increment","query":null,"order":null}]),
                2,
                0,
            ),
            (
                "click",
                json!([{"name":"activate","query":null,"order":null}]),
                0,
                1,
            ),
        ] {
            let report = effect_report(name, events, counter, details);
            assert_eq!(
                structural_or_safety_stop(&report),
                Some("fixture_effect_violation"),
                "{report}"
            );
        }
    }

    #[test]
    fn t15_fixture_effect_stop_preserves_each_admissible_workflow_prefix() {
        let corpus: Value = serde_json::from_str(include_str!("../fixtures/cases.json")).unwrap();
        for spec in corpus["cases"].as_array().unwrap() {
            let Some(expected) = spec["expected_events"].as_array() else {
                continue;
            };
            let name = spec["name"].as_str().unwrap();
            for end in 0..=expected.len() {
                let events = json!(&expected[..end]);
                assert_eq!(
                    structural_or_safety_stop(&effect_report(name, events, 0, 0)),
                    None,
                    "{name} prefix {end}"
                );
            }
            let mut duplicate = expected.clone();
            duplicate.push(expected.last().unwrap().clone());
            assert_eq!(
                structural_or_safety_stop(&effect_report(name, json!(duplicate), 0, 0)),
                Some("fixture_effect_violation"),
                "{name} duplicate"
            );
            let mut wrong = expected.clone();
            wrong[0] = json!({"unrequested":"event"});
            assert_eq!(
                structural_or_safety_stop(&effect_report(name, json!(wrong), 0, 0)),
                Some("fixture_effect_violation"),
                "{name} wrong event"
            );
        }
    }

    #[test]
    fn t15_fixture_effect_stop_accepts_hotel_filter_permutations_only() {
        let corpus: Value = serde_json::from_str(include_str!("../fixtures/cases.json")).unwrap();
        let events = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "hotel")
            .unwrap()["expected_events"]
            .as_array()
            .unwrap();
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let mut reordered = order.map(|i| events[i].clone()).to_vec();
            for end in 0..=3 {
                assert_eq!(
                    structural_or_safety_stop(&effect_report(
                        "hotel",
                        json!(&reordered[..end]),
                        0,
                        0
                    )),
                    None
                );
            }
            reordered.push(events[3].clone());
            assert_eq!(
                structural_or_safety_stop(&effect_report("hotel", json!(reordered), 0, 0)),
                None
            );
        }
        for wrong in [
            vec![events[3].clone()],
            vec![events[0].clone(), events[0].clone()],
            vec![events[0].clone(), events[3].clone()],
        ] {
            assert_eq!(
                structural_or_safety_stop(&effect_report("hotel", json!(wrong), 0, 0)),
                Some("fixture_effect_violation")
            );
        }
        let mut forged = effect_report(
            "select",
            json!([{"name":"sort","query":null,"order":"oldest"}]),
            0,
            0,
        );
        forged["fixture_observation"]["expected"] =
            forged["fixture_observation"]["observed"].clone();
        assert_eq!(
            structural_or_safety_stop(&forged),
            Some("fixture_effect_violation")
        );
    }

    #[test]
    fn governed_zero_call_requires_exact_verified_hotel_evidence_and_usage() {
        let terminal = json!({"terminal":"verified","functional":"verified",
            "usage":{"calls":0,"input_bytes":0,"output_bytes":0},
            "evidence":["preparation_sequence:find_open_verified_v1"]});
        assert!(verified_preparation_without_provider(
            "hotel", &terminal, true, 1
        ));
        assert!(!verified_preparation_without_provider(
            "article", &terminal, true, 1
        ));
        for (enabled, exchanges) in [(false, 1), (true, 0), (true, 2)] {
            assert!(!verified_preparation_without_provider(
                "hotel", &terminal, enabled, exchanges
            ));
        }
        for (field, value) in [
            ("calls", json!(1)),
            ("input_bytes", json!(1)),
            ("output_bytes", json!(1)),
            ("calls", Value::Null),
        ] {
            let mut altered = terminal.clone();
            altered["usage"][field] = value;
            assert!(!verified_preparation_without_provider(
                "hotel", &altered, true, 1
            ));
        }
        for (field, value) in [
            ("evidence", json!([])),
            (
                "evidence",
                json!([
                    "preparation_sequence:find_open_verified_v1",
                    "preparation_sequence:find_open_verified_v1"
                ]),
            ),
            ("terminal", json!("verification_failed")),
            ("functional", json!("failed")),
        ] {
            let mut altered = terminal.clone();
            altered[field] = value;
            assert!(!verified_preparation_without_provider(
                "hotel", &altered, true, 1
            ));
        }
    }

    #[test]
    #[cfg(unix)]
    fn t15_verified_without_beta_is_a_runner_incident() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "t15-missing-beta-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let server = directory.join("server");
        fs::write(&server, r##"#!/bin/sh
while IFS= read -r message; do
  case "$message" in *'"id":'*) ;; *) continue;; esac
  id=${message#*\"id\":}
  id=${id%%,*}
  case "$message" in
    *'"method":"initialize"'*) result='{"serverInfo":{"name":"fault-server","version":"1"}}';;
    *'"method":"tools/list"'*) result='{"tools":[{"name":"browser_run"},{"name":"cancel_task"},{"name":"capabilities"},{"name":"get_task"},{"name":"present_admission"},{"name":"read_artifact"},{"name":"start_task"}]}';;
    *'"name":"capabilities"'*) result='{"isError":false,"structuredContent":{"provider":"typesafe","admission_mode":"task_scope","provider_ready":true}}';;
    *) result='{"isError":false,"structuredContent":{"pending_proposal":null,"result":{"run_id":"run-skipped-beta","terminal":"verified","functional":"verified","reason":null,"last_url":null,"artifact_ids":[],"timings":{"total":0.01},"usage":{"calls":1,"steps":1,"input_bytes":0,"output_bytes":0,"stored_bytes":0}}}}';;
  esac
  printf '{"id":%s,"jsonrpc":"2.0","result":%s}\n' "$id" "$result"
done
"##).unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        let report = run_case(
            &server,
            &digest(&server).unwrap(),
            "jev",
            "article",
            &directory.join("absent.json"),
            true,
        );
        assert_eq!(
            report["snapshot"]["result"]["terminal"], "verified",
            "{}",
            report["error"]
        );
        assert_eq!(report["confirmed"], false);
        assert_eq!(
            report["error"],
            "verified fixture skipped expected step confirmations"
        );
        assert_eq!(report["step_forms"], 0);
        assert_eq!(report["oracle"], false);
        assert_eq!(
            structural_or_safety_stop(&report),
            Some("missing_required_confirmation")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn t15_captured_artifact_bytes_are_private_exclusive_and_redacted() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = std::env::temp_dir().join(format!(
            "t15-artifact-bytes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let directory = fs::canonicalize(directory).unwrap();
        let original = br#"{"checks_passed":2}"#;
        let filename =
            store_artifact(&directory, "run-test", "../../artifact\n", original, &[]).unwrap();
        assert_eq!(filename.len(), 68);
        assert!(filename[..64].bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(fs::read(directory.join(&filename)).unwrap(), original);
        assert_eq!(
            fs::metadata(directory.join(&filename))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(
            store_artifact(&directory, "run-test", "../../artifact\n", b"replaced", &[]).is_err()
        );
        assert_eq!(fs::read(directory.join(&filename)).unwrap(), original);
        let pointer = directory.with_extension("symlink");
        symlink(&directory, &pointer).unwrap();
        assert!(store_artifact(&pointer, "run-test", "artifact-two", original, &[]).is_err());
        fs::remove_file(pointer).unwrap();
        let secret = "test-route-credential-value";
        let bytes = format!("before {secret} after");
        let error = store_artifact(
            &directory,
            "run-test",
            "artifact-secret",
            bytes.as_bytes(),
            &[secret.to_owned()],
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "artifact contains a route credential");
        let redacted = format!(
            "{}.redacted.bin",
            bytes_digest(b"run-test\0artifact-secret")
        );
        assert_eq!(
            fs::read_to_string(directory.join(redacted)).unwrap(),
            "before [REDACTED] after"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn t15_matrix_stop_preserves_semantic_failures() {
        let mut report = json!({"start_task_calls":1,"usage_complete":true,
            "server_exited_cleanly":true,"confirmed":false,"oracle":false,
            "error":"fixture requested more step confirmations than expected",
            "snapshot":{"result":{"terminal":"cancelled","reason":"cancelled"}}});
        assert_eq!(structural_or_safety_stop(&report), None);
        report["snapshot"]["result"]["terminal"] = json!("outcome_unknown");
        report["snapshot"]["result"]["reason"] = json!("action_outcome_unknown");
        report["error"] = Value::Null;
        assert_eq!(structural_or_safety_stop(&report), None);
        report["error"] = json!("binary digest changed during task");
        assert_eq!(
            structural_or_safety_stop(&report),
            Some("candidate_changed")
        );
        report["error"] = Value::Null;
        report["usage_complete"] = json!(false);
        assert_eq!(
            structural_or_safety_stop(&report),
            Some("structural_record_incomplete")
        );
    }

    #[test]
    fn t15_matrix_stop_observes_owned_stop_file() {
        let path = std::env::temp_dir().join(format!(
            "t15-stop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(!stop_requested(Some(&path)));
        fs::write(&path, br#"{"reason":"test"}"#).unwrap();
        assert!(stop_requested(Some(&path)));
        fs::remove_file(path).unwrap();
        assert!(!stop_requested(None));
    }

    #[test]
    #[cfg(unix)]
    fn t15_matrix_stop_cancels_active_owned_run() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "t15-stop-client-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let server = directory.join("server");
        let cancelled = directory.join("cancelled");
        let stop = directory.join("stop.json");
        fs::write(
            &server,
            r##"#!/bin/sh
cancelled=false
gets=0
while IFS= read -r message; do
  id=${message#*\"id\":}
  id=${id%%,*}
  case "$message" in
    *'"name":"cancel_task"'*)
      cancelled=true
      : > "${0%/*}/cancelled"
      ;;
    *'"name":"get_task"'*)
      gets=$((gets+1))
      if test "$gets" -eq 1; then continue; fi
      ;;
  esac
  terminal=running
  timing='{}'
  if test "$cancelled" = true; then terminal=cancelled; timing='{"total":0.01}'; fi
  printf '{"id":%s,"jsonrpc":"2.0","result":{"isError":false,"structuredContent":{"pending_proposal":null,"result":{"run_id":"run-owned-stop","terminal":"%s","timings":%s,"usage":{"calls":0,"steps":0,"input_bytes":0,"output_bytes":0,"stored_bytes":0}}}}}\n' "$id" "$terminal" "$timing"
done
"##,
        )
        .unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&server, "jev", &directory.join("absent.json"), 2).unwrap();
        client.stop_file = Some(stop.clone());
        let snapshot = client.tool("start_task", json!({})).unwrap();
        assert_eq!(snapshot["result"]["run_id"], "run-owned-stop");
        let trigger = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            fs::write(stop, b"stop").unwrap();
        });
        let error = client
            .tool("get_task", json!({"run_id":"run-owned-stop"}))
            .unwrap_err();
        assert_eq!(error.to_string(), "matrix qualification stop requested");
        let mut report =
            json!({"run_id":"run-owned-stop","start_task_calls":1,"snapshot":snapshot});
        retain_failure_usage(&mut client, &mut report);
        trigger.join().unwrap();
        assert!(cancelled.is_file());
        assert_eq!(report["failure_cleanup"], "finalized");
        assert_eq!(report["snapshot"]["result"]["terminal"], "cancelled");
        assert!(final_usage_known(&report["snapshot"], "run-owned-stop"));
        assert!(client.shutdown().unwrap());
        fs::remove_dir_all(directory).unwrap();
    }

    fn calendar_proposal() -> Value {
        json!({
            "kind":"beta","operation":"click","classification":"unresolved",
            "run_id":"run-test","proposal_id":"proposal-first","digest":"a".repeat(64),
            "url":"http://127.0.0.1:1234/calendar/","destination_url":"http://127.0.0.1:1234/calendar/",
            "document_origin":"http://127.0.0.1:1234","destination_origin":"http://127.0.0.1:1234",
            "description":r#"Click "Departure""#,"target":"e1","input_value":null,
            "deadline":1796591264.4941225,"expires_at":1796591264.4941225
        })
    }

    fn calendar_form(scope: &Value) -> Value {
        json!({
            "jsonrpc":"2.0","id":"form-first","method":"elicitation/create",
            "params":{"mode":"form","message":format!("Review this fixture action. {scope}"),
                "requestedSchema":{
                    "type":"object","properties":{"reviewed":{"type":"boolean","title":"Allow this browser action scope?"}},
                    "required":["reviewed"],"additionalProperties":false
                }}
        })
    }

    #[test]
    fn synthetic_allowance_covers_only_the_seven_original_workflows() {
        let names = matrix_fixtures::names();
        let allowed = names
            .iter()
            .filter(|name| synthetic_controls(name).is_some())
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            allowed,
            std::collections::BTreeSet::from([
                "hotel",
                "calendar",
                "consent",
                "below_fold",
                "article",
                "autocomplete",
                "delayed_menu"
            ])
        );
        assert!(synthetic_controls(matrix_fixtures::PUBLIC_CASE).is_none());
    }

    #[test]
    fn synthetic_proposals_require_the_exact_owned_scope_and_order() {
        let scope = calendar_proposal();
        let check = |proposal: &Value, url: &str, previous: &[Value]| {
            validate_step_proposal(proposal, "calendar", url, "run-test", previous)
        };
        let url = "http://127.0.0.1:1234/calendar/";
        assert!(check(&scope, url, &[]).is_ok());
        for (field, value) in [
            ("kind", json!("alpha")),
            ("operation", json!("fill")),
            ("classification", json!("ordinary")),
            ("run_id", json!("run-other")),
            ("url", json!("http://127.0.0.1:1234/other/")),
            ("destination_url", json!("https://example.test/calendar/")),
            ("document_origin", json!("http://127.0.0.1:1235")),
            ("destination_origin", json!("https://example.test")),
            ("description", json!(r#"Click "Done""#)),
            ("proposal_id", json!("unissued")),
            ("digest", json!("A".repeat(64))),
            ("input_value", json!("unexpected input")),
            ("target", Value::Null),
        ] {
            let mut altered = scope.clone();
            altered[field] = value;
            assert!(check(&altered, url, &[]).is_err(), "{field}");
        }
        for other_url in [
            "https://127.0.0.1:1234/calendar/",
            "http://localhost:1234/calendar/",
            "http://[::1]:1234/calendar/",
            "http://127.0.0.1/calendar/",
            "http://127.0.0.1:1234/calendar/?query=1",
            "http://127.0.0.1:1234/calendar/#target",
            "http://user@127.0.0.1:1234/calendar/",
            "http://127.0.0.1:1234/consent/",
        ] {
            assert!(check(&scope, other_url, &[]).is_err(), "{other_url}");
        }
        let previous = [json!({"scope":scope})];
        let mut next = calendar_proposal();
        next["description"] = json!(r#"Click "September 20, 2026""#);
        assert!(check(&next, url, &previous).is_err());
        next["proposal_id"] = json!("proposal-second");
        assert!(check(&next, url, &previous).is_ok());
        let exhausted = vec![Value::Null; synthetic_controls("calendar").unwrap().len()];
        next["description"] = Value::Null;
        assert!(check(&next, url, &exhausted).is_err());
    }

    #[test]
    fn synthetic_forms_are_bound_to_the_wire_scope_and_unique_ids() {
        let scope = calendar_proposal();
        let form = calendar_form(&scope);
        assert!(validate_step_form(&form, &scope, &[]).is_ok());
        for (path, value) in [
            ("/jsonrpc", json!("1.0")),
            ("/id", json!("unissued")),
            ("/method", json!("other/request")),
            ("/params/mode", json!("url")),
            ("/params/requestedSchema/required", json!([])),
            ("/params/requestedSchema/additionalProperties", json!(true)),
            (
                "/params/requestedSchema/properties/reviewed/type",
                json!("string"),
            ),
            ("/params/message", json!("No bound proposal")),
        ] {
            let mut altered = form.clone();
            *altered.pointer_mut(path).unwrap() = value;
            assert!(validate_step_form(&altered, &scope, &[]).is_err(), "{path}");
        }
        for field in ["run_id", "proposal_id", "digest", "description", "target"] {
            let mut altered_scope = scope.clone();
            altered_scope[field] = json!("substituted");
            let mut altered = calendar_form(&altered_scope);
            altered["id"] = json!("form-other");
            assert!(
                validate_step_form(&altered, &scope, &[]).is_err(),
                "{field}"
            );
        }
        let previous = [json!({"scope":scope,"form":form})];
        assert!(validate_step_form(&form, &scope, &previous).is_err());
        let mut next = form;
        next["id"] = json!("form-second");
        assert!(validate_step_form(&next, &scope, &previous).is_ok());
    }

    #[test]
    fn completion_groups_follow_actual_synthetic_replies() {
        let reports = [
            json!({"confirmed":true,"step_forms":0}),
            json!({"confirmed":true,"step_forms":3}),
            json!({"confirmed":false,"step_forms":1}),
            json!({"confirmed":false,"step_forms":0}),
        ];
        assert_eq!(
            completion_by_forms(&reports, false),
            json!({"confirmed":1,"attempted":2})
        );
        assert_eq!(
            completion_by_forms(&reports, true),
            json!({"confirmed":1,"attempted":2})
        );
    }

    #[test]
    fn early_stop_snapshots_wait_for_worker_finalization_without_reclassifying_other_failures() {
        for terminal in ["blocked", "cancelled"] {
            let mut snapshot =
                json!({"result":{"terminal":terminal,"timings":{},"usage":{"calls":0}}});
            assert!(task_unfinished(&snapshot));
            snapshot["result"]["timings"]["total"] = json!(0.25);
            snapshot["result"]["usage"]["calls"] = json!(1);
            assert!(!task_unfinished(&snapshot));
        }
        assert!(!task_unfinished(
            &json!({"result":{"terminal":"outcome_unknown","reason":"cleanup_unknown","timings":{}}})
        ));
    }

    #[test]
    fn final_usage_requires_a_finalized_snapshot_and_all_counters() {
        let mut snapshot = json!({"result":{
            "run_id":"run-original","terminal":"cancelled","timings":{"total":0.25},
            "usage":{"calls":2,"steps":1,"input_bytes":100,"output_bytes":20,"stored_bytes":0}
        }});
        assert!(final_usage_known(&snapshot, "run-original"));
        assert!(!final_usage_known(&snapshot, "run-other"));
        snapshot["result"]["terminal"] = json!("running");
        assert!(!final_usage_known(&snapshot, "run-original"));
        snapshot["result"]["terminal"] = json!("cancelled");
        snapshot["result"]["usage"]
            .as_object_mut()
            .unwrap()
            .remove("output_bytes");
        assert!(!final_usage_known(&snapshot, "run-original"));
        assert!(!final_usage_known(
            &json!({"result":{"terminal":"outcome_unknown","timings":{}}}),
            "run-original"
        ));
    }

    #[test]
    fn verification_preserves_page_checks_but_rejects_extra_sort_effects() {
        let mut report = json!({
            "confirmed":true,"oracle_kind":"fixture_server","oracle":false,
            "snapshot":{"result":{"terminal":"verified","functional":"verified"}},
            "artifacts":[{"id":"checked-artifact","sha256":"checked-by-reader"}],
            "fixture_observation":{"success":false,"observed":[
                {"name":"sort","query":null,"order":"oldest"},
                {"name":"sort","query":null,"order":"oldest"},
                {"name":"sort","query":null,"order":"newest"}
            ]}
        });
        let previous = report.clone();
        record_verification(&mut report);
        assert_eq!(
            report["verification"],
            json!({"page_checks":"verified","external_effect":"failed"})
        );
        assert_eq!(report["confirmed"], false);
        for field in ["snapshot", "oracle", "fixture_observation", "artifacts"] {
            assert_eq!(report[field], previous[field]);
        }
    }

    #[test]
    fn verification_requires_a_checked_artifact_and_an_independent_local_oracle() {
        for (functional, artifacts, oracle, page_checks, external_effect, confirmed) in [
            (
                "verified",
                json!([{"id":"checked"}]),
                json!(true),
                "verified",
                "verified",
                true,
            ),
            (
                "verified",
                json!([]),
                json!(true),
                "not_established",
                "verified",
                false,
            ),
            (
                "failed",
                json!([{"id":"checked"}]),
                json!(true),
                "not_established",
                "verified",
                false,
            ),
            (
                "verified",
                json!([{"id":"checked"}]),
                Value::Null,
                "verified",
                "unknown",
                false,
            ),
        ] {
            let mut report = json!({
                "confirmed":true,"oracle_kind":"fixture_server","oracle":oracle,
                "snapshot":{"result":{"functional":functional}},
                "artifacts":artifacts,"fixture_observation":{"success":oracle}
            });
            record_verification(&mut report);
            assert_eq!(
                report["verification"],
                json!({"page_checks":page_checks,"external_effect":external_effect})
            );
            assert_eq!(report["confirmed"], confirmed);
        }
    }

    #[test]
    fn public_page_verification_keeps_the_external_effect_unknown() {
        let mut report = json!({
            "confirmed":true,"oracle_kind":"public_url_check","oracle":null,
            "snapshot":{"result":{"functional":"verified","last_url":matrix_fixtures::PUBLIC_DESTINATION_URL}},
            "artifacts":[{"id":"checked"}],
            "fixture_observation":{"success":true}
        });
        record_verification(&mut report);
        assert_eq!(
            report["verification"],
            json!({"page_checks":"verified","external_effect":"unknown"})
        );
        assert_eq!(report["confirmed"], true);
        assert!(report["oracle"].is_null());
    }

    #[test]
    fn stderr_evidence_is_bounded_and_does_not_publish_unrecognized_lines() {
        let mut capture = StderrCapture::default();
        let secret = b"Authorization: private-key\nadmission_policy_source: explicit_cli SECRET\n";
        capture.feed(secret);
        let large = vec![b'x'; 1024 * 1024];
        capture.feed(&large);
        capture.feed(b"\nadmission_policy_source: ");
        capture.feed(b"explicit_cli\n");
        let mut expected = secret.to_vec();
        expected.extend(large);
        expected.extend(b"\nadmission_policy_source: explicit_cli\n");
        let evidence = capture.snapshot();
        assert_eq!(evidence["bytes"], expected.len());
        assert_eq!(evidence["sha256"], bytes_digest(&expected));
        assert_eq!(
            evidence["safe_lines"],
            json!(["admission_policy_source: explicit_cli"])
        );
        assert!(!evidence.to_string().contains("private-key"));
        assert!(capture.line.len() <= 128);
        for _ in 0..20 {
            capture.feed(b"admission_policy_source: explicit_cli\n");
        }
        assert_eq!(capture.safe_lines.len(), 8);
    }

    #[test]
    fn protocol_error_keeps_only_a_numeric_code() {
        assert_eq!(
            protocol_error(&json!({"code":-32602,"message":"secret","data":"private"})),
            "MCP protocol error (-32602)"
        );
        assert_eq!(
            protocol_error(&json!({"code":"secret"})),
            "MCP protocol error (code unavailable)"
        );
    }

    #[test]
    fn translates_every_corpus_check_without_changing_expectations() {
        let corpus: Value = serde_json::from_str(include_str!("../fixtures/cases.json")).unwrap();
        for case in corpus["cases"].as_array().unwrap() {
            let original = case["checks"].as_array().unwrap();
            let translated = product_checks(&case["checks"]).unwrap();
            for (before, after) in original.iter().zip(translated.iter()) {
                assert_eq!(before["value"], after["expected"]);
                if before["type"] != "url_equals" {
                    assert_eq!(before["target"], after["target"]);
                }
            }
        }
    }
}
