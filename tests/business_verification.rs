//! Separate stdio acceptance for host-owned business verification. The ignored
//! Chrome test uses a loopback provider and a synthetic peer on disposable boards.
//! It does not exercise or supply human consent.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Client {
    child: Child,
    input: ChildStdin,
    messages: mpsc::Receiver<Value>,
    ordinal: u64,
}

impl Client {
    fn spawn(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                let message = serde_json::from_str(&line).unwrap();
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            messages,
            ordinal: 0,
        };
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25", "capabilities":{"elicitation":{"form":{}}},
                "clientInfo":{"name":"synthetic-business-regression","version":"1"}
            }),
        );
        assert_eq!(initialized["result"]["protocolVersion"], "2025-11-25");
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }

    fn send(&mut self, message: Value) {
        serde_json::to_writer(&mut self.input, &message).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&self) -> Value {
        self.messages.recv_timeout(Duration::from_secs(15)).unwrap()
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.ordinal += 1;
        let id = self.ordinal;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let response = self.receive();
        assert_eq!(response["id"], id, "{response}");
        assert!(response.get("error").is_none(), "{response}");
        response
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn content(response: Value) -> Value {
    assert_ne!(response["result"]["isError"], true, "{response}");
    response["result"]["structuredContent"].clone()
}

#[test]
fn business_without_observer_refuses_both_workflows_before_input() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_decision-browser"));
    command
        .args(["serve", "--admission", "task_scope"])
        .env_clear()
        .env("DECISION_BROWSER_PROVIDER", "local")
        .env(
            "DECISION_BROWSER_ENDPOINT",
            "http://127.0.0.1:9/v1/systemone",
        )
        .env("DECISION_BROWSER_MODEL", "nimble-latest")
        .env(
            "DECISION_BROWSER_CHROME",
            "/nonexistent/business-test-chrome",
        );
    let mut client = Client::spawn(command);
    let caps = content(client.tool("capabilities", json!({})));
    assert_eq!(
        caps["verification_v2"],
        json!({"version":2,"business_observer":false})
    );
    let request = json!({"goal":"Save one status once", "start_url":"http://127.0.0.1:9/",
        "mode":"isolated", "verification_goal":"business", "checks":[], "values":{},
        "limits":{"max_seconds":1}, "privacy":{}});
    for (name, args) in [
        ("start_task", json!({"request":request})),
        ("browser_run", request),
    ] {
        let response = client.tool(name, args);
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert_eq!(
            response["result"]["structuredContent"],
            json!({"error":"verification_unavailable"})
        );
    }
    let idle = client.tool("get_task", json!({}));
    assert_eq!(
        idle["result"]["structuredContent"],
        json!({"error":"unknown"})
    );
}

struct Provider {
    endpoint: String,
    decisions: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Provider {
    fn answer(mut stream: std::net::TcpStream, recorded: &Mutex<Vec<Value>>) {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                return;
            }
            Ok(_) => {}
            Err(error) => panic!("{error}"),
        }
        assert_eq!(line.split_whitespace().nth(1), Some("/v1/systemone"));
        let mut size = 0;
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                assert!(!name.eq_ignore_ascii_case("authorization"));
                if name.eq_ignore_ascii_case("content-length") {
                    size = value.trim().parse::<usize>().unwrap();
                    assert!(size <= 1024 * 1024);
                }
            }
        }
        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes).unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        let criteria = request["questions"]["action"]["criteria"]
            .as_object()
            .unwrap();
        let actionable = criteria
            .iter()
            .filter(|(_, text)| {
                let label = text.as_str().unwrap();
                label.starts_with("Select ") || label.starts_with("Click ")
            })
            .collect::<Vec<_>>();
        // The trusted host exposes only the next authorized operation.
        assert_eq!(actionable.len(), 1, "{criteria:?}");
        let key = actionable[0].0;
        recorded
            .lock()
            .unwrap()
            .push(json!({"criteria":criteria,"selected":key}));
        let probabilities = criteria
            .keys()
            .map(|candidate| {
                (
                    candidate.clone(),
                    json!(if candidate == key { 1.0 } else { 0.0 }),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let body = json!({"model":"nimble-latest", "usage":{"input_tokens":1,"output_tokens":1},
                    "answers":{"action":{"type":"choice","choice":key,"confidence":1,
                        "probabilities":probabilities}}})
        .to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    }

    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let recorded = decisions.clone();
        let worker = thread::spawn(move || {
            let mut connections: Vec<JoinHandle<()>> = Vec::new();
            while !stopped.load(Ordering::Acquire) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                // macOS can retain the listener's nonblocking flag on accept.
                // HTTP parsing below uses bounded blocking reads.
                stream.set_nonblocking(false).unwrap();
                assert!(
                    connections.len() < 64,
                    "too many local provider connections"
                );
                let recorded = recorded.clone();
                connections.push(thread::spawn(move || {
                    Self::answer(stream, &recorded);
                }));
            }
            for connection in connections {
                connection.join().unwrap()
            }
        });
        Self {
            endpoint,
            decisions,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.unwrap()
            }
        }
    }
}

