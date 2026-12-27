use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "t15_mcp/mod.rs"]
mod t15_mcp;

struct Client {
    child: Child,
    input: ChildStdin,
    messages: Receiver<Value>,
}
impl Client {
    fn start() -> Self {
        Self::with_capabilities(json!({"elicitation":{"form":{}}}))
    }
    fn with_capabilities(capabilities: Value) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
        command
            .args(["serve", "--admission", "standard_form"])
            .env("DECISION_BROWSER_PROVIDER", "openai")
            .env(
                "DECISION_BROWSER_CONFIG_FILE",
                std::env::temp_dir().join("decision-browser-absent-test-profile.json"),
            )
            .env_remove("OPENAI_API_KEY")
            .env_remove("TYPESAFE_API_KEY")
            .env_remove("OPENCODE_API_KEY");
        Self::spawn(command, capabilities)
    }
    fn spawn(mut command: Command, capabilities: Value) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else {
                    break;
                };
                let message = serde_json::from_str(&line).unwrap();
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            messages,
        };
        client.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":capabilities,"clientInfo":{"name":"product-protocol-test","version":"1"}}}));
        assert_eq!(client.receive()["result"]["protocolVersion"], "2025-11-25");
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }
    fn send(&mut self, message: Value) {
        serde_json::to_writer(&mut self.input, &message).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
    }
    fn receive(&self) -> Value {
        self.messages.recv_timeout(Duration::from_secs(4)).unwrap()
    }
    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}}));
        self.receive()
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[test]
fn native_discovery_has_both_workflows_and_all_seven_tools() {
    let mut client = Client::start();
    client.send(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
    let answer = client.receive();
    let tools = answer["result"]["tools"].as_array().unwrap();
    let mut names = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(
        names,
        [
            "browser_run",
            "cancel_task",
            "capabilities",
            "get_task",
            "present_admission",
            "read_artifact",
            "start_task"
        ]
    );
    for tool in tools {
        assert!(tool["description"].as_str().unwrap().len() > 20);
        assert!(tool["annotations"].is_object());
        assert!(tool["outputSchema"].is_object());
    }
}
#[test]
fn reads_report_prerequisites_and_unknown_runs_without_starting_work() {
    let mut client = Client::start();
    let caps = client.tool("capabilities", json!({}));
    assert_eq!(
        caps["result"]["structuredContent"]["modes"],
        json!(["isolated", "existing_chrome"])
    );
    assert_eq!(
        caps["result"]["structuredContent"]["production_ready"],
        false
    );
    assert_eq!(
        caps["result"]["structuredContent"]["admission_mode"],
        "standard_form"
    );
    assert_eq!(
        caps["result"]["structuredContent"]["native_human"],
        "NOT_RUN"
    );
    let recovery = client.tool("get_task", json!({}));
    assert_eq!(
        recovery["result"]["structuredContent"],
        json!({"error":"unknown"})
    );
    assert_eq!(recovery["result"]["isError"], true);
}
#[test]
fn capabilities_match_published_native_form_evidence() {
    let mut client = Client::start();
    let caps = client.tool("capabilities", json!({}));
    let fact = &caps["result"]["structuredContent"]["published_form_evidence"][0];
    let report_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(fact["report_path"].as_str().unwrap());
    assert!(report_path.is_file());
    let results: Value =
        serde_json::from_slice(&std::fs::read(report_path.with_file_name("results.json")).unwrap())
            .unwrap();
    assert_eq!(fact["release_version"], results["release_version"]);
    assert_eq!(fact["platform"], results["environment"]["platform"]);
    assert_eq!(fact["architecture"], results["environment"]["architecture"]);
    assert_eq!(fact["binary_sha256"], results["product"]["binary_sha256"]);
    assert_eq!(fact["browser_mode"], "isolated");
    assert_eq!(fact["admission_mode"], "standard_form");
    let client_version = format!(
        "{} {}",
        fact["client"].as_str().unwrap(),
        fact["client_version"].as_str().unwrap()
    );
    assert_eq!(fact["manual_reviewed_values"], json!([true, false]));
    for action in ["accept", "decline"] {
        let observed = results["client_acceptance"]["native_codex"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["expected_form_action"] == action)
            .unwrap();
        assert_eq!(observed["client"], client_version);
        assert_eq!(observed["binary_sha256"], fact["binary_sha256"]);
        assert_eq!(observed["status"], "PASS");
        assert_eq!(observed["native_form_response_observed"], true);
    }
}
#[test]
fn task_scope_existing_chrome_requires_a_valid_explicit_selection() {
    let selected = std::env::temp_dir().join(format!(
        "decision-browser-devtools-test-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    writeln!(
        options.open(&selected).unwrap(),
        "9\n/devtools/browser/protocol-test"
    )
    .unwrap();

    // Checkout is blocked by the worker before any provider call or attachment.
    let request = json!({"request":{
        "goal":"Open the checkout page", "start_url":"https://example.org/checkout",
        "mode":"existing_chrome", "values":{}, "checks":[], "privacy":{},
        "limits":{"max_seconds":5.0}
    }});
    for (path, available) in [
        (None, false),
        (Some(Path::new("DevToolsActivePort")), false),
        (Some(selected.as_path()), true),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
        command
            .args(["serve", "--admission", "task_scope"])
            .env_clear()
            .env("DECISION_BROWSER_PROVIDER", "local");
        if let Some(path) = path {
            command.env("DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT", path);
        }
        let mut client = Client::spawn(command, json!({"elicitation":{"form":{}}}));
        let caps = client.tool("capabilities", json!({}));
        let caps = &caps["result"]["structuredContent"];
        let start = client.tool("start_task", request.clone());
        let result = &start["result"]["structuredContent"];
        assert_eq!(caps["admission_mode"], "task_scope");
        assert!(caps["human_grant_channel"].is_null());
        if available {
            assert_eq!(caps["modes"], json!(["isolated", "existing_chrome"]));
            assert_eq!(result["result"]["terminal"], "queued", "{start}");
            assert!(result["pending_proposal"].is_null());
        } else {
            assert_eq!(caps["modes"], json!(["isolated"]));
            assert_eq!(
                result["error"], "task_scope_existing_chrome_unavailable",
                "{start}"
            );
            assert_eq!(start["result"]["isError"], true);
        }
    }
    std::fs::remove_file(selected).unwrap();
}
#[test]
fn unknown_or_coerced_arguments_are_rejected_before_start() {
    let mut client = Client::start();
    for (name, args) in [
        ("capabilities", json!({"extra":true})),
        ("get_task", json!({"run_id":1})),
        (
            "read_artifact",
            json!({"run_id":"r","artifact_id":"../../private","offset":"0"}),
        ),
        ("start_task", json!({"request":"{}"})),
        (
            "present_admission",
            json!({"run_id":"r","proposal_id":"p","digest":"bad"}),
        ),
    ] {
        let result = client.tool(name, args);
        assert_eq!(result["error"]["code"], -32602, "{result}");
    }
}

#[test]
fn pipelined_keyed_starts_recover_one_run_and_reject_a_rotated_instance() {
    let mut client = Client::start();
    let capabilities = client.tool("capabilities", json!({}));
    let instance = capabilities["result"]["structuredContent"]["server_instance_id"].clone();
    let args = json!({
        "idempotency_key":"lost-start-response","server_instance_id":instance,
        "request":{"goal":"Read the owned page","start_url":"http://127.0.0.1:9/", "values":{},"checks":[],"limits":{"max_seconds":10.0},"privacy":{},"extract":{"mode":"main"}}
    });
    for id in [701, 702] {
        client.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"start_task","arguments":args}}));
    }
    let first = client.receive();
    let second = client.receive();
    assert_eq!(first["id"], 701);
    assert_eq!(second["id"], 702);
    let run_id = first["result"]["structuredContent"]["result"]["run_id"].clone();
    assert!(run_id.is_string());
    assert_eq!(
        second["result"]["structuredContent"]["result"]["run_id"],
        run_id
    );
    let caps = client.tool("capabilities", json!({}));
    assert_eq!(
        caps["result"]["structuredContent"]["idempotency"]["consumed_keys"],
        1
    );
    let mut changed = args.clone();
    changed["request"]["goal"] = json!("Different goal");
    let conflict = client.tool("start_task", changed);
    assert_eq!(
        conflict["result"]["structuredContent"]["error"],
        "idempotency_conflict"
    );
    let cancelled = client.tool("cancel_task", json!({"run_id":run_id}));
    assert_eq!(
        cancelled["result"]["structuredContent"]["result"]["run_id"],
        run_id
    );
    let recovered = client.tool("start_task", args.clone());
    assert_eq!(
        recovered["result"]["structuredContent"]["result"]["run_id"],
        run_id
    );
    let mut replacement = Client::start();
    let stale = replacement.tool("start_task", args);
    assert_eq!(
        stale["result"]["structuredContent"]["error"],
        "server_instance_mismatch"
    );
    let untouched = replacement.tool("get_task", json!({}));
    assert_eq!(untouched["result"]["structuredContent"]["error"], "unknown");
}

