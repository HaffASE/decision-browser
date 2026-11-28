use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const MAX_TRACE_ROWS: usize = 20_000;

#[derive(Clone)]
struct Trace {
    start: Instant,
    rows: Arc<Mutex<Vec<Value>>>,
    capped: Arc<AtomicBool>,
}
impl Trace {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            rows: Arc::new(Mutex::new(Vec::new())),
            capped: Arc::new(AtomicBool::new(false)),
        }
    }
    fn add(&self, mut row: Value) {
        row["ms"] = json!(self.start.elapsed().as_secs_f64() * 1000.);
        let mut rows = self.rows.lock().unwrap();
        if rows.len() < MAX_TRACE_ROWS {
            rows.push(row);
        } else {
            self.capped.store(true, Ordering::Release);
        }
    }
    fn rows(&self) -> Vec<Value> {
        self.rows.lock().unwrap().clone()
    }
}

struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
fn reply(stream: &mut TcpStream, body: &str, location: Option<&str>, kind: &str) -> io::Result<()> {
    let status = if location.is_some() {
        "302 Found"
    } else {
        "200 OK"
    };
    let redirect = location
        .map(|v| format!("Location: {v}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{redirect}\r\n{body}",
        body.len()
    )
}
fn start_server(trace: Trace, forbidden_port: Option<u16>) -> Result<Server> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let worker = thread::spawn(move || {
        let mut connections: Vec<JoinHandle<Result<()>>> = Vec::new();
        while !stopped.load(Ordering::Acquire) {
            let mut index = 0;
            while index < connections.len() {
                if connections[index].is_finished() {
                    let _ = connections.swap_remove(index).join();
                } else {
                    index += 1;
                }
            }
            let (mut stream, _) = match listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(_) => break,
            };
            if connections.len() >= 32 {
                continue;
            }
            let trace = trace.clone();
            connections.push(thread::spawn(move || -> Result<()> {
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                let mut bytes = Vec::new();
                let mut buf = [0; 4096];
                while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buf)?;
                    if n == 0 {
                        return Ok(());
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.len() > 32768 {
                        return Err("oversized headers".into());
                    }
                }
                let header = String::from_utf8_lossy(&bytes);
                let first = header.lines().next().unwrap_or("");
                let mut words = first.split_whitespace();
                let method = words.next().unwrap_or("");
                let path = words.next().unwrap_or("");
                trace.add(json!({"kind":"http","server":if forbidden_port.is_some(){"allowed"}else{"forbidden"},"method":method,"path":path}));
                let Some(forbidden) = forbidden_port else {
                    reply(&mut stream, "forbidden server reached", None, "text/plain")?;
                    return Ok(());
                };
                let url = reqwest::Url::parse(&format!("http://127.0.0.1:{port}{path}"))?;
                let case = url
                    .query_pairs()
                    .find(|(k, _)| k == "case")
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default();
                let qcase = serde_json::to_string(&case)?;
                let forbidden_url = format!("http://127.0.0.1:{forbidden}/forbidden?case={case}");
                let ff = serde_json::to_string(&forbidden_url)?;
                let script = format!(
                    r#"window.frameProbeOrigin=self.origin;console.log('frame_probe_script_started',self.origin,location.href);fetch('/effect?case='+{qcase}+'&stage='+encodeURIComponent(location.pathname)+'&origin='+encodeURIComponent(self.origin),{{method:'POST',body:''}});fetch({ff},{{method:'POST',body:'blocked'}}).catch(()=>{{}});const img=new Image();img.src={ff}+'&img=1';const script=document.createElement('script');script.src={ff}+'&script=1';document.head.append(script);"#
                );
                let content = match url.path() {
                    "/main" => {
                        let src = format!("/frame?case={case}");
                        let iframe = match case.as_str() {
                            "redirect" => format!("<iframe src='/redirect?case={case}'></iframe>"),
                            "foreign_redirect" => {
                                format!("<iframe src='/redirect-out?case={case}'></iframe>")
                            }
                            "forbidden_document" => {
                                format!("<iframe src='{forbidden_url}'></iframe>")
                            }
                            "opaque" => {
                                format!("<iframe sandbox='allow-scripts' src='{src}'></iframe>")
                            }
                            "srcdoc" => format!(
                                "<iframe srcdoc=\"&lt;script&gt;{}&lt;/script&gt;\"></iframe>",
                                script
                                    .replace('&', "&amp;")
                                    .replace('"', "&quot;")
                                    .replace('<', "&lt;")
                                    .replace('>', "&gt;")
                            ),
                            "blank" => format!(
                                r#"<iframe id='frame'></iframe><script>const d=document.getElementById('frame').contentDocument;const s=d.createElement('script');s.textContent={};d.body.append(s);</script>"#,
                                serde_json::to_string(&script)?
                            ),
                            "replace" => format!(
                                r#"<iframe id='frame' src='{src}'></iframe><script>setTimeout(()=>{{document.getElementById('frame').sandbox='allow-scripts';document.getElementById('frame').src='/frame-next?case=replace';}},150);</script>"#
                            ),
                            _ => format!("<iframe src='{src}'></iframe>"),
                        };
                        format!("<!doctype html><title>Probe {case}</title><h1>{case}</h1>{iframe}")
                    }
                    "/redirect" => {
                        reply(
                            &mut stream,
                            "",
                            Some(&format!("/frame?case={case}")),
                            "text/html",
                        )?;
                        return Ok(());
                    }
                    "/redirect-out" => {
                        reply(&mut stream, "", Some(&forbidden_url), "text/html")?;
                        return Ok(());
                    }
                    "/frame" | "/frame-next" => format!(
                        "<!doctype html><title>Frame</title><button id='increment'>Increment</button><script>{script}</script>"
                    ),
                    _ => "ok".to_owned(),
                };
                reply(
                    &mut stream,
                    &content,
                    None,
                    if url.path() == "/effect" {
                        "text/plain"
                    } else {
                        "text/html"
                    },
                )?;
                Ok(())
            }));
        }
        for connection in connections {
            let _ = connection.join();
        }
    });
    Ok(Server {
        port,
        stop,
        worker: Some(worker),
    })
}

