use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::ChildStdin;
use std::sync::mpsc::{self, Receiver};

#[derive(Clone, Copy, Debug)]
pub(super) enum Fault {
    LoseFill,
    LoseSelect,
    ChangeOptions,
    DisableGroup,
    ChangeLabel,
    ChangeSubmit,
    MouseDownOptions,
    KeyDownCheckbox,
    NativeMouse,
    NativeEnter,
    PostClickGuard,
}

impl Fault {
    fn name(self) -> &'static str {
        match self {
            Self::LoseFill => "lose-fill",
            Self::LoseSelect => "lose-select",
            Self::ChangeOptions => "change-options",
            Self::DisableGroup => "disable-group",
            Self::ChangeLabel => "change-label",
            Self::ChangeSubmit => "change-submit",
            Self::MouseDownOptions => "mousedown-options",
            Self::KeyDownCheckbox => "keydown-checkbox",
            Self::NativeMouse => "native-mouse",
            Self::NativeEnter => "native-enter",
            Self::PostClickGuard => "post-click-guard",
        }
    }

    fn parse(name: &str) -> Result<Self> {
        match name {
            "lose-fill" => Ok(Self::LoseFill),
            "lose-select" => Ok(Self::LoseSelect),
            "change-options" => Ok(Self::ChangeOptions),
            "disable-group" => Ok(Self::DisableGroup),
            "change-label" => Ok(Self::ChangeLabel),
            "change-submit" => Ok(Self::ChangeSubmit),
            "mousedown-options" => Ok(Self::MouseDownOptions),
            "keydown-checkbox" => Ok(Self::KeyDownCheckbox),
            "native-mouse" => Ok(Self::NativeMouse),
            "native-enter" => Ok(Self::NativeEnter),
            "post-click-guard" => Ok(Self::PostClickGuard),
            _ => Err("unknown T15 relay fault".into()),
        }
    }

    pub(super) fn matches(self, command: &Value) -> bool {
        match self {
            Self::PostClickGuard => false,
            Self::LoseFill => command["method"] == "Input.insertText",
            Self::LoseSelect | Self::ChangeOptions | Self::DisableGroup | Self::ChangeLabel => {
                select_command(command)
            }
            Self::ChangeSubmit => {
                command["method"] == "Runtime.evaluate"
                    && command["params"]["expression"]
                        .as_str()
                        .is_some_and(|expression| {
                            expression.contains("__matrixSelectOptions")
                                && expression.contains("return false ?")
                        })
            }
            Self::MouseDownOptions | Self::NativeMouse => {
                command["method"] == "Input.dispatchMouseEvent"
                    && command["params"]["type"] == "mousePressed"
            }
            Self::KeyDownCheckbox | Self::NativeEnter => {
                command["method"] == "Input.dispatchKeyEvent"
                    && command["params"]["type"] == "keyDown"
                    && command["params"]["key"] == "Enter"
            }
        }
    }

    pub(super) fn loses_ack(self) -> bool {
        matches!(self, Self::LoseFill | Self::LoseSelect)
    }

    fn native_submission(self) -> bool {
        matches!(
            self,
            Self::MouseDownOptions | Self::KeyDownCheckbox | Self::NativeMouse | Self::NativeEnter
        )
    }

    fn enters(self) -> bool {
        matches!(self, Self::KeyDownCheckbox | Self::NativeEnter)
    }

    pub(super) fn mutation(self) -> Option<&'static str> {
        match self {
            Self::ChangeOptions => {
                Some("document.querySelector('#slot').add(new Option('12:15', 'earlier'))")
            }
            Self::DisableGroup => Some("document.querySelector('#slots').disabled=true"),
            Self::ChangeLabel => {
                Some("document.querySelector('option[value=after]').textContent='12:45'")
            }
            Self::ChangeSubmit => Some("document.querySelector('#access').checked=false"),
            Self::LoseFill
            | Self::LoseSelect
            | Self::MouseDownOptions
            | Self::KeyDownCheckbox
            | Self::NativeMouse
            | Self::NativeEnter
            | Self::PostClickGuard => None,
        }
    }
}