#[test]
fn find_is_validated_before_start_and_bound_to_the_admission_and_retry() {
    let mut client = Client::start();
    let caps = client.tool("capabilities", json!({}));
    let mut args = json!({
        "idempotency_key":"find-scope",
        "server_instance_id":caps["result"]["structuredContent"]["server_instance_id"],
        "request":{"goal":"Show details", "start_url":"http://127.0.0.1:9/",
            "find":"price || shipping","values":{},"checks":[],"privacy":{},"limits":{}}
    });
    assert_eq!(
        client.tool("start_task", args.clone())["error"]["code"],
        -32602
    );
    args["request"]["find"] = json!("price | shipping");
    let mut current = client.tool("start_task", args.clone());
    let run_id = current["result"]["structuredContent"]["result"]["run_id"].clone();
    assert!(run_id.is_string(), "{current}");
    let until = Instant::now() + Duration::from_secs(3);
    while current["result"]["structuredContent"]["pending_proposal"].is_null() {
        assert!(Instant::now() < until, "{current}");
        thread::sleep(Duration::from_millis(5));
        current = client.tool("get_task", json!({"run_id":run_id}));
    }
    let scope = &current["result"]["structuredContent"]["pending_proposal"];
    assert_eq!(scope["kind"], "alpha");
    assert_eq!(scope["find"], "price | shipping");
    let retry = client.tool("start_task", args.clone());
    assert_eq!(
        retry["result"]["structuredContent"]["pending_proposal"],
        *scope
    );
    args["request"]["find"] = json!("price|shipping");
    assert_eq!(
        client.tool("start_task", args)["result"]["structuredContent"]["error"],
        "idempotency_conflict"
    );
    present(&mut client, scope);
    let form = client.receive();
    assert!(
        form["params"]["message"]
            .as_str()
            .unwrap()
            .contains("offscreen text")
    );
    client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{"action":"decline"}}));
    let declined = client.receive();
    assert_eq!(
        wait_without_model_calls(&mut client, declined)["reason"],
        "admission_declined"
    );
}

#[test]
fn find_blocked_literal_stops_before_displaying_the_scope() {
    let mut client = Client::start();
    for find in ["private marker", "private  marker | price"] {
        let response = client.tool(
            "browser_run",
            json!({
                "goal":"Show details", "start_url":"http://127.0.0.1:9/", "find":find,
                "privacy":{"blocked_literals":["private marker"]}
            }),
        );
        let result = wait_without_model_calls(&mut client, response);
        assert_eq!(result["reason"], "privacy_blocked", "{result}");
        assert!(!result.to_string().contains("private"));
    }
}

#[test]
fn retained_task_requires_the_bound_form_and_decline_prevents_execution() {
    let mut client = Client::start();
    let started = client.tool(
        "start_task",
        json!({"request":{
            "goal":"Observe the local test page", "start_url":"http://127.0.0.1:9/",
            "values":{},"checks":[],"limits":{"max_seconds":5.0},"privacy":{}
        }}),
    );
    let run = started["result"]["structuredContent"]["result"]["run_id"].clone();
    assert!(run.is_string(), "{started}");
    let mut current = started;
    for _ in 0..100 {
        if current["result"]["structuredContent"]["pending_proposal"].is_object() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        current = client.tool("get_task", json!({"run_id":run}));
    }
    let scope = &current["result"]["structuredContent"]["pending_proposal"];
    assert!(scope.is_object(), "{current}");
    let busy = client.tool(
        "start_task",
        json!({"request":{
            "goal":"Observe the local test page", "start_url":"http://127.0.0.1:9/",
            "values":{},"checks":[],"limits":{},"privacy":{}
        }}),
    );
    assert_eq!(busy["result"]["structuredContent"]["error"], "busy");
    client.send(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"present_admission","arguments":{"run_id":run,"proposal_id":scope["proposal_id"],"digest":scope["digest"]}}}));
    let form = client.receive();
    assert_eq!(form["method"], "elicitation/create");
    client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{"action":"decline"}}));
    let response = client.receive();
    assert_eq!(response["id"], 3);
    assert_eq!(
        response["result"]["structuredContent"]["result"]["terminal"],
        "blocked"
    );
    let recovered = client.tool("get_task", json!({}));
    assert_eq!(
        recovered["result"]["structuredContent"]["result"]["run_id"],
        run
    );
}

fn pending_task(client: &mut Client, seconds: f64) -> Value {
    let mut snapshot = client.tool(
        "start_task",
        json!({"request":{
            "goal":"Observe the local test page", "start_url":"http://127.0.0.1:9/",
            "values":{},"checks":[],"limits":{"max_seconds":seconds},"privacy":{}
        }}),
    );
    for _ in 0..100 {
        if snapshot["result"]["structuredContent"]["pending_proposal"].is_object() {
            return snapshot["result"]["structuredContent"]["pending_proposal"].clone();
        }
        std::thread::sleep(Duration::from_millis(5));
        snapshot = client.tool("get_task", json!({}));
    }
    panic!("pending approval not observed: {snapshot}")
}
fn present(client: &mut Client, scope: &Value) {
    client.send(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"present_admission","arguments":{"run_id":scope["run_id"],"proposal_id":scope["proposal_id"],"digest":scope["digest"]}}}));
}
fn stable_terminal(client: &mut Client, terminal: &str, reason: &str) {
    // Observe repeatedly after the worker settles, catching a later overwrite
    // of the admission snapshot by the execution error mapping.
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(10));
        let snapshot = client.tool("get_task", json!({}));
        let result = &snapshot["result"]["structuredContent"]["result"];
        assert_eq!(result["terminal"], terminal, "{snapshot}");
        assert_eq!(result["reason"], reason, "{snapshot}");
        assert_eq!(result["usage"]["calls"], 0);
        assert_eq!(result["usage"]["steps"], 0);
    }
}
#[test]
fn form_decline_and_cancel_survive_worker_finalization() {
    for (response, terminal, reason) in [
        (json!({"action":"decline"}), "blocked", "admission_declined"),
        (
            json!({"action":"accept","content":{"reviewed":false}}),
            "blocked",
            "admission_declined",
        ),
        (json!({"action":"cancel"}), "cancelled", "cancelled"),
    ] {
        let mut client = Client::start();
        let scope = pending_task(&mut client, 5.0);
        present(&mut client, &scope);
        let form = client.receive();
        assert_eq!(form["method"], "elicitation/create");
        assert_eq!(
            form["params"]["requestedSchema"]["properties"]["reviewed"]["title"],
            "Allow this browser action scope?"
        );
        client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":response}));
        assert_eq!(client.receive()["id"], 3);
        stable_terminal(&mut client, terminal, reason);
    }
}
#[test]
fn form_expiry_survives_worker_finalization() {
    let mut client = Client::start();
    let scope = pending_task(&mut client, 0.4);
    present(&mut client, &scope);
    assert_eq!(client.receive()["method"], "elicitation/create");
    assert_eq!(client.receive()["id"], 3);
    stable_terminal(&mut client, "blocked", "admission_expired");
}
#[test]
fn unsupported_form_client_preserves_the_admission_reason() {
    let mut client = Client::with_capabilities(json!({"elicitation":{"url":{}}}));
    let scope = pending_task(&mut client, 5.0);
    present(&mut client, &scope);
    let response = client.receive();
    assert_eq!(
        response["result"]["structuredContent"]["error"],
        "no_supported_human_grant_channel"
    );
    stable_terminal(&mut client, "blocked", "no_supported_human_grant_channel");
}

