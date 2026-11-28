use decision_browser_rust_cdp::{matrix_fixtures, provider::Provider, task_runner};
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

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
}

struct Relay {
    state: Arc<RelayState>,
    worker: Option<JoinHandle<()>>,
}

impl Relay {
    fn start(endpoint: String, port_file: &Path) -> Result<Self> {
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
        let state = Arc::new(RelayState::default());
        let shared = state.clone();
        let worker = thread::spawn(move || {
            let mut clients = Vec::new();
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
                    Err(_) => break,
                }
            }
            for client in clients {
                let _ = client.join();
            }
        });
        Ok(Self {
            state,
            worker: Some(worker),
        })
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn pending(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut))
}

fn relay_client(stream: TcpStream, endpoint: &str, state: &RelayState) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut client = tungstenite::accept(stream)?;
    let mut upstream = connect(endpoint)?;
    client.get_ref().set_nonblocking(true)?;
    upstream.get_ref().set_nonblocking(true)?;
    let mut lost_id = None;
    while !state.stop.load(Ordering::Acquire) {
        match client.read() {
            Ok(Message::Text(text)) => {
                let command: Value = serde_json::from_str(&text)?;
                if command["method"] == "Input.dispatchMouseEvent" {
                    if command["params"]["type"] == "mousePressed" {
                        state.pressed.fetch_add(1, Ordering::SeqCst);
                    } else if command["params"]["type"] == "mouseReleased" {
                        state.released.fetch_add(1, Ordering::SeqCst);
                        lost_id = command["id"].as_u64();
                    }
                }
                upstream.send(Message::Text(text))?;
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(error) if pending(&error) => {}
            Err(_) => break,
        }
        match upstream.read() {
            Ok(Message::Text(text)) => {
                let response: Value = serde_json::from_str(&text)?;
                if lost_id.is_some() && response["id"].as_u64() == lost_id {
                    state.dropped.fetch_add(1, Ordering::SeqCst);
                    lost_id = None;
                } else {
                    client.send(Message::Text(text))?;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(error) if pending(&error) => {}
            Err(_) => break,
        }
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
        assert_eq!(result.terminal, "outcome_unknown");
        assert_eq!(result.reason.as_deref(), Some("action_outcome_unknown"));
        assert!(result.artifacts.is_empty());
        assert!(
            result
                .evidence
                .iter()
                .any(|item| item == "browser:input_may_have_been_dispatched")
        );
        return Ok(());
    }
    let fixture = matrix_fixtures::start("counter")?;
    let mut chrome = Chrome::start()?;
    let endpoint = chrome.endpoint()?;
    let before = inventory(&endpoint)?;
    let port_file = chrome.profile.join("RelayDevToolsActivePort");
    let relay = Relay::start(endpoint.clone(), &port_file)?;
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
    assert!(
        output.status.success(),
        "worker failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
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