// This fault changes one real Chrome reply, never a request or input command.
// Waiting for the settlement poll makes the error occur after dispatch returns.
pub(super) struct PostClickGuard {
    destination: String,
    paused: Option<(Value, Value)>,
    command: Option<Value>,
    release_id: Option<u64>,
    release_acked: bool,
    settlement_seen: bool,
    guard_acked: bool,
    injected: bool,
}

impl PostClickGuard {
    pub(super) fn for_fault(fault: Option<Fault>) -> Result<Option<Self>> {
        if !matches!(fault, Some(Fault::PostClickGuard)) {
            return Ok(None);
        }
        let destination = std::env::var("T15_RELAY_PRODUCTS_URL")?;
        let url = reqwest::Url::parse(&destination)?;
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        assert_eq!(url.path(), "/products/");
        Ok(Some(Self {
            destination,
            paused: None,
            command: None,
            release_id: None,
            release_acked: false,
            settlement_seen: false,
            guard_acked: false,
            injected: false,
        }))
    }

    pub(super) fn observe_command(&mut self, command: &Value) {
        if command["method"] == "Input.dispatchMouseEvent"
            && command["params"]["type"] == "mouseReleased"
        {
            self.release_id = command["id"].as_u64();
        }
        if self.release_acked
            && command["method"] == "Runtime.evaluate"
            && command["params"]["expression"]
                == "globalThis.__matrixSettle?.poll() ?? 'document_changed'"
        {
            self.settlement_seen = true;
        }
        if command["method"] == "Fetch.continueRequest"
            && let Some((request, session)) = &self.paused
            && command["params"]["requestId"] == *request
            && command["sessionId"] == *session
        {
            assert!(self.command.is_none(), "guard command replayed");
            self.command = Some(command.clone());
        }
    }