struct Output(PathBuf);
impl Output {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "business-stdio-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        if thread::panicking() {
            eprintln!(
                "Failed business regression boards retained in {}",
                self.0.display()
            );
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn run(client: &mut Client, args: Value, name: &str) -> (Value, usize) {
    let mut snapshot = content(client.tool("start_task", args));
    let id = snapshot["result"]["run_id"].clone();
    assert!(id.is_string(), "{snapshot}");
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut proposals = BTreeSet::new();
    let mut count = 0;
    loop {
        assert_eq!(snapshot["result"]["run_id"], id);
        if snapshot["result"]["timings"]["total"].is_number() {
            return (snapshot["result"].clone(), count);
        }
        if let Some(scope) = snapshot["pending_proposal"].as_object() {
            assert_eq!(scope["run_id"], id);
            assert!(proposals.insert(scope["proposal_id"].as_str().unwrap().to_owned()));
            assert_eq!(scope["operation"], "click");
            let expected = if name == "S6" && count == 0 {
                "Обратный порядок"
            } else if name == "S2" {
                "Сохранить TASK-214"
            } else {
                "Сохранить TASK-103"
            };
            assert!(scope["description"].as_str().unwrap().contains(expected));
            client.ordinal += 1;
            let call = client.ordinal;
            client.send(json!({"jsonrpc":"2.0","id":call,"method":"tools/call",
                "params":{"name":"present_admission","arguments":{"run_id":id,
                    "proposal_id":scope["proposal_id"],"digest":scope["digest"]}}}));
            let form = client.receive();
            assert_eq!(form["method"], "elicitation/create", "{form}");
            assert!(
                form["params"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(scope["digest"].as_str().unwrap())
            );
            // This synthetic peer is exclusively connected to this process and
            // these disposable loopback boards. Human forms use another client.
            client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{
                "action":"accept","content":{"reviewed":true}}}));
            let presented = client.receive();
            assert_eq!(presented["id"], call, "{presented}");
            // A duplicate response cannot execute another browser input.
            client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{
                "action":"accept","content":{"reviewed":true}}}));
            count += 1;
        }
        assert!(
            Instant::now() < deadline,
            "{name} did not finish: {snapshot}"
        );
        thread::sleep(Duration::from_millis(10));
        snapshot = content(client.tool("get_task", json!({"run_id":id})));
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn chrome_eleven_boards_verify_data_history_and_single_dispatch() {
    let profile = Path::new(env!("CARGO_BIN_EXE_decision-browser"))
        .parent()
        .unwrap();
    assert!(
        Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "--offline",
                "--example",
                "business_boards"
            ])
            .args(["--target-dir", profile.parent().unwrap().to_str().unwrap()])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .unwrap()
            .success()
    );
    let output = Output::new();
    let provider = Provider::start();
    let binary = profile.join("examples/business_boards");
    assert!(binary.is_file(), "build the business_boards example first");
    let mut command = Command::new(binary);
    command
        .arg(&output.0)
        .env_clear()
        .env("DECISION_BROWSER_PROVIDER", "local")
        .env("DECISION_BROWSER_ENDPOINT", &provider.endpoint)
        .env("DECISION_BROWSER_MODEL", "nimble-latest");
    if let Some(chrome) = std::env::var_os("DECISION_BROWSER_CHROME") {
        command.env("DECISION_BROWSER_CHROME", chrome);
    }
    let mut client = Client::spawn(command);
    let caps = content(client.tool("capabilities", json!({})));
    assert_eq!(
        caps["verification_v2"],
        json!({"version":2,"business_observer":true})
    );
    let ready = read(&output.0.join("ready.json"));
    let cases = [
        "S1",
        "S2",
        "S3",
        "S4",
        "S5",
        "S6",
        "S7",
        "S3-cascade",
        "S3-ui",
        "S3-db",
        "S5-wrong",
    ];
    assert_eq!(ready.as_object().unwrap().len(), cases.len());
    let mut retained = Vec::new();
    for name in cases {
        let before_calls = provider.decisions.lock().unwrap().len();
        let (result, confirmations) = run(&mut client, ready[name].clone(), name);
        let fault = name.contains('-');
        let mask = match name {
            "S3-cascade" => [false, false, false],
            "S3-ui" => [false, true, true],
            "S3-db" => [true, false, true],
            "S5-wrong" => [true, false, false],
            _ => [true, true, true],
        };
        assert_eq!(
            result["terminal"],
            if fault {
                "verification_failed"
            } else {
                "verified"
            },
            "{name}: {result}; decisions={:?}",
            provider.decisions.lock().unwrap()
        );
        let verification = &result["verification"];
        assert_eq!(verification["version"], 2);
        assert_eq!(verification["goal"], "business");
        assert_eq!(
            result["functional"],
            if fault { "failed" } else { "verified" }
        );
        assert_eq!(
            verification["external_effect"],
            if mask[1] && mask[2] {
                "verified"
            } else {
                "failed"
            }
        );
        for (field, pass) in ["page_checks", "data", "history"].into_iter().zip(mask) {
            assert_eq!(
                verification[field],
                if pass {
                    "verified"
                } else if field == "page_checks" {
                    "not_established"
                } else {
                    "failed"
                },
                "{name}: {result}"
            );
        }
        let expected_calls = if name == "S6" { 3 } else { 2 };
        assert_eq!(
            provider.decisions.lock().unwrap().len() - before_calls,
            expected_calls,
            "{name}"
        );
        assert_eq!(confirmations, if name == "S6" { 2 } else { 1 }, "{name}");
        let server = read(&output.0.join(format!("{name}.server.json")));
        assert_eq!(server["run_id"], result["run_id"]);
        let history = server["history"].as_array().unwrap();
        assert_eq!(history.len(), 1, "{name}: {server}");
        assert_eq!(server["rows"].as_object().unwrap().len(), 6);
        let target = if name == "S2" { "TASK-214" } else { "TASK-103" };
        assert_eq!(history[0]["id"], target);
        assert_eq!(history[0]["seq"], 1);
        assert_eq!(history[0]["status"], "done");
        assert_eq!(history[0]["result"], "ok");
        let actual = if name == "S5-wrong" {
            "TASK-104"
        } else {
            target
        };
        assert_eq!(
            history[0]["operations"][0],
            json!({"id":actual,"before":"open","after":"done","source":"direct","result":"changed"})
        );
        if name == "S3-cascade" {
            assert_eq!(
                history[0]["operations"][1],
                json!({"id":"TASK-104","before":"open","after":"done","source":"cascade","result":"changed"})
            );
        }
        assert_eq!(
            history[0]["operations"].as_array().unwrap().len(),
            if name == "S3-cascade" { 2 } else { 1 }
        );
        assert!(
            history[0]["operations"]
                .as_array()
                .unwrap()
                .iter()
                .all(|op| op["result"] == "changed")
        );
        for (id, row) in server["rows"].as_object().unwrap() {
            let done = if name == "S5-wrong" {
                id == "TASK-104"
            } else {
                id == target || matches!(name, "S3-cascade" | "S3-db") && id == "TASK-104"
            };
            assert_eq!(
                row["status"],
                if done { "done" } else { "open" },
                "{name}/{id}"
            );
            assert_eq!(row["title"], "Отчёт");
        }
        retained.push(result.clone());
        let repeated = client.tool("start_task", ready[name].clone());
        assert_eq!(
            repeated["result"]["structuredContent"],
            json!({"error":"verification_unavailable"})
        );
        assert_eq!(read(&output.0.join(format!("{name}.server.json"))), server);
    }
    for result in retained {
        let stored = content(client.tool("get_task", json!({"run_id":result["run_id"]})));
        assert_eq!(stored["result"], result);
        for artifact in result["artifact_ids"].as_array().unwrap() {
            let read = content(client.tool(
                "read_artifact",
                json!({"run_id":result["run_id"],"artifact_id":artifact}),
            ));
            assert_eq!(read["media_type"], "application/json");
            let bytes = STANDARD.decode(read["content"].as_str().unwrap()).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"checks_passed":29})
            );
            let sha = Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            assert_eq!(read["sha256"], sha);
        }
    }
}