struct ExtractFixture {
    origin: String,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ExtractFixture {
    fn start(foreign_origin: Option<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 2048];
                while !bytes.windows(4).any(|value| value == b"\r\n\r\n") {
                    let count = match stream.read(&mut chunk) {
                        Ok(count) => count,
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            break;
                        }
                        Err(error) => panic!("fixture read failed: {error}"),
                    };
                    if count == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..count]);
                    assert!(bytes.len() <= 16384, "fixture headers too large");
                }
                if !bytes.windows(4).any(|value| value == b"\r\n\r\n") {
                    continue;
                }
                let headers = String::from_utf8(bytes).unwrap();
                let mut line = headers
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = line.next().unwrap_or_default().to_owned();
                let path = line.next().unwrap_or_default().to_owned();
                recorded.lock().unwrap().push((method, path.clone()));
                let permanent = |location: &str| {
                    (
                        "301 Moved Permanently",
                        format!("Location: {location}\r\n"),
                        String::new(),
                    )
                };
                let (status, extra, body) = match path.split('?').next().unwrap_or_default() {
                    "/read" => ("200 OK", String::new(), extract_page()),
                    "/images" => ("200 OK", String::new(), image_page().into()),
                    "/example" => (
                        "200 OK", String::new(),
                        "<!doctype html><title>Example Domain</title><main><p>Example text.</p></main>".into(),
                    ),
                    "/large" => (
                        "200 OK",
                        String::new(),
                        format!(
                            "<!doctype html><title>Large</title><main><p>{}</p></main>",
                            "А😀&\"".repeat(12000)
                        ),
                    ),
                    "/redirect" => (
                        "302 Found",
                        format!(
                            "Location: {}/landing\r\n",
                            foreign_origin.as_deref().unwrap()
                        ),
                        String::new(),
                    ),
                    "/same-redirect" => {
                        ("302 Found", "Location: /read\r\n".to_owned(), String::new())
                    }
                    "/example/" => permanent("/example"),
                    "/read/" => ("308 Permanent Redirect", "Location: /read\r\n".into(), String::new()),
                    "/temporary/" => ("302 Found", "Location: /temporary\r\n".into(), String::new()),
                    "/changed/" => permanent("/changed-path"),
                    "/query/" => permanent("/query?new=1"),
                    "/fragment/" => permanent("/fragment#new"),
                    "/foreign/" => permanent(&format!("{}/foreign", foreign_origin.as_deref().unwrap())),
                    "/chain/" => permanent("/chain"),
                    "/chain" => permanent("/landing"),
                    "/choice/" => permanent("/choice"),
                    "/choice" => ("300 Multiple Choices", String::new(), extract_page()),
                    "/missing/" => ("301 Moved Permanently", String::new(), extract_page()),
                    _ => (
                        "200 OK",
                        String::new(),
                        "<!doctype html><p>Trap</p>".to_owned(),
                    ),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            origin,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    fn requests(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for ExtractFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take()
            && let Err(error) = worker.join()
            && !thread::panicking()
        {
            std::panic::resume_unwind(error);
        }
    }
}

fn extract_page() -> String {
    r#"<!doctype html><meta charset="utf-8"><title> Public   title </title>
        <main><p> А&nbsp;  Б </p><p>В<br>Г</p>
        <p hidden>Hidden canary</p>
        <input value="Input canary"><textarea>Textarea canary</textarea>
        <select><option>Select canary</option></select>
        <p style="margin-top:130vh">Нижний абзац</p></main>
        <main>Second main canary</main><article>Other article</article>
        <a href="/a?q=secret#part">А</a><a href="/a?q=secret#part">А</a>
        <a href="javascript:void(0)">Ignored scheme</a>
        <table><tr><th colspan="2">H</th></tr><tr>
        <td rowspan="2">A<table><tr><td>Nested canary</td></tr></table></td><td>B</td></tr>
        <tr><td>C</td></tr></table>
        <script>
        fetch('/effect', {method:'POST', body:'should-never-arrive'}).catch(()=>{});
        </script>"#
        .to_owned()
}

fn image_page() -> &'static str {
    r#"<!doctype html><meta charset="utf-8"><title>Images</title>
        <style>img,svg {width:120px;height:60px}</style>
        <img alt="Outside main"><img alt="A bright sky">
        <main>
        <h1>Rainfall</h1>
        <figure><img alt=" A  bright&#10;sky "><figcaption>At sunrise</figcaption></figure>
        <img alt="A bright sky">
        <p>Before<img alt="A bright sky">after</p>
        <pre><span>Left </span><span> right</span></pre>
        <p>Start <img alt="Compass"> <img alt="Compass"> end</p>
        <figure><img alt="Seasonal averages"><figcaption>Seasonal <b>averages</b></figcaption></figure>
        <figure><img alt="Sources"><figcaption><a href="/sources">Sources</a></figcaption></figure>
        <p><img alt="3/2 (e^10 - 1) ≈ 33038" aria-label="Ignored second name"></p>
        <svg aria-label="Rainfall"><title>Ignored fallback</title></svg>
        <svg><title>Wind direction</title></svg>
        <img aria-label="Temperature">
        <img alt="" aria-label="Decorative"><img alt="   " title="Decorative">
        <img role="presentation" alt="Decorative"><img role="none" alt="Decorative">
        <img alt="Image unavailable"><img alt="spacer"><img alt="tracking pixel">
        <img alt="Pixel GIF" style="width:1px" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==">
        <svg style="height:1px"><title>Pixel SVG</title></svg>
        <div hidden><img alt="Hidden"></div><img aria-hidden="true" alt="Hidden">
        <svg role="presentation"><title>Decorative</title></svg>
        <svg><title aria-hidden="true">Hidden</title></svg>
        <img style="opacity:0" alt="Hidden"><img style="display:none" alt="Hidden">
        <button><img alt="Private"></button><details><summary>Details</summary><img alt="Private"></details>
        <a href="/one"><img alt="Map"><img alt="Map"></a>
        <a href="/two"><img alt="Map"></a>
        <a href="/three"><img alt="Download">Download</a>
        <a href="/four"><svg aria-label="Search"></svg>Search</a>
        <a href="/five"><figure><img alt="Route"><figcaption>Route</figcaption></figure>Details</a>
        <figure><a href="/six"><img alt="Lake"></a><figcaption>Lake</figcaption></figure>
        <table><tr><td><img alt="Sunny"><img alt="Sunny"></td><td><img alt="Sunny"></td></tr></table>
        <figure><table><tr>
        <td>City<figure><img alt="Snow"><figcaption>Snow</figcaption></figure></td>
        <td><img alt="Fog"></td></tr></table><figcaption>Fog</figcaption></figure>
        </main>"#
}