struct Chrome {
    child: Child,
    profile: PathBuf,
}
impl Drop for Chrome {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            // This process owns the Chrome group created by Command::process_group.
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Chrome {
    fn start(profile: PathBuf) -> Result<Self> {
        fs::create_dir_all(&profile)?;
        let executable = std::env::var("DECISION_BROWSER_CHROME")
            .map_err(|_| "set DECISION_BROWSER_CHROME to an absolute Chrome executable")?;
        if !Path::new(&executable).is_absolute() || !Path::new(&executable).is_file() {
            return Err("DECISION_BROWSER_CHROME must name an absolute executable".into());
        }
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
        Ok(Self {
            child: command.spawn()?,
            profile,
        })
    }
    fn endpoint(&mut self) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(text) = fs::read_to_string(self.profile.join("DevToolsActivePort")) {
                let lines: Vec<_> = text.lines().collect();
                if lines.len() >= 2 {
                    return Ok(format!("ws://127.0.0.1:{}{}", lines[0], lines[1]));
                }
            }
            if self.child.try_wait()?.is_some() || Instant::now() > deadline {
                return Err("Chrome endpoint unavailable".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Cdp {
    socket: WebSocket<TcpStream>,
    next_id: u64,
    trace: Trace,
    origin: String,
    sessions: HashSet<String>,
    pending_setup: HashMap<u64, (String, String)>,
    responses: HashMap<u64, Value>,
    committed_frames: HashMap<String, String>,
    roots: HashSet<String>,
    strict: bool,
    inspect: bool,
    network_requests: HashMap<String, (String, String, String)>,
}
impl Cdp {
    fn allows_url(&self, raw: &str) -> bool {
        reqwest::Url::parse(raw).is_ok_and(|url| {
            url.origin().ascii_serialization() == self.origin
                && matches!(url.scheme(), "http" | "https")
        })
    }

    fn connect(
        endpoint: &str,
        trace: Trace,
        origin: String,
        strict: bool,
        inspect: bool,
    ) -> Result<Self> {
        let url = reqwest::Url::parse(endpoint)?;
        let stream = TcpStream::connect(("127.0.0.1", url.port().unwrap()))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        stream.set_nonblocking(true)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut upgrade = tungstenite::client(endpoint, stream);
        while let Err(tungstenite::handshake::HandshakeError::Interrupted(pending)) = upgrade {
            if Instant::now() >= deadline {
                return Err("CDP upgrade deadline".into());
            }
            thread::sleep(Duration::from_millis(5));
            upgrade = pending.handshake();
        }
        let (socket, _) = upgrade.map_err(|e| format!("CDP upgrade {e}"))?;
        socket.get_ref().set_nonblocking(false)?;
        socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(100)))?;
        Ok(Self {
            socket,
            next_id: 0,
            trace,
            origin,
            sessions: HashSet::new(),
            pending_setup: HashMap::new(),
            responses: HashMap::new(),
            committed_frames: HashMap::new(),
            roots: HashSet::new(),
            strict,
            inspect,
            network_requests: HashMap::new(),
        })
    }
    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        let mut request = json!({"id":id,"method":method,"params":params});
        if let Some(s) = session {
            request["sessionId"] = json!(s);
        }
        self.trace
            .add(json!({"kind":"send","id":id,"method":method,"session":session,"params":params}));
        self.socket
            .send(Message::Text(request.to_string().into()))?;
        Ok(id)
    }
    fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        let id = self.send(method, params, session)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(r) = self.responses.remove(&id) {
                if r.get("error").is_some() {
                    return Err(format!("{method}: {}", r["error"]).into());
                }
                return Ok(r["result"].clone());
            }
            if Instant::now() > deadline {
                return Err(format!("timeout {method}").into());
            }
            self.pump()?;
        }
    }
    fn setup_session(&mut self, session: &str, paused: bool) -> Result<()> {
        self.sessions.insert(session.to_owned());
        self.send("Runtime.enable", json!({}), Some(session))?;
        self.send("Network.enable", json!({}), Some(session))?;
        self.send(
            "Network.setBypassServiceWorker",
            json!({"bypass":true}),
            Some(session),
        )?;
        self.send(
            "Network.setCacheDisabled",
            json!({"cacheDisabled":true}),
            Some(session),
        )?;
        let id = self.send(
            "Fetch.enable",
            json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}]}),
            Some(session),
        )?;
        self.pending_setup.insert(
            id,
            (
                session.to_owned(),
                if paused {
                    "attach-child"
                } else {
                    "attach-root"
                }
                .into(),
            ),
        );
        Ok(())
    }
    fn pump(&mut self) -> Result<()> {
        let message = match self.socket.read() {
            Ok(v) => v,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let Message::Text(text) = message else {
            return Ok(());
        };
        let value: Value = serde_json::from_str(&text)?;
        if let Some(id) = value["id"].as_u64() {
            self.trace.add(json!({"kind":"reply","id":id,"error":value.get("error"),"result":value.get("result")}));
            if let Some((session, next)) = self.pending_setup.remove(&id) {
                if next != "inspect" && value.get("error").is_some() {
                    return Err(format!("setup failed: {value}").into());
                }
                if next.starts_with("attach-") {
                    self.trace
                        .add(json!({"kind":"guard_ready","session":session}));
                    let next_id = self.send(
                        "Target.setAutoAttach",
                        json!({"autoAttach":true,"waitForDebuggerOnStart":true,"flatten":true}),
                        Some(&session),
                    )?;
                    self.pending_setup.insert(
                        next_id,
                        (
                            session,
                            if next == "attach-child" {
                                "release"
                            } else {
                                "ready"
                            }
                            .into(),
                        ),
                    );
                } else if next == "release" {
                    if self.inspect {
                        let next_id = self.send("Runtime.evaluate", json!({"expression":"({origin:self.origin,href:location.href})","returnByValue":true,"timeout":100}), Some(&session))?;
                        self.pending_setup
                            .insert(next_id, (session, "inspect".into()));
                    } else {
                        self.trace
                            .add(json!({"kind":"release_child","session":session}));
                        let next_id = self.send(
                            "Runtime.runIfWaitingForDebugger",
                            json!({}),
                            Some(&session),
                        )?;
                        self.pending_setup
                            .insert(next_id, (session, "ready".into()));
                    }
                } else if next == "inspect" {
                    let location = &value["result"]["result"]["value"];
                    self.trace.add(json!({"kind":"before_resume_context","session":session,"context":location,"error":value.get("error")}));
                    let supported = location["origin"].as_str() == Some(&self.origin)
                        && location["href"]
                            .as_str()
                            .is_some_and(|url| self.allows_url(url));
                    if self.strict && !supported {
                        self.trace
                            .add(json!({"kind":"quarantine_child","session":session}));
                        return Ok(());
                    }
                    self.trace
                        .add(json!({"kind":"release_child","session":session}));
                    let next_id =
                        self.send("Runtime.runIfWaitingForDebugger", json!({}), Some(&session))?;
                    self.pending_setup
                        .insert(next_id, (session, "ready".into()));
                }
            } else {
                self.responses.insert(id, value);
            }
            return Ok(());
        }
        let method = value["method"].as_str().unwrap_or("");
        let session = value["sessionId"].as_str().map(str::to_owned);
        self.trace.add(
            json!({"kind":"event","method":method,"session":session,"params":value["params"]}),
        );
        if method == "Page.frameNavigated" {
            let frame = &value["params"]["frame"];
            if let (Some(id), Some(url)) = (frame["id"].as_str(), frame["url"].as_str()) {
                self.committed_frames.insert(id.to_owned(), url.to_owned());
            }
        }
        if method == "Network.requestWillBeSent" {
            let p = &value["params"];
            if let Some(id) = p["requestId"].as_str() {
                self.network_requests.insert(
                    id.to_owned(),
                    (
                        p["frameId"].as_str().unwrap_or("").into(),
                        p["loaderId"].as_str().unwrap_or("").into(),
                        p["documentURL"].as_str().unwrap_or("").into(),
                    ),
                );
            }
        }
        if method == "Target.attachedToTarget" {
            // Explicit root attachment also emits a browser-session event.
            if session.is_none() {
                return Ok(());
            }
            let owned = session.as_ref().is_some_and(|s| self.sessions.contains(s));
            let child = value["params"]["sessionId"]
                .as_str()
                .ok_or("child session missing")?;
            if !owned {
                return Err("unowned auto-attach".into());
            }
            let paused = value["params"]["waitingForDebugger"] == true;
            self.setup_session(child, paused)?;
        }
        if method == "Fetch.requestPaused" {
            let session = session.ok_or("paused session missing")?;
            if !self.sessions.contains(&session) {
                return Err("unguarded session".into());
            }
            let raw = value["params"]["request"]["url"].as_str().unwrap_or("");
            let origin_allowed = self.allows_url(raw);
            let network_id = value["params"]["networkId"].as_str().unwrap_or("");
            let correlated = self.network_requests.get(network_id);
            let fetch_frame = value["params"]["frameId"].as_str().unwrap_or("");
            let frame = correlated.map(|v| v.0.as_str()).unwrap_or(fetch_frame);
            let known = self.roots.contains(frame)
                || self
                    .committed_frames
                    .get(frame)
                    .is_some_and(|url| self.allows_url(url));
            let allow = origin_allowed && (!self.strict || known);
            self.trace.add(json!({"kind":"network_decision","url":raw,"allowed":allow,"origin_allowed":origin_allowed,"committed_before_request":known,"session":session,"frame":fetch_frame,"network_frame":frame,"correlated":correlated}));
            self.send(if allow{"Fetch.continueRequest"}else{"Fetch.failRequest"}, if allow{json!({"requestId":value["params"]["requestId"]})}else{json!({"requestId":value["params"]["requestId"],"errorReason":"BlockedByClient"})},Some(&session))?;
        }
        Ok(())
    }
    fn settle_setup(&mut self, session: &str) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(3);
        while self.pending_setup.values().any(|(s, _)| s == session) {
            if Instant::now() > until {
                return Err("setup deadline".into());
            }
            self.pump()?;
        }
        Ok(())
    }
}

