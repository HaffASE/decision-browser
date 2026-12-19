use decision_browser_rust_cdp::{matrix_fixtures, provider::Provider, task_runner};
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

#[path = "t15_ui_settle/mod.rs"]
mod t15_ui_settle;

struct Chrome {
    child: Child,
    profile: PathBuf,
}

impl Chrome {
    fn start() -> Result<Self> {
        let profile = std::env::temp_dir().join(format!(
            "decision-browser-lost-input-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&profile)?;
        let executable = std::env::var_os("DECISION_BROWSER_CHROME")
            .map(PathBuf::from)
            .or_else(|| {
                [
                    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                    "/usr/bin/google-chrome",
                    "/usr/bin/google-chrome-stable",
                    "/usr/bin/chromium",
                ]
                .iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
            })
            .ok_or("Chrome is unavailable")?;
        let mut command = Command::new(executable);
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
        command.arg(format!("--user-data-dir={}", profile.display()));
        command
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command.spawn()?;
        Ok(Self { child, profile })
    }

    fn endpoint(&mut self) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(text) = fs::read_to_string(self.profile.join("DevToolsActivePort")) {
                let mut lines = text.lines();
                if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                    return Ok(format!("ws://127.0.0.1:{port}{path}"));
                }
            }
            if self.child.try_wait()?.is_some() || Instant::now() >= deadline {
                return Err("Chrome failed to publish its CDP endpoint".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // The child was started in its own process group above.
            unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.profile);
    }
}

fn connect(endpoint: &str) -> Result<WebSocket<TcpStream>> {
    let url = reqwest::Url::parse(endpoint)?;
    let stream = TcpStream::connect(("127.0.0.1", url.port().ok_or("CDP port missing")?))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (socket, _) = tungstenite::client(endpoint, stream)?;
    Ok(socket)
}

fn inventory(endpoint: &str) -> Result<Vec<String>> {
    let mut socket = connect(endpoint)?;
    socket.send(Message::Text(
        json!({"id":1,"method":"Target.getTargets"})
            .to_string()
            .into(),
    ))?;
    loop {
        let Message::Text(text) = socket.read()? else {
            continue;
        };
        let response: Value = serde_json::from_str(&text)?;
        if response["id"] != 1 {
            continue;
        }
        let mut ids = response["result"]["targetInfos"]
            .as_array()
            .ok_or("target inventory missing")?
            .iter()
            .filter(|target| target["type"] == "page")
            .map(|target| target["targetId"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        ids.sort();
        return Ok(ids);
    }
}

#[derive(Default)]
struct RelayState {
    stop: AtomicBool,
    pressed: AtomicUsize,
    released: AtomicUsize,
    dropped: AtomicUsize,
    commands: Mutex<Vec<String>>,
    interruption: Option<Interruption>,
    interruption_started: AtomicBool,
    t15_fault: Option<t15_ui_settle::Fault>,
    t15_receipt: Option<PathBuf>,
    t15_injected: AtomicBool,
    t15_network: Mutex<Value>,
}

struct Interruption {
    boundary: &'static str,
    signal: PathBuf,
}

fn input_command(command: &Value) -> Option<&'static str> {
    match command["method"].as_str()? {
        "DOM.focus" => Some("focus"),
        "Input.insertText" => Some("insert_text"),
        "Input.dispatchMouseEvent" => match command["params"]["type"].as_str()? {
            "mouseMoved" => Some("mouse_move"),
            "mousePressed" => Some("mouse_press"),
            "mouseReleased" => Some("mouse_release"),
            _ => None,
        },
        "Input.dispatchKeyEvent" => match command["params"]["type"].as_str()? {
            "keyDown" => Some("key_down"),
            "keyUp" => Some("key_up"),
            _ => None,
        },
        _ => None,
    }
}

struct Relay {
    state: Arc<RelayState>,
    worker: Option<JoinHandle<Vec<String>>>,
}

impl Relay {
    fn start(endpoint: String, port_file: &Path) -> Result<Self> {
        Self::with_interruption(endpoint, port_file, None)
    }

    fn with_interruption(
        endpoint: String,
        port_file: &Path,
        interruption: Option<Interruption>,
    ) -> Result<Self> {
        Self::configured(endpoint, port_file, interruption, None, None)
    }

    fn with_t15_fault(
        endpoint: String,
        port_file: &Path,
        fault: t15_ui_settle::Fault,
        receipt: PathBuf,
    ) -> Result<Self> {
        Self::configured(endpoint, port_file, None, Some(fault), Some(receipt))
    }

    fn configured(
        endpoint: String,
        port_file: &Path,
        interruption: Option<Interruption>,
        t15_fault: Option<t15_ui_settle::Fault>,
        t15_receipt: Option<PathBuf>,
    ) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        write!(
            options.open(port_file)?,
            "{}\n/devtools/browser/lost-input\n",
            listener.local_addr()?.port()
        )?;
        let state = Arc::new(RelayState {
            interruption,
            t15_fault,
            t15_receipt,
            ..RelayState::default()
        });
        let shared = state.clone();
        let worker = thread::spawn(move || {
            let mut clients = Vec::new();
            let mut errors = Vec::new();
            while !shared.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = shared.clone();
                        let upstream = endpoint.clone();
                        clients.push(thread::spawn(move || {
                            relay_client(stream, &upstream, &state)
                        }));
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => {
                        errors.push(format!("accept: {error}"));
                        break;
                    }
                }
            }
            for (index, client) in clients.into_iter().enumerate() {
                match client.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => errors.push(format!("connection {index}: {error}")),
                    Err(_) => errors.push(format!("connection {index}: worker panicked")),
                }
            }
            errors
        });
        Ok(Self {
            state,
            worker: Some(worker),
        })
    }

    fn finish(&mut self) -> Vec<String> {
        self.state.stop.store(true, Ordering::Release);
        self.worker
            .take()
            .map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|_| vec!["relay worker panicked".to_owned()])
            })
            .unwrap_or_default()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.finish();
    }
}