    pub(super) fn observe_response(&mut self, response: &Value) -> Result<bool> {
        if response["method"] == "Fetch.requestPaused"
            && response["params"]["request"]["url"] == self.destination
            && response["params"]["request"]["method"] == "GET"
            && response["params"]["resourceType"] == "Document"
            && response["params"].get("responseStatusCode").is_none()
            && response["params"].get("responseHeaders").is_none()
            && response["params"].get("responseErrorReason").is_none()
        {
            assert!(self.paused.is_none(), "destination request replayed");
            self.paused = Some((
                response["params"]["requestId"].clone(),
                response["sessionId"].clone(),
            ));
        }
        if self.release_id.is_some() && response["id"].as_u64() == self.release_id {
            assert!(response.get("error").is_none(), "release rejected");
            self.release_acked = true;
        }
        if let Some(command) = &self.command
            && response["id"] == command["id"]
            && response["sessionId"] == command["sessionId"]
        {
            assert!(!self.guard_acked, "duplicate guard reply");
            assert!(response.get("error").is_none(), "real guard command failed");
            self.guard_acked = true;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn error_if_ready(&mut self, state: &RelayState) -> Result<Option<Message>> {
        if self.injected || !self.guard_acked || !self.release_acked || !self.settlement_seen {
            return Ok(None);
        }
        let command = self.command.as_ref().unwrap();
        self.injected = true;
        assert!(!state.t15_injected.swap(true, Ordering::SeqCst));
        *state.t15_network.lock().unwrap() = json!({
            "command":"Fetch.continueRequest", "cdp_code":-32602,
            "message":"Invalid InterceptionId.", "phase":"request",
            "resource":"Document", "method":"GET", "guard_acked":true,
            "release_acked":true, "settlement_seen":true, "injections":1,
        });
        persist(state)?;
        Ok(Some(Message::Text(
            json!({
                "id":command["id"], "sessionId":command["sessionId"],
                "error":{"code":-32602,"message":"Invalid InterceptionId."}
            })
            .to_string()
            .into(),
        )))
    }
}

pub(super) fn select_command(command: &Value) -> bool {
    command["method"] == "Runtime.evaluate"
        && command["params"]["expression"]
            .as_str()
            .is_some_and(|expression| {
                expression.contains("HTMLSelectElement.prototype")
                    && expression.contains(".set")
                    && expression.contains("dispatchEvent")
            })
}

pub(super) fn persist(state: &RelayState) -> Result<()> {
    if let Some(path) = &state.t15_receipt {
        fs::write(
            path,
            json!({
                "injected": state.t15_injected.load(Ordering::Acquire),
                "dropped": state.dropped.load(Ordering::Acquire),
                "commands": state.commands.lock().unwrap().clone(),
                "network": state.t15_network.lock().unwrap().clone(),
            })
            .to_string(),
        )?;
    }
    Ok(())
}

fn chrome_executable() -> Result<PathBuf> {
    std::env::var_os("DECISION_BROWSER_CHROME")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| {
            [
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/usr/bin/google-chrome",
                "/usr/bin/google-chrome-stable",
                "/usr/bin/chromium",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
        })
        .ok_or_else(|| "Chrome is unavailable".into())
}

fn relay_chrome_host() -> Result<()> {
    let arguments =
        fs::read(std::env::var_os("T15_RELAY_ARGS").ok_or("Chrome arguments missing")?)?;
    let mut arguments = arguments
        .split(|byte| *byte == 0)
        .filter(|argument| !argument.is_empty())
        .map(|argument| String::from_utf8(argument.to_vec()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let profile = arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("--user-data-dir=").map(PathBuf::from))
        .ok_or("owned Chrome profile missing")?;
    let native_profile = profile.join("c");
    fs::create_dir(&native_profile)?;
    let profile_argument = arguments
        .iter_mut()
        .find(|argument| argument.starts_with("--user-data-dir="))
        .unwrap();
    *profile_argument = format!("--user-data-dir={}", native_profile.display());
    let mut chrome =
        Command::new(std::env::var_os("T15_REAL_CHROME").ok_or("real Chrome missing")?)
            .args(arguments)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    let ready = Instant::now() + Duration::from_secs(8);
    let endpoint = loop {
        if let Ok(contents) = fs::read_to_string(native_profile.join("DevToolsActivePort")) {
            let mut lines = contents.lines();
            if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                break format!("ws://127.0.0.1:{port}{path}");
            }
        }
        if chrome.try_wait()?.is_some() || Instant::now() >= ready {
            let _ = chrome.kill();
            let _ = chrome.wait();
            return Err("native proxy Chrome did not publish its endpoint".into());
        }
        thread::sleep(Duration::from_millis(10));
    };
    let fault = Fault::parse(&std::env::var("T15_RELAY_FAULT")?)?;
    let receipt = PathBuf::from(std::env::var_os("T15_RELAY_RECEIPT").unwrap());
    let mut relay = Relay::with_t15_fault(
        endpoint,
        &profile.join("DevToolsActivePort"),
        fault,
        receipt,
    )?;
    while chrome.try_wait()?.is_none() {
        thread::sleep(Duration::from_millis(10));
    }
    let errors = relay.finish();
    persist(&relay.state)?;
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u32;
        let path = PathBuf::from("/tmp").join(format!("du{}-{nonce:x}", std::process::id()));
        fs::create_dir(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self(path))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Server {
    url: String,
    events: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    fn start(fault: Fault) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let events = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let recorded = events.clone();
        let stopped = stop.clone();
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("test HTTP accept failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let request = read_http(&mut stream);
                let Ok((method, path, body)) = request else {
                    continue;
                };
                let (content_type, body) = if path == "/events" {
                    assert_eq!(method, "POST");
                    recorded
                        .lock()
                        .unwrap()
                        .push(serde_json::from_slice(&body).unwrap());
                    ("application/json", "{}".to_owned())
                } else if path == "/v1/systemone" {
                    assert_eq!(method, "POST");
                    if matches!(fault, Fault::PostClickGuard) {
                        recorded.lock().unwrap().push(json!({"name":"model"}));
                    }
                    ("application/json", decision(&body, fault))
                } else if matches!(fault, Fault::PostClickGuard) && path == "/products/" {
                    assert_eq!(method, "GET");
                    recorded.lock().unwrap().push(json!({"name":"products"}));
                    ("text/html", "<p id=status>Products</p>".to_owned())
                } else if path == "/saved" {
                    assert_eq!(method, "POST");
                    let url = reqwest::Url::parse(&format!(
                        "http://localhost/?{}",
                        String::from_utf8_lossy(&body)
                    ))
                    .unwrap();
                    let value = url
                        .query_pairs()
                        .find(|(key, _)| key == "slot")
                        .unwrap()
                        .1
                        .into_owned();
                    recorded
                        .lock()
                        .unwrap()
                        .push(json!({"name":"native-post","value":value}));
                    ("text/html", format!("<p id=status>Saved {value}</p>"))
                } else {
                    ("text/html", page(fault))
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Ok(Self {
            url,
            events,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
    }
}

fn read_http(stream: &mut TcpStream) -> Result<(String, String, Vec<u8>)> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or("HTTP method missing")?.to_owned();
    let path = parts.next().ok_or("HTTP path missing")?.to_owned();
    let mut length = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            assert_ne!(name.to_ascii_lowercase(), "authorization");
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>()?;
                assert!(length <= 1024 * 1024);
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok((method, path, body))
}

fn decision(body: &[u8], fault: Fault) -> String {
    let request: Value = serde_json::from_slice(body).unwrap();
    let choices = request["questions"]["action"]["criteria"]
        .as_object()
        .unwrap();
    let selected = choices
        .iter()
        .find(|(_, label)| {
            label
                .as_str()
                .unwrap()
                .starts_with(if matches!(fault, Fault::PostClickGuard) {
                    "Click \"Products\""
                } else if fault.enters() {
                    "Press Enter in \"Visitor\""
                } else {
                    "Submit "
                })
        })
        .or_else(|| {
            choices
                .iter()
                .find(|(_, label)| label.as_str().unwrap().starts_with("DONE"))
        })
        .unwrap();
    let probabilities = choices
        .keys()
        .map(|key| {
            (
                key.clone(),
                json!(if key == selected.0 { 1.0 } else { 0.0 }),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    json!({
        "model":"nimble-latest", "usage":{"input_tokens":1,"output_tokens":1},
        "answers":{"action":{"type":"choice","choice":selected.0,"confidence":1,"probabilities":probabilities}}
    })
    .to_string()
}

fn page(fault: Fault) -> String {
    if matches!(fault, Fault::PostClickGuard) {
        return "<!doctype html><meta charset=utf-8><nav><a href=/products/>Products</a></nav>"
            .to_owned();
    }
    let fill = matches!(fault, Fault::LoseFill);
    let controls = if fill {
        r#"<label>Query<input id="query"></label><button>Search</button>"#
    } else {
        r#"<label>Entry slot<select id="slot" name="slot"><option value="">Choose</option>
        <option value="before">11:45</option><optgroup id="slots" label="Afternoon">
        <option value="after">12:30</option></optgroup><option value="late">13:00</option>
        </select></label><label><input id="access" type="checkbox" checked>Step-free access</label>
        <label>Visitor<input id="visitor" name="visitor" value="Ada"></label>
        <button>Save visit</button>"#
    };
    let submission = if fault.native_submission() {
        ""
    } else {
        r#"document.querySelector('#visit').addEventListener('submit',event=>{
          event.preventDefault();
          const value=select?select.value:query.value;
          record('submit',value);
          document.querySelector('#status').textContent='Saved '+value;
        });"#
    };
    let handler = match fault {
        Fault::MouseDownOptions => {
            r#"document.querySelector('button').addEventListener('mousedown',()=>{
            document.querySelector('#visit').dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}));
            select.add(new Option('12:15','earlier'));
            document.querySelector('#visit').requestSubmit(document.querySelector('button'));
            select.querySelector('option[value=earlier]').remove();
            record('mousedown-mutated','');
        },{once:true});"#
        }
        Fault::KeyDownCheckbox => {
            r#"document.querySelector('#visitor').addEventListener('keydown',event=>{
            if(event.key==='Enter'){access.checked=false;record('keydown-mutated','');}
        },{once:true});"#
        }
        _ => "",
    };
    format!(
        r#"<!doctype html><meta charset="utf-8"><form id="visit" action="/saved" method="post">{controls}</form>
        <p id="status">Pending</p><script>
        let recorded=Promise.resolve();
        const record=(name,value)=>recorded=recorded.then(()=>fetch('/events',{{method:'POST',body:JSON.stringify({{name,value}})}}));
        document.addEventListener('t15-mutated',()=>record('stale',''));
        const select=document.querySelector('#slot');
        const query=document.querySelector('#query');
        const access=document.querySelector('#access');
        if(query)query.addEventListener('input',()=>record('fill',query.value));
        if(select){{
          select.addEventListener('input',()=>record('select-input',select.value));
          select.addEventListener('change',()=>record('select-change',select.value));
          access.addEventListener('change',()=>record('checkbox',String(access.checked)));
        }}
        {submission}
        {handler}
        </script>"#
    )
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    messages: Receiver<Value>,
    next_id: u64,
}