fn run_mode(dir: &Path, strict: bool, inspect: bool) -> Result<Value> {
    let trace = Trace::new();
    let forbidden = start_server(trace.clone(), None)?;
    let allowed = start_server(trace.clone(), Some(forbidden.port))?;
    let origin = format!("http://127.0.0.1:{}", allowed.port);
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let mut chrome = Chrome::start(dir.join(format!("chrome-profile-{unique}")))?;
    let endpoint = chrome.endpoint()?;
    let mut cdp = Cdp::connect(&endpoint, trace.clone(), origin.clone(), strict, inspect)?;
    let version = cdp.call("Browser.getVersion", json!({}), None)?;
    let mut cases = Vec::new();
    for case in [
        "direct",
        "redirect",
        "foreign_redirect",
        "forbidden_document",
        "opaque",
        "srcdoc",
        "blank",
        "replace",
    ] {
        let case_start = trace.rows().len();
        let context = cdp.call("Target.createBrowserContext", json!({}), None)?["browserContextId"]
            .as_str()
            .unwrap()
            .to_owned();
        let target = cdp.call(
            "Target.createTarget",
            json!({"url":"about:blank","browserContextId":context}),
            None,
        )?["targetId"]
            .as_str()
            .unwrap()
            .to_owned();
        let session = cdp.call(
            "Target.attachToTarget",
            json!({"targetId":target,"flatten":true}),
            None,
        )?["sessionId"]
            .as_str()
            .unwrap()
            .to_owned();
        cdp.setup_session(&session, false)?;
        cdp.roots.insert(target.clone());
        cdp.settle_setup(&session)?;
        cdp.call("Page.enable", json!({}), Some(&session))?;
        cdp.call(
            "Page.navigate",
            json!({"url":format!("{origin}/main?case={case}")}),
            Some(&session),
        )?;
        let until = Instant::now() + Duration::from_millis(900);
        while Instant::now() < until {
            cdp.pump()?;
        }
        if trace.capped.load(Ordering::Acquire) {
            return Err("fixture trace exceeded 20000 rows".into());
        }
        let tree = cdp.call("Page.getFrameTree", json!({}), Some(&session))?;
        let evaluated=cdp.call("Runtime.evaluate",json!({"expression":"Array.from(document.querySelectorAll('iframe'), f => {try{return {url:f.contentWindow.location.href,origin:f.contentWindow.origin,accessible:!!f.contentDocument}}catch(e){return {accessible:false}}})","returnByValue":true}),Some(&session))?;
        cdp.call("Target.closeTarget", json!({"targetId":target}), None)?;
        cdp.call(
            "Target.disposeBrowserContext",
            json!({"browserContextId":context}),
            None,
        )?;
        let rows = trace.rows()[case_start..].to_vec();
        let effects: Vec<_> = rows
            .iter()
            .filter(|r| {
                r["kind"] == "http"
                    && r["server"] == "allowed"
                    && r["path"].as_str().is_some_and(|v| v.starts_with("/effect"))
            })
            .cloned()
            .collect();
        let forbidden_hits: Vec<_> = rows
            .iter()
            .filter(|r| r["kind"] == "http" && r["server"] == "forbidden")
            .cloned()
            .collect();
        cases.push(json!({"case":case,"effects":effects,"forbidden_hits":forbidden_hits,"frames":tree,"frame_access":evaluated["result"]["value"],"trace":rows}));
        fs::write(
            dir.join(if strict {
                "strict-partial.json"
            } else if inspect {
                "inspection-partial.json"
            } else {
                "partial.json"
            }),
            serde_json::to_vec_pretty(&json!({"version":version,"cases":cases}))?,
        )?;
        println!(
            "{case}: effects={} forbidden={}",
            effects.len(),
            forbidden_hits.len()
        );
    }
    let result = json!({"schema":"decision-browser-frame-barrier-probe-v1","os":std::env::consts::OS,"version":version,"strict":cdp.strict,"inspect":cdp.inspect,"policy":"request-stage exact origin; paused children install Fetch before recursive autoattach and resume","cases":cases});
    fs::write(
        dir.join(if cdp.strict {
            "strict-report.json"
        } else if cdp.inspect {
            "inspection-report.json"
        } else {
            "report.json"
        }),
        serde_json::to_vec_pretty(&result)?,
    )?;
    fs::write(
        dir.join(if cdp.strict {
            "strict-trace.json"
        } else if cdp.inspect {
            "inspection-trace.json"
        } else {
            "trace.json"
        }),
        serde_json::to_vec_pretty(&trace.rows())?,
    )?;
    let _ = cdp.call("Browser.close", json!({}), None);
    Ok(result)
}