fn pending(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut))
}

fn disconnected(error: &tungstenite::Error) -> bool {
    matches!(
        error,
        tungstenite::Error::ConnectionClosed
            | tungstenite::Error::AlreadyClosed
            | tungstenite::Error::Protocol(
                tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
            )
    ) || matches!(error, tungstenite::Error::Io(error) if error.kind() == io::ErrorKind::ConnectionReset)
}

fn send(socket: &mut WebSocket<TcpStream>, message: Message) -> Result<()> {
    // Tungstenite retains the frame when the nonblocking write would block.
    // Continue flushing it below instead of sending the message a second time.
    match socket.send(message) {
        Ok(()) => Ok(()),
        Err(error) if pending(&error) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn flush(socket: &mut WebSocket<TcpStream>) -> Result<()> {
    match socket.flush() {
        Ok(()) => Ok(()),
        Err(error) if pending(&error) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn relay_client(stream: TcpStream, endpoint: &str, state: &RelayState) -> Result<()> {
    // Accepted sockets can inherit the listener's nonblocking mode on macOS.
    // Complete split upgrade requests under a bounded blocking handshake first.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut client = tungstenite::accept(stream)?;
    let mut upstream = connect(endpoint)?;
    client.get_ref().set_nonblocking(true)?;
    upstream.get_ref().set_nonblocking(true)?;
    let mut lost_id = None;
    let mut interruption_id = None;
    let mut network_fault = t15_ui_settle::PostClickGuard::for_fault(state.t15_fault)?;
    while !state.stop.load(Ordering::Acquire) {
        match client.read() {
            Ok(Message::Text(text)) => {
                let mut command: Value = serde_json::from_str(&text)?;
                if let Some(fault) = &mut network_fault {
                    fault.observe_command(&command);
                }
                if let Some(input) = input_command(&command) {
                    state.commands.lock().unwrap().push(input.to_owned());
                }
                if t15_ui_settle::select_command(&command) {
                    state.commands.lock().unwrap().push("select".to_owned());
                }
                if let Some(fault) = state.t15_fault {
                    if fault.matches(&command) && !state.t15_injected.swap(true, Ordering::SeqCst) {
                        if let Some(mutation) = fault.mutation() {
                            let expression = command["params"]["expression"].as_str().unwrap();
                            command["params"]["expression"] = json!(format!(
                                "(() => {{ {mutation}; document.dispatchEvent(new Event('t15-mutated')); return ({expression}); }})()"
                            ));
                        } else if fault.loses_ack() {
                            lost_id = command["id"].as_u64();
                        }
                    }
                    t15_ui_settle::persist(state)?;
                }
                if let Some(interruption) = &state.interruption {
                    let matches = input_command(&command) == Some(interruption.boundary)
                        || interruption.boundary == "settlement"
                            && command["method"] == "Runtime.evaluate"
                            && command["params"]["expression"]
                                == "globalThis.__matrixSettle?.poll() ?? 'document_changed'";
                    if matches && !state.interruption_started.swap(true, Ordering::SeqCst) {
                        interruption_id = command["id"].as_u64();
                    }
                }
                if command["method"] == "Input.dispatchMouseEvent" {
                    if command["params"]["type"] == "mousePressed" {
                        state.pressed.fetch_add(1, Ordering::SeqCst);
                    } else if command["params"]["type"] == "mouseReleased" {
                        state.released.fetch_add(1, Ordering::SeqCst);
                        if state.interruption.is_none() && state.t15_fault.is_none() {
                            lost_id = command["id"].as_u64();
                        }
                    }
                }
                send(&mut upstream, Message::Text(command.to_string().into()))?;
                if let Some(fault) = &mut network_fault
                    && let Some(error) = fault.error_if_ready(state)?
                {
                    send(&mut client, error)?;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(error) if pending(&error) => {}
            Err(error) if disconnected(&error) => break,
            Err(error) => return Err(format!("read client: {error}").into()),
        }
        match upstream.read() {
            Ok(Message::Text(text)) => {
                let response: Value = serde_json::from_str(&text)?;
                if let Some(fault) = &mut network_fault
                    && fault.observe_response(&response)?
                {
                    // Chrome accepted the real request. Only its reply is held
                    // until the product has finished dispatching the click.
                } else if interruption_id.is_some() && response["id"].as_u64() == interruption_id {
                    let interruption = state.interruption.as_ref().unwrap();
                    if interruption.boundary != "settlement" && response.get("error").is_some() {
                        return Err("Chrome rejected the selected input command".into());
                    }
                    fs::write(&interruption.signal, b"acknowledged")?;
                    state.dropped.fetch_add(1, Ordering::SeqCst);
                    interruption_id = None;
                } else if lost_id.is_some() && response["id"].as_u64() == lost_id {
                    if response.get("error").is_some() {
                        return Err("Chrome rejected the release command before reply loss".into());
                    }
                    state.dropped.fetch_add(1, Ordering::SeqCst);
                    lost_id = None;
                    t15_ui_settle::persist(state)?;
                } else {
                    send(&mut client, Message::Text(text))?;
                }
                if let Some(fault) = &mut network_fault
                    && let Some(error) = fault.error_if_ready(state)?
                {
                    send(&mut client, error)?;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(error) if pending(&error) => {}
            Err(error) if disconnected(&error) => break,
            Err(error) => return Err(format!("read Chrome: {error}").into()),
        }
        flush(&mut upstream)?;
        flush(&mut client)?;
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

struct Admit;

impl task_runner::RunControl for Admit {
    fn cancelled(&self) -> bool {
        false
    }
    fn approve(&self, _: Value) -> std::result::Result<(), &'static str> {
        Ok(())
    }
}

struct InterruptControl {
    signal: PathBuf,
    boundary: String,
    expiry: bool,
    deadline: Instant,
    approved_actions: AtomicUsize,
}

impl task_runner::RunControl for InterruptControl {
    fn cancelled(&self) -> bool {
        if !self.signal.is_file() {
            return false;
        }
        if self.expiry {
            thread::sleep(
                self.deadline
                    .saturating_duration_since(Instant::now())
                    .saturating_add(Duration::from_millis(50)),
            );
            false
        } else {
            true
        }
    }

    fn approve(&self, proposal: Value) -> std::result::Result<(), &'static str> {
        if proposal["kind"] == "beta" {
            self.approved_actions.fetch_add(1, Ordering::SeqCst);
            if self.boundary == "before_input" {
                fs::write(&self.signal, b"before input").map_err(|_| "failed")?;
            }
        }
        Ok(())
    }
}

#[test]
fn relay_accepts_fragmented_upgrade_on_an_inherited_nonblocking_socket() -> Result<()> {
    use std::io::{Read, Write};

    let downstream = TcpListener::bind("127.0.0.1:0")?;
    let upstream = TcpListener::bind("127.0.0.1:0")?;
    let endpoint = format!("ws://{}/devtools/browser/probe", upstream.local_addr()?);
    let fake_chrome = thread::spawn(move || -> Result<()> {
        let (stream, _) = upstream.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let _socket = tungstenite::accept(stream)?;
        Ok(())
    });
    let state = Arc::new(RelayState::default());
    let shared = state.clone();
    let address = downstream.local_addr()?;
    let relay = thread::spawn(move || -> Result<()> {
        let (stream, _) = downstream.accept()?;
        stream.set_nonblocking(true)?;
        relay_client(stream, &endpoint, &shared)
    });
    let mut client = TcpStream::connect(address)?;
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    client.write_all(b"GET /devtools/browser/probe HTTP/1.1\r\n")?;
    thread::sleep(Duration::from_millis(30));
    client.write_all(b"Host: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n")?;
    let mut reply = Vec::new();
    while !reply.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let mut buffer = [0; 512];
        let size = client.read(&mut buffer)?;
        assert!(size > 0 && reply.len() < 4096);
        reply.extend_from_slice(&buffer[..size]);
    }
    assert!(reply.starts_with(b"HTTP/1.1 101"));
    state.stop.store(true, Ordering::Release);
    drop(client);
    relay.join().expect("relay worker panicked")?;
    fake_chrome.join().expect("fake Chrome worker panicked")?;
    Ok(())
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn lost_native_release_reply_never_replays_the_action() -> Result<()> {
    if let Ok(url) = std::env::var("DECISION_BROWSER_LOSS_TEST_URL") {
        let request = json!({
            "goal":"Click Increase three times", "start_url":url,
            "mode":"existing_chrome", "values":{}, "privacy":{"send_images":false},
            "checks":[{"kind":"text","target":"#status","expected":"Count: 3"}],
            "limits":{"max_seconds":12,"max_steps":3,"max_provider_calls":3}
        });
        let result = task_runner::execute(&request, Provider::Fixture, &Admit);
        let diagnostic = json!({"terminal":result.terminal,"reason":result.reason,"usage":result.usage,"evidence":result.evidence});
        eprintln!("Lost release worker result: {diagnostic}");
        assert_eq!(result.terminal, "outcome_unknown", "{diagnostic}");
        assert_eq!(result.reason.as_deref(), Some("action_outcome_unknown"));
        assert!(result.artifacts.is_empty());
        let recovery = result
            .recovery
            .expect("lost release must expose recovery evidence");
        assert_eq!(
            recovery.dispatch,
            task_runner::RecoveryDispatch::MayHaveBeenDispatched
        );
        assert_eq!(
            recovery.reconciliation,
            task_runner::RecoveryReconciliation::Unsupported
        );
        assert!(!recovery.continuation_available);
        let proof = recovery.to_value()["proof"].clone();
        assert_eq!(proof["operation"], "submit");
        assert_eq!(proof["input_phase"], "before_mouse_release");
        assert_eq!(proof["input_completion"], "unknown");
        assert_eq!(proof["released_controls"], "unknown");
        assert_eq!(proof["cdp"], "unknown");
        assert_ne!(proof["origin_guard"], "verified_at_reconciliation");
        assert_eq!(proof["effect_correlation"], "unknown");
        assert_eq!(proof["failure_code"], "mouse_release_ack_timeout");
        assert!(
            result
                .evidence
                .iter()
                .any(|item| item == "browser:input_may_have_been_dispatched")
        );
        assert!(
            result.evidence.iter().any(|item| {
                item == "browser:stage=action_dispatch code=mouse_release_ack_timeout"
            }),
            "{diagnostic}"
        );
        return Ok(());
    }
    let fixture = matrix_fixtures::start("counter")?;
    let mut chrome = Chrome::start()?;
    let endpoint = chrome.endpoint()?;
    let before = inventory(&endpoint)?;
    let port_file = chrome.profile.join("RelayDevToolsActivePort");
    let mut relay = Relay::start(endpoint.clone(), &port_file)?;
    let mut worker = Command::new(std::env::current_exe()?)
        .args([
            "--ignored",
            "--exact",
            "lost_native_release_reply_never_replays_the_action",
            "--nocapture",
        ])
        .env(
            "DECISION_BROWSER_LOSS_TEST_URL",
            format!("{}?control=native", fixture.url),
        )
        .env("DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT", &port_file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while worker.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            worker.kill()?;
            let _ = worker.wait();
            return Err("lost-reply test worker exceeded its deadline".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    let output = worker.wait_with_output()?;
    let relay_errors = relay.finish();
    let diagnostic = json!({
        "pressed":relay.state.pressed.load(Ordering::SeqCst),
        "released":relay.state.released.load(Ordering::SeqCst),
        "dropped":relay.state.dropped.load(Ordering::SeqCst),
        "relay_errors":relay_errors,
        "oracle_count":fixture.oracle()?["counter"]
    });
    assert!(
        output.status.success(),
        "worker failed: {diagnostic}\n{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(relay_errors.is_empty(), "{diagnostic}");
    assert_eq!(relay.state.pressed.load(Ordering::SeqCst), 1);
    assert_eq!(relay.state.released.load(Ordering::SeqCst), 1);
    assert_eq!(relay.state.dropped.load(Ordering::SeqCst), 1);
    let oracle = fixture.oracle()?;
    assert_eq!(oracle["counter"], 1);
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 1);
    assert_eq!(oracle["observed"][0]["name"], "increment");
    assert_eq!(
        inventory(&endpoint)?,
        before,
        "task cleanup must preserve existing targets"
    );
    assert!(chrome.child.try_wait()?.is_none());
    Ok(())
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn cancel_and_expiry_stop_the_original_input_without_followup_or_replay() -> Result<()> {
    if let Ok(request) = std::env::var("DECISION_BROWSER_INTERRUPTION_REQUEST") {
        let request: Value = serde_json::from_str(&request)?;
        let boundary = std::env::var("DECISION_BROWSER_INTERRUPTION_BOUNDARY")?;
        let control = InterruptControl {
            signal: PathBuf::from(
                std::env::var_os("DECISION_BROWSER_INTERRUPTION_SIGNAL").unwrap(),
            ),
            boundary: boundary.clone(),
            expiry: std::env::var("DECISION_BROWSER_INTERRUPTION_MODE")? == "expiry",
            deadline: Instant::now()
                + Duration::from_secs_f64(request["limits"]["max_seconds"].as_f64().unwrap()),
            approved_actions: AtomicUsize::new(0),
        };
        let result = task_runner::execute(&request, Provider::Fixture, &control);
        let diagnostic = json!({"boundary":boundary,"expiry":control.expiry,
            "terminal":result.terminal,"reason":result.reason,"usage":result.usage,
            "evidence":result.evidence});
        eprintln!("Interrupted input result: {diagnostic}");
        assert_eq!(control.approved_actions.load(Ordering::SeqCst), 1);
        assert!(result.artifacts.is_empty());
        if boundary == "before_input" {
            assert_eq!(result.usage["steps"], 0, "{diagnostic}");
            assert_eq!(
                result.terminal,
                if control.expiry {
                    "limit_exceeded"
                } else {
                    "cancelled"
                },
                "{diagnostic}"
            );
            assert_eq!(
                result.reason.as_deref(),
                Some(if control.expiry {
                    "budget_limit"
                } else {
                    "cancelled"
                }),
                "{diagnostic}"
            );
        } else {
            assert_eq!(result.usage["steps"], 1, "{diagnostic}");
            assert_eq!(result.terminal, "outcome_unknown", "{diagnostic}");
            assert_eq!(result.reason.as_deref(), Some("action_outcome_unknown"));
            assert!(
                result
                    .evidence
                    .iter()
                    .any(|item| { item == "browser:input_may_have_been_dispatched" }),
                "{diagnostic}"
            );
            let phase = if boundary == "settlement" {
                "completed".to_owned()
            } else {
                format!("before_{boundary}")
            };
            assert!(
                result
                    .evidence
                    .contains(&format!("browser:input_phase={phase}")),
                "{diagnostic}"
            );
        }
        return Ok(());
    }

    for boundary in [
        "before_input",
        "focus",
        "mouse_move",
        "mouse_press",
        "mouse_release",
        "key_down",
        "key_up",
        "insert_text",
        "settlement",
    ] {
        for mode in ["cancel", "expiry"] {
            let text_input = matches!(boundary, "focus" | "key_down" | "key_up" | "insert_text");
            let fixture =
                matrix_fixtures::start_product(if text_input { "search" } else { "counter" })?;
            let mut chrome = Chrome::start()?;
            let endpoint = chrome.endpoint()?;
            let before = inventory(&endpoint)?;
            let port_file = chrome.profile.join("RelayDevToolsActivePort");
            let signal = chrome.profile.join("input-interruption");
            let mut relay = Relay::with_interruption(
                endpoint.clone(),
                &port_file,
                Some(Interruption {
                    boundary,
                    signal: signal.clone(),
                }),
            )?;
            let request = json!({
                "goal":fixture.goal,"start_url":fixture.url,"mode":"existing_chrome",
                "values":fixture.values,"privacy":{"send_images":false},
                "checks":[{"kind":"text","target":"#status","expected":
                    if text_input { "Results for orbital mechanics" } else { "Count: 3" }}],
                "limits":{"max_seconds":3.0,"max_steps":3,"max_provider_calls":3}
            });
            let mut worker = Command::new(std::env::current_exe()?)
                .args([
                    "--ignored",
                    "--exact",
                    "cancel_and_expiry_stop_the_original_input_without_followup_or_replay",
                    "--nocapture",
                ])
                .env("DECISION_BROWSER_INTERRUPTION_REQUEST", request.to_string())
                .env("DECISION_BROWSER_INTERRUPTION_BOUNDARY", boundary)
                .env("DECISION_BROWSER_INTERRUPTION_MODE", mode)
                .env("DECISION_BROWSER_INTERRUPTION_SIGNAL", &signal)
                .env("DECISION_BROWSER_DEVTOOLS_ACTIVE_PORT", &port_file)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let deadline = Instant::now() + Duration::from_secs(12);
            while worker.try_wait()?.is_none() {
                if Instant::now() >= deadline {
                    worker.kill()?;
                    let _ = worker.wait();
                    return Err(format!("{boundary}/{mode} worker exceeded its deadline").into());
                }
                thread::sleep(Duration::from_millis(10));
            }
            let output = worker.wait_with_output()?;
            let relay_errors = relay.finish();
            let trace = relay.state.commands.lock().unwrap().clone();
            let oracle = fixture.oracle()?;
            let diagnostic = json!({"boundary":boundary,"mode":mode,"trace":trace,
                "dropped":relay.state.dropped.load(Ordering::SeqCst),"oracle":oracle,
                "relay_errors":relay_errors});
            eprintln!("Interrupted input trace: {diagnostic}");
            assert!(
                output.status.success(),
                "{diagnostic}\n{} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(relay_errors.is_empty(), "{diagnostic}");
            let expected: &[&str] = match boundary {
                "before_input" => &[],
                "focus" => &["focus"],
                "key_down" => &["focus", "key_down"],
                "key_up" => &["focus", "key_down", "key_up"],
                "insert_text" => &["focus", "key_down", "key_up", "insert_text"],
                "mouse_move" => &["mouse_move"],
                "mouse_press" => &["mouse_move", "mouse_press"],
                "mouse_release" | "settlement" => &["mouse_move", "mouse_press", "mouse_release"],
                _ => unreachable!(),
            };
            assert_eq!(trace, expected, "{diagnostic}");
            assert_eq!(
                relay.state.dropped.load(Ordering::SeqCst),
                usize::from(boundary != "before_input")
            );
            assert!(signal.is_file(), "{diagnostic}");
            let events = oracle["observed"].as_array().unwrap();
            if matches!(boundary, "mouse_release" | "settlement") {
                assert!(events.len() <= 1, "{diagnostic}");
                assert_eq!(oracle["counter"].as_u64(), Some(events.len() as u64));
                assert!(events.iter().all(|event| event["name"] == "increment"));
            } else {
                assert!(events.is_empty(), "{diagnostic}");
            }
            assert_eq!(inventory(&endpoint)?, before, "{diagnostic}");
            assert!(chrome.child.try_wait()?.is_none(), "{diagnostic}");
        }
    }
    Ok(())
}