fn chrome_executable() -> PathBuf {
    std::env::var_os("DECISION_BROWSER_CHROME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            [
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/usr/bin/google-chrome",
                "/usr/bin/google-chrome-stable",
                "/usr/bin/chromium",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .expect("installed Chrome is required")
        })
}

fn extract_client(
    policy: &str,
    provider_endpoint: Option<&str>,
    port_file: Option<&Path>,
) -> Client {
    let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
    command
        .args(["serve", "--admission", policy])
        .env_clear()
        .env("DECISION_BROWSER_CHROME", chrome_executable())
        .env("DECISION_BROWSER_PROVIDER", "missing-extraction-provider");
    if let Some(endpoint) = provider_endpoint {
        command
            .env("DECISION_BROWSER_PROVIDER", "local")
            .env("DECISION_BROWSER_ENDPOINT", endpoint);
    }
    if let Some(path) = port_file {
        command.env("DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT", path);
    }
    Client::spawn(command, json!({"elicitation":{"form":{}}}))
}

fn extract_request(url: &str, mode: &str) -> Value {
    json!({
        "goal":"Read this local page", "start_url":url, "mode":"isolated",
        "values":{}, "checks":[], "privacy":{},
        "limits":{"max_seconds":15}, "extract":{"mode":mode}
    })
}

#[cfg(unix)]
#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn isolated_chrome_with_temporary_home_uses_platform_keychain_policy() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("db-keychain-{}-{timestamp}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let wrapper = root.join("chrome");
    // Observe the real launch without depending on a Keychain prompt or a public HTTPS site.
    fs::write(
        &wrapper,
        "#!/bin/sh\nset -eu\nprintf '%s\\n' \"$@\" > \"$0.args\"\nexec \"$REAL_CHROME\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_decision-browser"))
        .arg("probe-browser")
        .env_clear()
        .env("HOME", &home)
        .env("DECISION_BROWSER_CHROME", &wrapper)
        .env("REAL_CHROME", chrome_executable())
        .output()
        .unwrap();
    let args = fs::read_to_string(wrapper.with_extension("args"));
    fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{output:?}");
    let args = args.unwrap();
    assert!(args.lines().any(|arg| arg.starts_with("--user-data-dir=")));
    assert_eq!(
        args.lines().any(|arg| arg == "--use-mock-keychain"),
        cfg!(target_os = "macos"),
        "only disposable macOS profiles should avoid the login Keychain"
    );
}

#[test]
fn browser_launch_failure_reports_a_fixed_stage_and_code() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
    command
        .args(["serve", "--admission", "task_scope"])
        .env_clear()
        .env("DECISION_BROWSER_PROVIDER", "local")
        .env(
            "DECISION_BROWSER_ENDPOINT",
            "http://127.0.0.1:9/v1/systemone",
        )
        .env("DECISION_BROWSER_MODEL", "test-local")
        .env("DECISION_BROWSER_CHROME", std::env::temp_dir());
    let mut client = Client::spawn(command, json!({}));
    let started = client.tool(
        "start_task",
        json!({"request":{
            "goal":"Observe the local test page", "start_url":"http://127.0.0.1:9/",
            "values":{},"checks":[],"privacy":{},"limits":{"max_seconds":5.0}
        }}),
    );
    let result = wait_without_model_calls(&mut client, started);
    assert_eq!(result["terminal"], "failed", "{result}");
    assert_eq!(result["reason"], "execution_failed", "{result}");
    assert_eq!(result["artifact_ids"], json!([]));
    assert_eq!(
        result["evidence"],
        json!(["browser:stage=chrome_launch code=executable_unavailable"])
    );
    let read = start_extract(&mut client, extract_request("http://127.0.0.1:9/", "main"));
    assert_eq!(read["reason"], "execution_failed", "{read}");
    assert_eq!(read["evidence"], result["evidence"]);
    assert_eq!(read["artifact_ids"], json!([]));
}