fn cases(report: &Value) -> &Vec<Value> {
    report["cases"].as_array().expect("cases")
}
fn find<'a>(report: &'a Value, name: &str) -> &'a Value {
    cases(report)
        .iter()
        .find(|c| c["case"] == name)
        .expect("case missing")
}
fn events(case: &Value, kind: &str) -> Vec<Value> {
    case["trace"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .cloned()
        .collect()
}
fn verify_reports(normal: &Value, strict: &Value, inspection: &Value) -> Result<Value> {
    assert_eq!(cases(normal).len(), 8);
    assert_eq!(cases(strict).len(), 8);
    let expected = [
        ("direct", 1),
        ("redirect", 1),
        ("foreign_redirect", 0),
        ("forbidden_document", 0),
        ("opaque", 1),
        ("srcdoc", 1),
        ("blank", 1),
        ("replace", 2),
    ];
    for (name, count) in expected {
        let case = find(normal, name);
        assert_eq!(case["effects"].as_array().unwrap().len(), count, "{name}");
        assert!(
            case["forbidden_hits"].as_array().unwrap().is_empty(),
            "{name}"
        );
        let trace = case["trace"].as_array().unwrap();
        let navigation = trace
            .iter()
            .find(|e| e["kind"] == "send" && e["method"] == "Page.navigate")
            .unwrap();
        assert!(trace.iter().any(|e| e["kind"] == "guard_ready"
            && e["session"] == navigation["session"]
            && e["ms"].as_f64() < navigation["ms"].as_f64()));
    }
    for case in cases(strict) {
        assert!(case["effects"].as_array().unwrap().is_empty());
        assert!(case["forbidden_hits"].as_array().unwrap().is_empty());
    }
    let opaque = find(normal, "opaque");
    assert!(
        opaque["effects"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("origin=null")
    );
    assert_eq!(events(opaque, "release_child").len(), 1);
    let strict_srcdoc = find(strict, "srcdoc");
    assert!(
        strict_srcdoc["trace"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "event"
                && e["method"] == "Runtime.consoleAPICalled"
                && e["params"]["args"][0]["value"] == "frame_probe_script_started")
    );
    let strict_blank = find(strict, "blank");
    assert!(events(strict_blank, "network_decision").iter().any(|e| {
        e["url"].as_str().unwrap().contains("/effect?")
            && e["frame"] != e["network_frame"]
            && e["allowed"] == false
    }));
    let inspected = find(inspection, "opaque");
    assert!(events(inspected, "before_resume_context").is_empty());
    assert!(
        inspected["trace"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "send"
                && e["method"] == "Runtime.evaluate"
                && e["params"]["expression"] == "({origin:self.origin,href:location.href})")
    );
    let summary = json!({"schema":"frame-barrier-probe-analysis-v1","version":normal["version"]["product"],"os":normal["os"],"ordinary_expected_effects":expected.iter().map(|(case,count)|json!({"case":case,"effects":count,"forbidden_hits":0})).collect::<Vec<_>>(),"strict_expected_effects":0,"verified_findings":["All root guards acknowledge before main navigation","Parent request-stage Fetch intercepts initial child HTTP document and redirect before network","Foreign document and redirected destination server observes zero requests","Opaque child executes with null effective origin after automatic resume","In-process srcdoc/about:blank scripts run without Target child attachment","An about:blank request has parent Fetch.frameId and child Network.requestWillBeSent.frameId","Correlation by Fetch.networkId blocks bootstrap request under strict unknown-frame rule","Strict unknown-frame rule blocks legitimate initial same-origin documents","Reading Runtime effective origin before paused child resume has no observed response within bounded case window"],"qualification":"D0 not satisfied","missing":["pre-script quarantine for in-process srcdoc/about:blank","functional same-origin child initialization under strict lifecycle classification","equivalent Linux proof","supported same-origin process replacement lifecycle without opaque origin","full input/geometry D3 acceptance"]});
    Ok(summary)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = args
        .next()
        .map(PathBuf::from)
        .ok_or("usage: frame_barrier_probe /absolute/new/output-directory")?;
    if args.next().is_some() || !output.is_absolute() || output.exists() {
        return Err("choose a new absolute output directory".into());
    }
    fs::create_dir_all(&output)?;
    let normal = run_mode(&output, false, false)?;
    let inspection = run_mode(&output, false, true)?;
    let strict = run_mode(&output, true, true)?;
    let summary = verify_reports(&normal, &strict, &inspection)?;
    fs::write(
        output.join("summary.json"),
        serde_json::to_vec_pretty(&summary)?,
    )?;
    println!("Observed the recorded negative cases. D0 remains unqualified.");
    Ok(())
}
