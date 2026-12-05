use base64::{Engine, engine::general_purpose::STANDARD};
use decision_browser_rust_cdp::matrix_fixtures;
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
    fn start(binary: &Path, provider: &str, absent_profile: &Path, seconds: u64) -> Result<Self> {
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
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        loop {
            let response = self
                .messages
                .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))??;
            if response.get("method").is_some() && response.get("id").is_some() {
                return Err("unexpected server request; no admission response was supplied".into());
            }
            if response["id"] == id {
                if response.get("error").is_some() {
                    return Err(protocol_error(&response["error"]).into());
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
                artifacts.push(json!({"id":id,"bytes":bytes.len(),"sha256":chunk["sha256"]}));
                break;
            }
        }
    }
    Ok(artifacts)
}

fn run_case(
    binary: &Path,
    expected_hash: &str,
    provider: &str,
    name: &str,
    absent_profile: &Path,
) -> Value {
    let started = Instant::now();
    let mut report = json!({"type":"case","case":name,"provider":provider,
        "confirmed":false,"error":null,"browser_cleanup":"unverified","oracle":null,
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
                "protocolVersion":"2025-11-25","capabilities":{},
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
            Some("queued" | "running")
        ) {
            if Instant::now() >= deadline {
                snapshot = client.tool("cancel_task", json!({"run_id":run_id}))?;
                client.deadline = Instant::now() + Duration::from_secs(10);
                while matches!(
                    snapshot["result"]["terminal"].as_str(),
                    Some("queued" | "running")
                ) && Instant::now() < client.deadline
                {
                    report["snapshot"] = snapshot.clone();
                    thread::sleep(Duration::from_millis(50));
                    snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
                }
                report["snapshot"] = snapshot;
                return Err("task exceeded its deadline; cancellation requested".into());
            }
            thread::sleep(Duration::from_millis(50));
            snapshot = client.tool("get_task", json!({"run_id":run_id}))?;
            report["snapshot"] = snapshot.clone();
        }
        report["snapshot"] = snapshot.clone();
        report["artifacts"] = json!(read_artifacts(client, &snapshot["result"])?);
        let terminal = &snapshot["result"];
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
    if let Some(fixture) = fixture.filter(|_| name != matrix_fixtures::PUBLIC_CASE) {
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
    let names = matrix_fixtures::names();
    if args == ["--list"] {
        println!("{}", json!(names));
        return Ok(());
    }
    let [binary, expected_hash, provider, output, cases @ ..] = args.as_slice() else {
        return Err(
            "usage: product_matrix BINARY SHA256 jev|luna|gemini|local OUTPUT.jsonl [CASE ...]"
                .into(),
        );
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
        "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH});
    serde_json::to_writer(&mut output, &manifest)?;
    output.write_all(b"\n")?;
    output.flush()?;
    let mut reports = Vec::new();
    for name in cases {
        let report = run_case(&binary, expected_hash, provider, name, &absent_profile);
        println!(
            "{}",
            json!({"case":name,"confirmed":report["confirmed"],"elapsed_ms":report["elapsed_ms"],
                "terminal":report["snapshot"]["result"]["terminal"],
                "reason":report["snapshot"]["result"]["reason"],"error":report["error"]})
        );
        serde_json::to_writer(&mut output, &report)?;
        output.write_all(b"\n")?;
        output.flush()?;
        reports.push(report);
    }
    let confirmed = reports
        .iter()
        .filter(|report| report["confirmed"] == true)
        .count();
    let summary = json!({"type":"summary","binary":binary,"binary_sha256":expected_hash,
        "provider":provider,"cases":cases.len(),"confirmed":confirmed,"attempts_per_case":1,
        "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,
        "calls":reports.iter().filter_map(|r|r["snapshot"]["result"]["usage"]["calls"].as_u64()).sum::<u64>(),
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