fn wait_without_model_calls(client: &mut Client, started: Value) -> Value {
    assert_ne!(started["result"]["isError"], true, "{started}");
    let run = started["result"]["structuredContent"]["result"]["run_id"].clone();
    assert!(run.is_string(), "{started}");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut current = started;
    loop {
        let snapshot = &current["result"]["structuredContent"];
        assert!(snapshot["pending_proposal"].is_null(), "{current}");
        let result = &snapshot["result"];
        if !matches!(result["terminal"].as_str(), Some("queued" | "running")) {
            assert_eq!(result["usage"]["calls"], 0, "{result}");
            assert!(
                result["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|item| { !item.as_str().unwrap().starts_with("model:") }),
                "{result}"
            );
            assert_eq!(result["usage"]["steps"], 0, "{result}");
            return result.clone();
        }
        assert!(Instant::now() < deadline, "{current}");
        thread::sleep(Duration::from_millis(10));
        current = client.tool("get_task", json!({"run_id":run}));
    }
}

fn start_extract(client: &mut Client, request: Value) -> Value {
    let started = client.tool("start_task", json!({"request":request}));
    wait_without_model_calls(client, started)
}

fn artifact_bytes(client: &mut Client, result: &Value, channel: &str, limit: usize) -> Vec<u8> {
    use base64::Engine;
    let ids = result["artifact_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "{result}");
    let mut bytes = Vec::new();
    let mut expected_hash = None;
    loop {
        let response = client.tool(
            "read_artifact",
            json!({
                "run_id":result["run_id"],"artifact_id":ids[0],
                "channel":channel,"offset":bytes.len(),"limit":limit
            }),
        );
        let data = &response["result"]["structuredContent"];
        assert_eq!(data["offset"], bytes.len(), "{response}");
        let content = if channel == "resource" {
            &response["result"]["content"][0]["resource"]["blob"]
        } else {
            &data["content"]
        };
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(content.as_str().unwrap())
            .unwrap();
        assert_eq!(data["chunk_sha256"], artifact_hash(&chunk));
        if let Some(hash) = &expected_hash {
            assert_eq!(&data["sha256"], hash);
        } else {
            expected_hash = Some(data["sha256"].clone());
        }
        bytes.extend(chunk);
        if data["eof"] == true {
            assert_eq!(data["total_bytes"], bytes.len(), "{response}");
            assert!(data["next_offset"].is_null());
            break;
        }
        assert_eq!(data["next_offset"], bytes.len(), "{response}");
    }
    assert_eq!(expected_hash.unwrap(), artifact_hash(&bytes));
    bytes
}

fn artifact_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn assert_extract_envelope(value: &Value, mode: &str, url: &str) {
    let mut keys = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        [
            "data",
            "kind",
            "mode",
            "source",
            "title",
            "truncated",
            "truncation_reasons",
            "url",
            "version"
        ]
    );
    assert_eq!(value["version"], 1);
    assert_eq!(value["kind"], "page_extract");
    assert_eq!(value["mode"], mode);
    assert_eq!(value["url"], url);
    assert_eq!(value["title"], "Public title");
    assert_eq!(value["truncated"], false);
    assert_eq!(value["truncation_reasons"], json!([]));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_reports_connection_refused_without_publishing_an_artifact() {
    let mut client = extract_client("task_scope", None, None);
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let request = extract_request(&format!("http://127.0.0.1:{port}/private-path"), "main");
    let result = start_extract(&mut client, request);
    assert_eq!(result["terminal"], "failed", "{result}");
    assert_eq!(result["reason"], "execution_failed", "{result}");
    assert_eq!(
        result["evidence"],
        json!(["browser:stage=initial_navigation code=connection_refused"])
    );
    assert_eq!(result["artifact_ids"], json!([]));
    assert_eq!(result["usage"]["stored_bytes"], 0);
    assert!(!result.to_string().contains("private-path"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_quick_start_verifies_title_and_reads_the_hashed_artifact() {
    let mut request: Value =
        serde_json::from_str(include_str!("../examples/live-readonly-task.json")).unwrap();
    let fixture = ExtractFixture::start(None);
    request["start_url"] = json!(fixture.url("/example"));
    let mut client = extract_client("task_scope", None, None);
    let result = start_extract(&mut client, request);
    assert_eq!(result["terminal"], "verified", "{result}");
    let bytes = artifact_bytes(&mut client, &result, "structured", 128);
    let artifact: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(artifact["title"], "Example Domain");
    assert_eq!(artifact["data"]["text"], "Example text.");
    assert_eq!(artifact["truncated"], false);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_modes_use_stdio_without_provider_requests_and_filter_private_content() {
    let provider_trap = ExtractFixture::start(None);
    let fixture = ExtractFixture::start(None);
    for mode in ["main", "text", "links", "tables"] {
        let endpoint = provider_trap.url("/provider");
        let mut client = extract_client("task_scope", Some(&endpoint), None);
        let caps = client.tool("capabilities", json!({}));
        assert_eq!(
            caps["result"]["structuredContent"]["extract"],
            json!({
                "version":1,"modes":["main","text","links","tables"],
                "default_max_bytes":64000,"max_bytes":1000000
            })
        );
        let mut request = extract_request(&fixture.url("/read"), mode);
        request["checks"] = json!([{"kind":"text","target":"title","expected":" Public   title "}]);
        let result = start_extract(&mut client, request);
        assert_eq!(result["terminal"], "verified", "{result}");
        let bytes = artifact_bytes(&mut client, &result, "structured", 127);
        let legacy = client.tool(
            "read_artifact",
            json!({
                "run_id":result["run_id"],"artifact_id":result["artifact_ids"][0]
            }),
        );
        use base64::Engine;
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(
                    legacy["result"]["structuredContent"]["content"]
                        .as_str()
                        .unwrap()
                )
                .unwrap(),
            bytes
        );
        let artifact: Value = serde_json::from_slice(&bytes).unwrap();
        assert_extract_envelope(&artifact, mode, &fixture.url("/read"));
        match mode {
            "main" => {
                assert_eq!(artifact["source"], "main");
                assert_eq!(artifact["data"], json!({"text":"А Б\nВ\nГ\nНижний абзац"}));
            }
            "text" => {
                let text = artifact["data"]["text"].as_str().unwrap();
                assert!(text.contains("Нижний абзац"));
                assert!(text.contains("Second main canary"));
                assert!(!text.contains("Hidden canary"));
                assert!(!text.contains("Input canary"));
                assert!(!text.contains("Textarea canary"));
                assert!(!text.contains("Select canary"));
            }
            "links" => assert_eq!(
                artifact["data"],
                json!({"links":[
                    {"text":"А","href":fixture.url("/a")},
                    {"text":"А","href":fixture.url("/a")}
                ]})
            ),
            "tables" => assert_eq!(
                artifact["data"],
                json!({"tables":[{"rows":[
                    {"cells":[{"text":"H","header":true,"row_span":1,"col_span":2}]},
                    {"cells":[
                        {"text":"A","header":false,"row_span":2,"col_span":1},
                        {"text":"B","header":false,"row_span":1,"col_span":1}
                    ]},
                    {"cells":[{"text":"C","header":false,"row_span":1,"col_span":1}]}
                ]}]})
            ),
            _ => unreachable!(),
        }
        assert!(fixture.requests().iter().all(|(method, _)| method == "GET"));
    }
    assert!(
        provider_trap.requests().is_empty(),
        "extract called the model transport"
    );

    let mut client = extract_client("task_scope", None, None);
    let mut ordinary = extract_request(&fixture.url("/read"), "main");
    ordinary.as_object_mut().unwrap().remove("extract");
    let rejected = client.tool("start_task", json!({"request":ordinary}));
    assert_eq!(
        rejected["result"]["structuredContent"]["error"],
        "provider_unavailable"
    );
    let result = start_extract(&mut client, extract_request(&fixture.url("/read"), "main"));
    assert_eq!(result["terminal"], "completed_unverified", "{result}");
    assert_eq!(result["functional"], "unverified");
    assert_eq!(result["artifact_ids"].as_array().unwrap().len(), 1);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_image_descriptions_are_visible_scoped_and_deduplicated() {
    let fixture = ExtractFixture::start(None);
    let mut client = extract_client("task_scope", None, None);
    for mode in ["main", "text", "links", "tables"] {
        let result = start_extract(&mut client, extract_request(&fixture.url("/images"), mode));
        assert_eq!(result["terminal"], "completed_unverified", "{result}");
        let bytes = artifact_bytes(&mut client, &result, "structured", 127);
        let artifact: Value = serde_json::from_slice(&bytes).unwrap();
        let data = &artifact["data"];
        match mode {
            "main" | "text" => {
                let text = data["text"].as_str().unwrap();
                assert_eq!(text.contains("Outside main"), mode == "text", "{text}");
                for label in [
                    "A bright sky",
                    "3/2 (e^10 - 1) ≈ 33038",
                    "Rainfall",
                    "Wind direction",
                    "Temperature",
                    "Map",
                    "Sunny",
                ] {
                    assert_eq!(
                        text.matches(&format!("[image: {label}]")).count(),
                        1,
                        "{text}"
                    );
                }
                assert!(text.contains("At sunrise"));
                assert!(text.contains("Before after"), "{text}");
                assert!(text.contains("Left  right"), "{text}");
                assert!(text.contains("Start [image: Compass] end"), "{text}");
                assert_eq!(text.matches("Seasonal averages").count(), 1, "{text}");
                assert_eq!(text.matches("Sources").count(), 1, "{text}");
                assert_eq!(text.matches("Search").count(), 1, "{text}");
                assert_eq!(text.matches("Download").count(), 1, "{text}");
                for excluded in [
                    "Ignored",
                    "Decorative",
                    "Image unavailable",
                    "spacer",
                    "tracking pixel",
                    "Pixel",
                    "Hidden",
                    "Private",
                    "[image: ]",
                ] {
                    assert!(!text.contains(excluded), "{text}");
                }
            }
            "links" => assert_eq!(
                data["links"],
                json!([
                    {"text":"Sources", "href":fixture.url("/sources")},
                    {"text":"[image: Map]", "href":fixture.url("/one")},
                    {"text":"[image: Map]", "href":fixture.url("/two")},
                    {"text":"Download", "href":fixture.url("/three")},
                    {"text":"Search", "href":fixture.url("/four")},
                    {"text":"Route\nDetails", "href":fixture.url("/five")},
                    {"text":"[image: Lake]", "href":fixture.url("/six")}
                ])
            ),
            "tables" => {
                let cells = data["tables"][0]["rows"][0]["cells"].as_array().unwrap();
                assert_eq!(cells.len(), 2);
                for cell in cells {
                    assert_eq!(cell["text"], "[image: Sunny]");
                }
                let cells = &data["tables"][1]["rows"][0]["cells"];
                assert_eq!(cells[0]["text"], "City\nSnow");
                assert_eq!(cells[1]["text"], "[image: Fog]");
            }
            _ => unreachable!(),
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_image_privacy_precedes_artifact_truncation() {
    let fixture = ExtractFixture::start(None);
    let mut client = extract_client("task_scope", None, None);
    let mut request = extract_request(&fixture.url("/images"), "main");
    request["extract"]["max_bytes"] = json!(220);
    request["privacy"] = json!({"blocked_literals":["33038"]});
    let result = start_extract(&mut client, request);
    assert_eq!(result["reason"], "privacy_blocked", "{result}");
    assert_eq!(result["artifact_ids"], json!([]));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_artifacts_obey_limits_hashes_checks_and_raw_url_privacy() {
    let fixture = ExtractFixture::start(None);
    let mut client = extract_client("task_scope", None, None);
    let mut large = extract_request(&fixture.url("/large"), "text");
    large["extract"]["max_bytes"] = json!(90000);
    let result = start_extract(&mut client, large);
    assert_eq!(result["terminal"], "completed_unverified", "{result}");
    let bytes = artifact_bytes(&mut client, &result, "structured", 16000);
    assert!(bytes.len() > 65536 && bytes.len() <= 90000);
    assert_eq!(
        artifact_bytes(&mut client, &result, "resource", 13000),
        bytes
    );
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["truncated"], true);
    assert_eq!(value["truncation_reasons"], json!(["max_bytes"]));
    assert!(value["data"]["text"].as_str().is_some());
    let mut restarted = extract_client("task_scope", None, None);
    let missing = restarted.tool(
        "read_artifact",
        json!({
            "run_id":result["run_id"],"artifact_id":result["artifact_ids"][0]
        }),
    );
    assert_eq!(missing["result"]["structuredContent"]["error"], "unknown");

    let mut budget_client = extract_client("task_scope", None, None);
    let mut too_small = extract_request(&fixture.url("/read"), "main");
    too_small["limits"]["max_stored_bytes"] = json!(1);
    let result = start_extract(&mut budget_client, too_small);
    assert_eq!(result["terminal"], "limit_exceeded", "{result}");
    assert_eq!(result["reason"], "storage_limit", "{result}");
    assert!(result["artifact_ids"].as_array().unwrap().is_empty());

    for (checks, privacy, terminal, reason) in [
        (
            json!([{"kind":"text","target":"title","expected":"Wrong title"}]),
            json!({}),
            "verification_failed",
            "verification_failed",
        ),
        (
            json!([]),
            json!({"blocked_literals":["secret"]}),
            "blocked",
            "privacy_blocked",
        ),
    ] {
        let mut client = extract_client("task_scope", None, None);
        let mut request = extract_request(&fixture.url("/read"), "links");
        request["checks"] = checks;
        request["privacy"] = privacy;
        let result = start_extract(&mut client, request);
        assert_eq!(result["terminal"], terminal, "{result}");
        assert_eq!(result["reason"], reason, "{result}");
        assert!(
            result["artifact_ids"].as_array().unwrap().is_empty(),
            "{result}"
        );
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_follows_only_one_initial_permanent_trailing_slash_removal() {
    let foreign = ExtractFixture::start(None);
    let fixture = ExtractFixture::start(Some(foreign.origin.clone()));
    let mut client = extract_client("task_scope", None, None);
    for (path, title) in [("/example", "Example Domain"), ("/read", "Public title")] {
        let url = fixture.url(path);
        let mut request = extract_request(&format!("{url}/"), "main");
        request["checks"] = json!([{"kind":"route","expected":url}]);
        let result = start_extract(&mut client, request);
        assert_eq!(result["terminal"], "verified", "{result}");
        assert_eq!(result["last_url"], url);
        let bytes = artifact_bytes(&mut client, &result, "structured", 127);
        let artifact: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(artifact["url"], url);
        assert_eq!(artifact["title"], title);
    }

    for path in [
        "/temporary/",
        "/changed/",
        "/query/",
        "/fragment/",
        "/foreign/",
        "/example/?old=1",
        "/example/#old",
        "/chain/",
        "/choice/",
        "/missing/",
    ] {
        let before = fixture.requests().len();
        let result = start_extract(&mut client, extract_request(&fixture.url(path), "main"));
        assert_eq!(result["reason"], "document_changed", "{path}: {result}");
        assert_eq!(result["artifact_ids"], json!([]), "{path}: {result}");
        let requests = fixture.requests();
        let observed: Vec<_> = requests[before..]
            .iter()
            .filter(|(_, url)| url != "/favicon.ico")
            .map(|(_, url)| url.as_str())
            .collect();
        let mut expected = vec![path.split('#').next().unwrap()];
        if matches!(path, "/chain/" | "/choice/") {
            expected.push(path.trim_end_matches('/'));
        }
        assert_eq!(observed, expected, "{path}");
    }
    assert!(foreign.requests().is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_rejects_redirects_and_retains_form_denial_and_cancellation() {
    let foreign = ExtractFixture::start(None);
    let fixture = ExtractFixture::start(Some(foreign.origin.clone()));
    for path in ["/redirect", "/same-redirect"] {
        let mut client = extract_client("task_scope", None, None);
        let result = start_extract(&mut client, extract_request(&fixture.url(path), "main"));
        assert!(
            result["artifact_ids"].as_array().unwrap().is_empty(),
            "{result}"
        );
        assert_ne!(result["terminal"], "verified", "{result}");
        assert_eq!(result["usage"]["stored_bytes"], 0);
    }
    assert!(
        foreign.requests().is_empty(),
        "foreign redirect reached the server"
    );
    let before = fixture.requests().len();
    for (action, terminal, reason) in [
        ("decline", "blocked", "admission_declined"),
        ("cancel", "cancelled", "cancelled"),
    ] {
        let mut client = extract_client("standard_form", None, None);
        let mut snapshot = client.tool(
            "start_task",
            json!({
                "request":extract_request(&fixture.url("/read"), "main")
            }),
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while snapshot["result"]["structuredContent"]["pending_proposal"].is_null() {
            assert!(Instant::now() < deadline, "{snapshot}");
            thread::sleep(Duration::from_millis(10));
            snapshot = client.tool("get_task", json!({}));
        }
        let scope = snapshot["result"]["structuredContent"]["pending_proposal"].clone();
        assert_eq!(scope["operations"], json!(["navigate", "read"]));
        present(&mut client, &scope);
        let form = client.receive();
        assert_eq!(form["method"], "elicitation/create");
        client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{"action":action}}));
        assert_eq!(client.receive()["id"], 3);
        stable_terminal(&mut client, terminal, reason);
        let result = client.tool("get_task", json!({}));
        assert!(
            result["result"]["structuredContent"]["result"]["artifact_ids"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        fixture.requests().len(),
        before,
        "denied extraction made a page request"
    );

    let mut client = extract_client("standard_form", None, None);
    let mut snapshot = client.tool(
        "start_task",
        json!({
            "request":extract_request(&fixture.url("/read"), "main")
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while snapshot["result"]["structuredContent"]["pending_proposal"].is_null() {
        assert!(Instant::now() < deadline, "{snapshot}");
        thread::sleep(Duration::from_millis(10));
        snapshot = client.tool("get_task", json!({}));
    }
    let scope = snapshot["result"]["structuredContent"]["pending_proposal"].clone();
    present(&mut client, &scope);
    let form = client.receive();
    assert_eq!(form["method"], "elicitation/create");
    client.send(json!({
        "jsonrpc":"2.0","id":form["id"],
        "result":{"action":"accept","content":{"reviewed":true}}
    }));
    let admitted = client.receive();
    let result = wait_without_model_calls(&mut client, admitted);
    assert_eq!(result["terminal"], "completed_unverified", "{result}");
    assert_eq!(result["artifact_ids"].as_array().unwrap().len(), 1);
    assert_eq!(result["admission_class"], "ordinary_admitted");
}

struct ExtractionChrome {
    child: Child,
    profile: PathBuf,
}

impl ExtractionChrome {
    fn start() -> Self {
        let profile = std::env::temp_dir().join(format!(
            "decision-browser-extraction-chrome-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&profile).unwrap();
        let mut command = Command::new(chrome_executable());
        command.args([
            "--headless=new",
            "--remote-debugging-address=127.0.0.1",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--password-store=basic",
        ]);
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command.spawn().unwrap();
        let mut chrome = Self { child, profile };
        let deadline = Instant::now() + Duration::from_secs(15);
        while !chrome.port_file().is_file() {
            assert!(
                chrome.child.try_wait().unwrap().is_none(),
                "Chrome exited before CDP"
            );
            assert!(Instant::now() < deadline, "Chrome CDP did not start");
            thread::sleep(Duration::from_millis(20));
        }
        chrome
    }

    fn port_file(&self) -> PathBuf {
        self.profile.join("DevToolsActivePort")
    }

    fn targets(&self) -> Vec<(String, String)> {
        use tungstenite::{Message, client};
        let file = std::fs::read_to_string(self.port_file()).unwrap();
        let mut lines = file.lines();
        let port = lines.next().unwrap().parse::<u16>().unwrap();
        let endpoint = format!("ws://127.0.0.1:{port}{}", lines.next().unwrap());
        let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut socket, _) = client(endpoint, stream).unwrap();
        socket
            .send(Message::Text(
                json!({"id":1,"method":"Target.getTargets"})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        loop {
            let Message::Text(text) = socket.read().unwrap() else {
                continue;
            };
            let message: Value = serde_json::from_str(&text).unwrap();
            if message["id"] != 1 {
                continue;
            }
            let mut targets = message["result"]["targetInfos"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|target| target["type"] == "page")
                .map(|target| {
                    (
                        target["targetId"].as_str().unwrap().to_owned(),
                        target["url"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<Vec<_>>();
            targets.sort();
            return targets;
        }
    }
}

impl Drop for ExtractionChrome {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL)
        };
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_existing_chrome_rejects_permanent_redirects_before_the_second_get() {
    let fixture = ExtractFixture::start(None);
    let chrome = ExtractionChrome::start();
    let before = chrome.targets();
    let mut client = extract_client("task_scope", None, Some(&chrome.port_file()));
    for path in ["/example/", "/read/"] {
        let mut request = extract_request(&fixture.url(path), "main");
        request["mode"] = json!("existing_chrome");
        let result = start_extract(&mut client, request);
        assert_eq!(result["reason"], "document_changed", "{path}: {result}");
        assert_eq!(result["artifact_ids"], json!([]), "{path}: {result}");
        assert_eq!(chrome.targets(), before);
    }
    let paths: Vec<_> = fixture
        .requests()
        .into_iter()
        .map(|(_, path)| path)
        .filter(|path| path != "/favicon.ico")
        .collect();
    assert_eq!(paths, ["/example/", "/read/"]);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_existing_chrome_closes_only_its_task_tab_without_a_form() {
    let fixture = ExtractFixture::start(None);
    let mut chrome = ExtractionChrome::start();
    let before = chrome.targets();
    assert_eq!(before.len(), 1);
    let mut client = extract_client("task_scope", None, Some(&chrome.port_file()));
    let mut request = extract_request(&fixture.url("/read"), "main");
    request["mode"] = json!("existing_chrome");
    let result = start_extract(&mut client, request);
    assert_eq!(result["terminal"], "completed_unverified", "{result}");
    assert_eq!(result["usage"]["calls"], 0);
    let artifact: Value =
        serde_json::from_slice(&artifact_bytes(&mut client, &result, "structured", 65536)).unwrap();
    assert_eq!(artifact["data"]["text"], "А Б\nВ\nГ\nНижний абзац");
    assert_eq!(chrome.targets(), before);
    assert!(chrome.child.try_wait().unwrap().is_none());
    assert!(fixture.requests().iter().all(|(method, _)| method == "GET"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn extraction_sequential_runs_keep_prior_artifacts_and_isolate_cancellation() {
    let fixture = ExtractFixture::start(None);
    let mut client = extract_client("task_scope", None, None);
    let first = start_extract(&mut client, extract_request(&fixture.url("/read"), "main"));
    let first_bytes = artifact_bytes(&mut client, &first, "structured", 127);
    let second_start = client.tool(
        "start_task",
        json!({"request":extract_request(&fixture.url("/read"), "tables")}),
    );
    assert_ne!(second_start["result"]["isError"], true, "{second_start}");
    let second_id = second_start["result"]["structuredContent"]["result"]["run_id"].clone();
    assert_ne!(second_id, first["run_id"]);
    let recovered = client.tool("get_task", json!({}));
    assert_eq!(
        recovered["result"]["structuredContent"]["result"]["run_id"],
        second_id
    );
    let cancelled = client.tool("cancel_task", json!({"run_id":first["run_id"]}));
    assert_eq!(cancelled["result"]["structuredContent"]["result"], first);
    let stale_form = client.tool(
        "present_admission",
        json!({
            "run_id":first["run_id"],"proposal_id":"old","digest":"0".repeat(64)
        }),
    );
    assert_eq!(
        stale_form["result"]["structuredContent"]["error"],
        "presentation_resolved"
    );
    let second = wait_without_model_calls(&mut client, second_start);
    assert_eq!(second["terminal"], "completed_unverified");
    let second_bytes = artifact_bytes(&mut client, &second, "resource", 127);
    assert_ne!(first_bytes, second_bytes);
    assert_eq!(
        artifact_bytes(&mut client, &first, "resource", 113),
        first_bytes
    );
    let mut invalid_next = extract_request(&fixture.url("/read"), "main");
    invalid_next.as_object_mut().unwrap().remove("extract");
    let rejected = client.tool("start_task", json!({"request":invalid_next}));
    assert_eq!(
        rejected["result"]["structuredContent"]["error"],
        "provider_unavailable"
    );
    let recovered = client.tool("get_task", json!({"run_id":null}));
    assert_eq!(recovered["result"]["structuredContent"]["result"], second);
    assert_eq!(
        artifact_bytes(&mut client, &first, "structured", 97),
        first_bytes
    );
    assert!(fixture.requests().iter().all(|(method, _)| method == "GET"));
}

#[test]
fn browser_workflows_are_advertised_and_reject_invalid_starts() {
    let mut client = extract_client("task_scope", None, None);
    let capabilities = client.tool("capabilities", json!({}));
    assert_eq!(
        capabilities["result"]["structuredContent"]["workflows"],
        json!({
            "simple":{"tool":"browser_run","wait_seconds":60},
            "confirmed":{"tool":"start_task","require_confirmation":true}
        })
    );
    let unavailable = client.tool(
        "browser_run",
        json!({"goal":"Read heading","start_url":"https://example.org/"}),
    );
    assert_eq!(
        unavailable["result"]["structuredContent"]["error"],
        "provider_unavailable"
    );
    for invalid in [
        json!({"goal":" ","start_url":"https://example.org/"}),
        json!({"goal":"Read","start_url":"https://example.org/","require_confirmation":false}),
        json!({"goal":"Read","start_url":"https://example.org/","checks":null}),
        json!({"goal":"Read","start_url":"https://example.org/","values":{"x":1}}),
        json!({"goal":"Read","start_url":"https://example.org/","limits":{"max_steps":0}}),
    ] {
        let rejected = client.tool("browser_run", invalid);
        assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    }
    assert_eq!(
        client.tool("get_task", json!({}))["result"]["structuredContent"]["error"],
        "unknown"
    );
}

#[test]
fn confirmed_workflow_requires_form_support_before_starting_a_run() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
    command
        .args(["serve", "--admission", "task_scope"])
        .env_clear();
    let mut client = Client::spawn(command, json!({}));
    let mut request = extract_request("https://example.org/", "main");
    request["require_confirmation"] = json!(true);
    let response = client.tool("start_task", json!({"request":request}));
    assert_eq!(
        response["result"]["structuredContent"]["error"], "no_supported_human_grant_channel",
        "{response}"
    );
    assert_eq!(
        client.tool("get_task", json!({}))["result"]["structuredContent"]["error"],
        "unknown"
    );
}

#[test]
fn extraction_permissions_are_scoped_and_visible_before_approval() {
    let endpoint = "wss://gateway.example.test/v1/results";
    let rules = format!(
        "https://example.test/input {endpoint}\nhttps://example.test/old https://example.test/current\nhttps://example.test/search +stamp"
    );
    for (path, field, permission) in [
        ("input?q=two+plus+two", "websocket", endpoint),
        ("old", "redirect", "https://example.test/current"),
        ("search?q=one", "append_query", "stamp"),
        ("input/other?q=two+plus+two", "", ""),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
        command
            .args(["serve", "--admission", "standard_form"])
            .env_clear()
            .env("DECISION_BROWSER_PAGE_RULES", &rules);
        let mut client = Client::spawn(command, json!({"elicitation":{"form":{}}}));
        let response = client.tool(
            "browser_run",
            json!({"goal":"Read result","start_url":format!("https://example.test/{path}"),"extract":{"mode":"main"}}),
        );
        let scope = &response["result"]["structuredContent"]["pending_proposal"];
        assert_eq!(scope["kind"], "alpha", "{response}");
        let mut operations = vec!["navigate", "read"];
        if !field.is_empty() {
            assert_eq!(scope[field], permission);
            operations.push(if field == "websocket" {
                "websocket"
            } else {
                "redirect"
            });
        }
        assert_eq!(scope["operations"], json!(operations));
        present(&mut client, scope);
        let form = client.receive();
        assert_eq!(form["method"], "elicitation/create");
        let message = form["params"]["message"].as_str().unwrap();
        for extra in [endpoint, "https://example.test/current", "stamp"] {
            assert_eq!(message.contains(extra), permission == extra);
        }
        client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{"action":"decline"}}));
        assert_eq!(client.receive()["id"], 3);
        stable_terminal(&mut client, "blocked", "admission_declined");
    }
}

#[test]
fn extraction_redirect_policy_is_checked_before_approval() {
    for (destination, reason) in [
        ("delete", "consequential_action_blocked"),
        ("private-target", "privacy_blocked"),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
        command
            .args(["serve", "--admission", "standard_form"])
            .env_clear()
            .env(
                "DECISION_BROWSER_PAGE_RULES",
                format!("https://example.test/old https://example.test/{destination}"),
            );
        let mut client = Client::spawn(command, json!({"elicitation":{"form":{}}}));
        let mut request = extract_request("https://example.test/old", "main");
        request["privacy"] = json!({"blocked_literals":["private-target"]});
        let result = start_extract(&mut client, request);
        assert_eq!(result["reason"], reason, "{result}");
        assert_eq!(result["artifact_ids"], json!([]));
        assert!(!result.to_string().contains(destination));
    }
}

#[test]
fn browser_run_hands_back_standard_form_without_lowering_server_policy() {
    let mut client = extract_client("standard_form", None, None);
    let response = client.tool(
        "browser_run",
        json!({
            "goal":"Read heading","start_url":"https://example.org/","extract":{"mode":"main"}
        }),
    );
    let snapshot = &response["result"]["structuredContent"];
    assert_eq!(
        snapshot["result"]["terminal"], "awaiting_human_admission",
        "{response}"
    );
    let scope = snapshot["pending_proposal"].clone();
    assert_eq!(scope["kind"], "alpha");
    let run = snapshot["result"]["run_id"].clone();
    client
        .send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}));
    assert_eq!(
        client.tool("get_task", json!({"run_id":run}))["result"]["structuredContent"]["pending_proposal"],
        scope
    );
    present(&mut client, &scope);
    let form = client.receive();
    client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{"action":"decline"}}));
    assert_eq!(client.receive()["id"], 3);
    stable_terminal(&mut client, "blocked", "admission_declined");
    client.send(json!({"jsonrpc":"2.0","id":77,"method":"ping"}));
    assert_eq!(client.receive()["id"], 77);
    assert!(
        client.messages.try_recv().is_err(),
        "duplicate deferred response"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn browser_run_returns_final_checked_unchecked_and_failed_page_evidence() {
    let fixture = ExtractFixture::start(None);
    let mut client = extract_client("task_scope", None, None);
    for (checks, terminal, page_checks) in [
        (json!([]), "completed_unverified", "not_established"),
        (
            json!([{"kind":"text","target":"title","expected":"Example Domain"}]),
            "verified",
            "verified",
        ),
        (
            json!([{"kind":"text","target":"title","expected":"Wrong"}]),
            "verification_failed",
            "not_established",
        ),
    ] {
        client.send(json!({"jsonrpc":"2.0","id":80,"method":"tools/call","params":{"name":"browser_run","arguments":{
            "goal":"Read page heading","start_url":fixture.url("/example"),"checks":checks,"extract":{"mode":"main"},"limits":{"max_seconds":15}
        }}}));
        let response = client
            .messages
            .recv_timeout(Duration::from_secs(20))
            .unwrap();
        assert_eq!(response["id"], 80);
        let snapshot = &response["result"]["structuredContent"];
        assert!(snapshot["pending_proposal"].is_null());
        let result = &snapshot["result"];
        assert_eq!(result["terminal"], terminal, "{response}");
        assert_eq!(result["verification"]["page_checks"], page_checks);
        assert_eq!(result["verification"]["external_effect"], "unknown");
        let recovered = client.tool("get_task", json!({"run_id":result["run_id"]}));
        assert_eq!(recovered["result"]["structuredContent"], *snapshot);
        if terminal != "verification_failed" {
            let bytes = artifact_bytes(&mut client, result, "structured", 128);
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap()["title"],
                "Example Domain"
            );
        }
        client.send(json!({"jsonrpc":"2.0","id":81,"method":"ping"}));
        assert_eq!(client.receive()["id"], 81);
        assert!(client.messages.try_recv().is_err(), "duplicate completion");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn confirmed_workflow_pauses_before_navigation_and_does_not_change_later_runs() {
    let fixture = ExtractFixture::start(None);
    let mut client = extract_client("task_scope", None, None);
    for accept in [false, true] {
        let before = fixture.requests().len();
        let mut request = extract_request(&fixture.url("/example"), "main");
        request["require_confirmation"] = json!(true);
        let started = client.tool("start_task", json!({"request":request}));
        let run = started["result"]["structuredContent"]["result"]["run_id"].clone();
        let mut snapshot = started;
        let until = Instant::now() + Duration::from_secs(3);
        while snapshot["result"]["structuredContent"]["pending_proposal"].is_null() {
            assert!(Instant::now() < until, "{snapshot}");
            thread::sleep(Duration::from_millis(5));
            snapshot = client.tool("get_task", json!({"run_id":run}));
        }
        let scope = snapshot["result"]["structuredContent"]["pending_proposal"].clone();
        assert_eq!(scope["kind"], "alpha");
        assert_eq!(
            fixture.requests().len(),
            before,
            "navigation before confirmation"
        );
        present(&mut client, &scope);
        let form = client.receive();
        client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":if accept {
            json!({"action":"accept","content":{"reviewed":true}})
        } else {json!({"action":"decline"})}}));
        let admitted = client.receive();
        let result = wait_without_model_calls(&mut client, admitted);
        assert_eq!(result["run_id"], run);
        assert_eq!(
            result["terminal"],
            if accept {
                "completed_unverified"
            } else {
                "blocked"
            },
            "{result}"
        );
        if !accept {
            assert_eq!(result["reason"], "admission_declined");
            assert_eq!(fixture.requests().len(), before);
        }
    }
    let ordinary = start_extract(
        &mut client,
        extract_request(&fixture.url("/example"), "main"),
    );
    assert_eq!(ordinary["terminal"], "completed_unverified");
    assert_eq!(ordinary["admission_class"], "ordinary_task_scoped");
}