impl Client {
    fn start(workspace: &Workspace, server: &Server, fault: Fault) -> Result<Self> {
        let args = workspace.0.join("args");
        let script = workspace.0.join("chrome");
        let host = std::env::current_exe()?;
        let quote = |value: &Path| format!("'{}'", value.to_string_lossy().replace('\'', "'\\''"));
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\0' \"$@\" > {}\nT15_RELAY_HOST=1 exec {} --ignored --exact t15_ui_settle::t15_i08_lost_fill_select_ack --nocapture\n",
                quote(&args),
                quote(&host)
            ),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
        }
        let product = std::env::var_os("T15_TEST_DECISION_BROWSER")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_decision-browser")));
        let mut child = Command::new(product)
            .args(["serve", "--admission", "task_scope"])
            .env_clear()
            .env("DECISION_BROWSER_PROVIDER", "local")
            .env(
                "DECISION_BROWSER_ENDPOINT",
                format!("{}/v1/systemone", server.url),
            )
            .env("DECISION_BROWSER_MODEL", "nimble-latest")
            .env(
                "DECISION_BROWSER_CONFIG_FILE",
                workspace.0.join("absent.json"),
            )
            .env("DECISION_BROWSER_CHROME", script)
            .env("T15_REAL_CHROME", chrome_executable()?)
            .env("T15_RELAY_ARGS", args)
            .env("T15_RELAY_FAULT", fault.name())
            .env("T15_RELAY_RECEIPT", workspace.0.join("relay.json"))
            .env(
                "T15_RELAY_PRODUCTS_URL",
                format!("{}/products/", server.url),
            )
            .env("TMPDIR", &workspace.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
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
            input: Some(input),
            messages,
            next_id: 1,
        };
        client.call(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25","capabilities":{"elicitation":{"form":{}}},
                "clientInfo":{"name":"t15-browser-boundary","version":"1"}
            }),
        )?;
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(client)
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let input = self.input.as_mut().ok_or("MCP input closed")?;
        serde_json::to_writer(&mut *input, &message)?;
        input.write_all(b"\n")?;
        input.flush()?;
        Ok(())
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let response = self.messages.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(response["id"], id, "{response}");
        assert!(response.get("error").is_none(), "{response}");
        Ok(response["result"].clone())
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let response = self.call("tools/call", json!({"name":name,"arguments":arguments}))?;
        assert_ne!(response["isError"], true, "{response}");
        Ok(response["structuredContent"].clone())
    }

    fn run(&mut self, request: Value) -> Result<Value> {
        let mut snapshot = self.tool("start_task", json!({"request":request}))?;
        let run_id = snapshot["result"]["run_id"].clone();
        assert!(run_id.as_str().is_some_and(|id| id.starts_with("run-")));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            assert_eq!(snapshot["result"]["run_id"], run_id);
            assert!(snapshot["pending_proposal"].is_null(), "{snapshot}");
            let result = &snapshot["result"];
            if !matches!(
                result["terminal"].as_str(),
                Some("queued" | "running" | "awaiting_human_admission")
            ) && result["timings"]["total"].is_number()
            {
                return Ok(result.clone());
            }
            assert!(Instant::now() < deadline, "{snapshot}");
            thread::sleep(Duration::from_millis(10));
            snapshot = self.tool("get_task", json!({"run_id":run_id}))?;
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.input.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait()? {
                assert!(status.success(), "{status}");
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("MCP process did not exit after EOF".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn request(server: &Server, fault: Fault) -> Value {
    if matches!(fault, Fault::PostClickGuard) {
        return json!({
            "goal":"Click the Products link in the main navigation.",
            "start_url":format!("{}/",server.url), "mode":"isolated", "values":{},
            "privacy":{"send_images":false},
            "checks":[{"kind":"route","expected":format!("{}/products/",server.url)}],
            "limits":{"max_seconds":20,"max_steps":3,"max_provider_calls":3}
        });
    }
    let fill = matches!(fault, Fault::LoseFill);
    json!({
        "goal":if fill {"Search for needle"} else {"Choose the earliest slot after noon with Step-free access."},
        "start_url":format!("{}/",server.url), "mode":"isolated",
        "values":if fill {json!({"Query":"needle"})} else {json!({})},
        "privacy":{"send_images":false},
        "checks":[{"kind":"text","target":"#status","expected":
            if matches!(fault, Fault::ChangeOptions) {"Saved earlier"}
            else if matches!(fault, Fault::DisableGroup) {"Saved late"}
            else if fill {"Saved needle"} else {"Saved after"}}],
        "limits":{"max_seconds":20,"max_steps":12,"max_provider_calls":12}
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn products_post_click_guard_error_never_replays_navigation() -> Result<()> {
    let (result, events, receipt) = execute_case(Fault::PostClickGuard)?;
    assert_eq!(result["terminal"], "outcome_unknown", "{result}");
    assert_eq!(result["reason"], "action_outcome_unknown");
    assert_eq!(result["usage"]["steps"], 1);
    assert_eq!(result["usage"]["calls"], 1);
    assert_eq!(result["usage"]["stored_bytes"], 0);
    assert_eq!(result["recovery"]["run_id"], result["run_id"]);
    assert_eq!(result["recovery"]["dispatch"], "completed");
    assert_eq!(result["recovery"]["reconciliation"], "unsupported");
    assert_eq!(result["recovery"]["continuation_available"], false);
    let proof = &result["recovery"]["proof"];
    assert_eq!(proof["version"], 1);
    assert_eq!(proof["operation"], "click");
    assert_eq!(proof["input_phase"], "completed");
    assert_eq!(proof["input_completion"], "acknowledged");
    assert_eq!(proof["released_controls"], "acknowledged");
    assert_eq!(proof["origin_guard"], "failed");
    assert_eq!(proof["cdp"], "unknown");
    assert_eq!(proof["effect_correlation"], "unknown");
    assert_eq!(proof["route_basis"], "none");
    assert_eq!(proof["failure_stage"], "action_settlement");
    assert_eq!(proof["failure_code"], "network_guard_failed");
    assert!(result["artifact_ids"].as_array().unwrap().is_empty());
    assert_eq!(json!(events), json!([{"name":"model"},{"name":"products"}]));
    assert_eq!(receipt["dropped"], 0);
    assert_eq!(
        receipt["network"],
        json!({
            "command":"Fetch.continueRequest", "cdp_code":-32602,
            "message":"Invalid InterceptionId.", "phase":"request",
            "resource":"Document", "method":"GET", "guard_acked":true,
            "release_acked":true, "settlement_seen":true, "injections":1,
        })
    );
    let commands = receipt["commands"].as_array().unwrap();
    for input in ["mouse_move", "mouse_press", "mouse_release"] {
        assert_eq!(
            commands.iter().filter(|value| *value == input).count(),
            1,
            "{receipt}"
        );
    }
    assert_eq!(commands.len(), 3, "{receipt}");
    let evidence = result["evidence"].as_array().unwrap();
    for expected in [
        "browser:stage=action_settlement code=network_guard_failed",
        "browser:network_guard command=Fetch.continueRequest code=invalid_interception_id",
        "browser:network_guard_request command=Fetch.continueRequest code=invalid_interception_id phase=request resource=document method=GET decision=allow redirected=false network_cancellation_observed=false",
    ] {
        assert!(
            evidence.iter().any(|value| value == expected),
            "missing {expected}: {result}"
        );
    }
    Ok(())
}

fn execute_case(fault: Fault) -> Result<(Value, Vec<Value>, Value)> {
    let workspace = Workspace::new()?;
    let server = Server::start(fault)?;
    let mut client = Client::start(&workspace, &server, fault)?;
    let result = client.run(request(&server, fault))?;
    client.finish()?;
    let receipt: Value = serde_json::from_slice(&fs::read(workspace.0.join("relay.json"))?)?;
    let events = server.events.lock().unwrap().clone();
    eprintln!(
        "T15 relay result {}",
        json!({"fault":fault.name(),"result":result,"events":events,"receipt":receipt})
    );
    assert_eq!(receipt["injected"], true, "{receipt}");
    Ok((result, events, receipt))
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i08_lost_fill_select_ack() -> Result<()> {
    if std::env::var_os("T15_RELAY_HOST").is_some() {
        return relay_chrome_host();
    }
    for fault in [Fault::LoseFill, Fault::LoseSelect] {
        let (result, events, receipt) = execute_case(fault)?;
        assert_eq!(result["terminal"], "outcome_unknown", "{result}");
        assert_eq!(result["reason"], "action_outcome_unknown");
        assert_eq!(result["recovery"]["dispatch"], "may_have_been_dispatched");
        assert_eq!(receipt["dropped"], 1);
        assert!(result["artifact_ids"].as_array().unwrap().is_empty());
        let commands = receipt["commands"].as_array().unwrap();
        let name = if matches!(fault, Fault::LoseFill) {
            "insert_text"
        } else {
            "select"
        };
        assert_eq!(
            commands.iter().filter(|command| *command == name).count(),
            1
        );
        assert!(!events.iter().any(|event| event["name"] == "submit"));
        let expected = if matches!(fault, Fault::LoseFill) {
            json!([{"name":"fill","value":"needle"}])
        } else {
            json!([{"name":"select-input","value":"after"},{"name":"select-change","value":"after"}])
        };
        assert_eq!(json!(events), expected);
    }
    Ok(())
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i12_mutated_options() -> Result<()> {
    for (fault, expected) in [
        (Fault::ChangeOptions, "earlier"),
        (Fault::DisableGroup, "late"),
        (Fault::ChangeLabel, "after"),
    ] {
        let (result, events, receipt) = execute_case(fault)?;
        assert_eq!(result["terminal"], "verified", "{result}");
        assert_eq!(receipt["dropped"], 0);
        assert_eq!(
            json!(events),
            json!([
                {"name":"stale","value":""},
                {"name":"select-input","value":expected},
                {"name":"select-change","value":expected},
                {"name":"submit","value":expected}
            ])
        );
        assert!(
            result["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item == "recovery:observe_and_repropose")
        );
        assert_eq!(result["recovery"]["dispatch"], "not_dispatched");
        assert_eq!(result["usage"]["steps"], 2);
    }
    Ok(())
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i13_stale_submit() -> Result<()> {
    let (result, events, receipt) = execute_case(Fault::ChangeSubmit)?;
    assert_eq!(result["terminal"], "verified", "{result}");
    assert_eq!(receipt["dropped"], 0);
    assert_eq!(
        json!(events),
        json!([
            {"name":"select-input","value":"after"},
            {"name":"select-change","value":"after"},
            {"name":"stale","value":""},
            {"name":"checkbox","value":"true"},
            {"name":"submit","value":"after"}
        ])
    );
    assert!(
        result["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "recovery:observe_and_repropose")
    );
    for (fault, final_input) in [
        (Fault::MouseDownOptions, "mouse_release"),
        (Fault::KeyDownCheckbox, "key_up"),
    ] {
        let (result, events, receipt) = execute_case(fault)?;
        assert_eq!(result["terminal"], "outcome_unknown", "{result}");
        assert_eq!(result["reason"], "action_outcome_unknown");
        assert_eq!(result["recovery"]["dispatch"], "may_have_been_dispatched");
        assert_eq!(receipt["dropped"], 0);
        let proof = &result["recovery"]["proof"];
        assert_eq!(proof["input_completion"], "unknown");
        assert_eq!(proof["released_controls"], "acknowledged");
        assert_eq!(proof["effect_correlation"], "unknown");
        assert!(result["artifact_ids"].as_array().unwrap().is_empty());
        assert!(!events.iter().any(|event| event["name"] == "native-post"));
        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(
            receipt["commands"].as_array().unwrap().last(),
            Some(&json!(final_input))
        );
        let evidence = result["evidence"].as_array().unwrap();
        assert!(
            !evidence
                .iter()
                .any(|item| item == "recovery:observe_and_repropose")
        );
    }
    for fault in [Fault::NativeMouse, Fault::NativeEnter] {
        let (result, events, receipt) = execute_case(fault)?;
        assert_eq!(result["terminal"], "verified", "{result}");
        assert_eq!(receipt["dropped"], 0);
        assert_eq!(
            json!(events),
            json!([
                {"name":"select-input","value":"after"},
                {"name":"select-change","value":"after"},
                {"name":"native-post","value":"after"}
            ])
        );
    }
    Ok(())
}
