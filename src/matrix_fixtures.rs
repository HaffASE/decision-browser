use serde_json::{Value, json};
use std::error::Error;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const CASES: &str = include_str!("../fixtures/cases.json");
const WORKFLOWS: &str = include_str!("../fixtures/workflows.html");
const SETTLE: &str = include_str!("../examples/browser-control/settle.html");
pub const PUBLIC_CASE: &str = "public_google_products";
pub const PUBLIC_START_URL: &str = "https://about.google/";
pub const PUBLIC_DESTINATION_URL: &str = "https://about.google/products/";
pub const PUBLIC_GOAL: &str =
    "Click the Products link in the main navigation on the About Google homepage.";

pub struct Fixture {
    pub url: String,
    pub goal: String,
    pub values: Value,
    pub checks: Value,
    pub max_steps: usize,
    pub max_calls: usize,
    pub timeout_seconds: u64,
    pub max_input_bytes: usize,
    spec: Value,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    events: Vec<Value>,
    activated: usize,
    count: usize,
    query: Value,
    order: Value,
    details_visits: usize,
}

fn specs() -> Value {
    serde_json::from_str(CASES).expect("checked-in scenario JSON")
}

pub fn names() -> Vec<String> {
    specs()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| case["name"].as_str().unwrap().to_owned())
        .collect()
}

fn case_spec(name: &str) -> Result<Value> {
    specs()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .cloned()
        .ok_or_else(|| "unknown matrix case".into())
}

pub fn start(name: &str) -> Result<Fixture> {
    start_spec(case_spec(name)?)
}

/// Select the dedicated task-scope variants of the product fixtures.
pub fn start_product(name: &str) -> Result<Fixture> {
    let mut spec = case_spec(name)?;
    if matches!(name, "search" | "navigate") {
        spec["exact_effects"] = json!(true);
    }
    let variant = match name {
        "click" => Some(("native_baseline", "native_activation_form")),
        "select" => Some(("native_baseline", "native_sort_form")),
        "counter" => Some(("native_baseline", "native_counter_form")),
        "loading_overlay" => Some(("native_loading", "auto_loading_service_form")),
        _ => None,
    };
    if let Some((kind, variant)) = variant {
        spec["kind"] = json!(kind);
        spec["fixture_variant"] = json!(variant);
    }
    start_spec(spec)
}

/// Start a deterministic UI-settlement acceptance fixture outside the frozen matrix.
pub fn start_settle(name: &str, delay: Duration) -> Result<Fixture> {
    let (goal, status, values, expected) = match name {
        "counter" | "background_stream" => (
            "Click Increase exactly three times until the counter reads Count: 3.",
            "Count: 3",
            json!({}),
            json!([{"name":"increment"},{"name":"increment"},{"name":"increment"}]),
        ),
        "autocomplete" => (
            "Enter orbital in Search, then select Orbital mechanics from the suggestions.",
            "Selected: Orbital mechanics",
            json!({"Search":"orbital"}),
            json!([{"name":"selected","query":"orbital"}]),
        ),
        "delayed_menu" => (
            "Open sections, then open Science headlines.",
            "Science headlines",
            json!({}),
            json!([{"name":"open"},{"name":"section","section":"science"}]),
        ),
        "loading_overlay" => (
            "Load result, wait for it to finish loading, then Confirm result.",
            "Result confirmed",
            json!({}),
            json!([{"name":"load"},{"name":"confirm"}]),
        ),
        _ => return Err("unknown UI settlement fixture".into()),
    };
    if delay > Duration::from_secs(5) {
        return Err("UI settlement fixture delay exceeds five seconds".into());
    }
    start_spec(json!({
        "name":format!("settle_{name}"),"kind":"settle","scenario":name,
        "goal":goal,"values":values,"expected_events":expected,"delay_ms":delay.as_millis(),
        "checks":[{"type":"text_equals","target":"#status","value":status}],
        "max_steps":30,"max_provider_calls":30,"timeout_s":15,"max_input_bytes":262144
    }))
}

fn start_spec(spec: Value) -> Result<Fixture> {
    let name = spec["name"].as_str().ok_or("fixture name missing")?;
    let state = Arc::new(Mutex::new(State::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let (url, worker) = if spec["kind"] == "public" {
        (
            spec["start_url"]
                .as_str()
                .ok_or("public fixture URL missing")?
                .to_owned(),
            None,
        )
    } else {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/{name}/", listener.local_addr()?);
        let data = spec.clone();
        let shared = state.clone();
        let stopped = stop.clone();
        let worker = thread::spawn(move || {
            let mut connections: Vec<JoinHandle<()>> = Vec::new();
            while !stopped.load(Ordering::Acquire) {
                let mut index = 0;
                while index < connections.len() {
                    if connections[index].is_finished() {
                        let _ = connections.swap_remove(index).join();
                    } else {
                        index += 1;
                    }
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        if connections.len() >= 32 {
                            continue;
                        }
                        let data = data.clone();
                        let shared = shared.clone();
                        let stopped = stopped.clone();
                        connections.push(thread::spawn(move || {
                            let _ = serve(stream, &data, &shared, &stopped);
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for connection in connections {
                let _ = connection.join();
            }
        });
        (url, Some(worker))
    };
    let checks = serde_json::from_str(&spec["checks"].to_string().replace("__BASE_URL__", &url))?;
    Ok(Fixture {
        url,
        goal: spec["goal"].as_str().unwrap().to_owned(),
        values: spec["values"].clone(),
        checks,
        max_steps: spec["max_steps"].as_u64().unwrap() as usize,
        max_calls: spec["max_provider_calls"].as_u64().unwrap() as usize,
        timeout_seconds: spec["timeout_s"].as_f64().unwrap() as u64,
        max_input_bytes: spec["max_input_bytes"].as_u64().unwrap() as usize,
        spec,
        state,
        stop,
        worker,
    })
}

impl Fixture {
    pub fn variant(&self) -> Option<&str> {
        self.spec["fixture_variant"].as_str()
    }

    pub fn verify(&self) -> Result<bool> {
        let state = self
            .state
            .lock()
            .map_err(|_| "fixture state lock poisoned")?;
        Ok(self.matches_expected(&state))
    }

    fn matches_expected(&self, state: &State) -> bool {
        let name = self.spec["name"].as_str().unwrap();
        if self.spec["kind"] == "public" {
            return true;
        }
        if self.spec["kind"] == "native_baseline" {
            return match name {
                "click" => state.activated == 1,
                "select" => state.order == "newest" && state.events.len() == 1,
                "counter" => state.count == 3,
                _ => false,
            };
        }
        if self.spec["kind"] == "baseline" {
            let exact_effects = self.spec["exact_effects"] == true;
            return match name {
                "click" => state.activated >= 1,
                "counter" => state.count == 3,
                "search" => {
                    state.query == "orbital mechanics"
                        && (!exact_effects
                            || state.events.as_slice()
                                == [
                                    json!({"name":"search","query":"orbital mechanics","order":null}),
                                ])
                }
                "select" => state.order == "newest",
                "navigate" => {
                    state.details_visits >= 1 && (!exact_effects || state.details_visits == 1)
                }
                _ => false,
            };
        }
        let expected = self.spec["expected_events"].as_array().unwrap();
        if name == "hotel" {
            if state.events.len() != expected.len() || state.events.last() != expected.last() {
                return false;
            }
            let mut observed = state.events[..state.events.len() - 1]
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>();
            let mut wanted = expected[..expected.len() - 1]
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>();
            observed.sort();
            wanted.sort();
            return observed == wanted;
        }
        state.events == *expected
    }

    pub fn oracle(&self) -> Result<Value> {
        let state = self
            .state
            .lock()
            .map_err(|_| "fixture state lock poisoned")?;
        Ok(
            json!({"success":self.matches_expected(&state),"observed":state.events,"expected":self.spec["expected_events"],
            "counter":state.count,"details_visits":state.details_visits}),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn serve(
    mut stream: TcpStream,
    spec: &Value,
    state: &Mutex<State>,
    stop: &AtomicBool,
) -> Result<()> {
    // macOS accepts inherit the listener nonblocking mode. Each bounded worker
    // waits for a complete HTTP request using its socket read deadline.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    let boundary = loop {
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return Ok(());
        }
        bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() > 16384 {
            return Err("HTTP header too large".into());
        }
        if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let header = std::str::from_utf8(&bytes[..boundary])?;
    let mut first = header
        .lines()
        .next()
        .ok_or("HTTP request missing")?
        .split_whitespace();
    let method = first.next().unwrap_or("").to_owned();
    let target = first.next().unwrap_or("").to_owned();
    let length = header
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse::<usize>())
        .transpose()?
        .unwrap_or(0);
    if length > 8192 {
        return reply(&mut stream, 400, "text/plain", "body too large", None);
    }
    while bytes.len() < boundary + length {
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return Err("incomplete HTTP body".into());
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    let body = std::str::from_utf8(&bytes[boundary..boundary + length])?;
    let parsed = reqwest::Url::parse(&format!("http://localhost{target}"))?;
    let name = spec["name"].as_str().unwrap();
    let root = format!("/{name}/");
    let Some(suffix) = parsed.path().strip_prefix(&root) else {
        return reply(&mut stream, 404, "text/plain", "not found", None);
    };
    if spec["kind"] == "settle" {
        return settle_request(&mut stream, &method, suffix, body, spec, state, stop);
    }
    let mut state = state.lock().map_err(|_| "fixture state lock poisoned")?;
    if name == "counter" && suffix.is_empty() && parsed.query() == Some("control=native") {
        return native_counter(&mut stream, &method, "?control=native", &mut state);
    }
    match spec["kind"].as_str().unwrap() {
        "native_baseline" if suffix.is_empty() && parsed.query().is_none() => match name {
            "click" => native_click(&mut stream, &method, &mut state),
            "select" => native_sort(&mut stream, &method, body, &mut state),
            "counter" => native_counter(&mut stream, &method, "/counter/", &mut state),
            _ => reply(&mut stream, 404, "text/plain", "not found", None),
        },
        "native_loading" if suffix.is_empty() && parsed.query().is_none() => {
            native_loading(&mut stream, &method, body, &mut state)
        }
        "baseline" => baseline(&mut stream, &method, suffix, body, spec, &mut state),
        "workflow" => workflow(
            &mut stream,
            &method,
            suffix,
            body,
            &parsed,
            spec,
            &mut state,
        ),
        "long" => long_workflow(
            &mut stream,
            &method,
            parsed.path(),
            body,
            &parsed,
            spec,
            &mut state,
        ),
        _ => reply(&mut stream, 404, "text/plain", "not found", None),
    }
}

fn reply(
    stream: &mut TcpStream,
    status: u16,
    kind: &str,
    body: &str,
    location: Option<&str>,
) -> Result<()> {
    let phrase = match status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let location = location
        .map(|value| format!("Location: {value}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "HTTP/1.1 {status} {phrase}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{location}\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn settle_request(
    stream: &mut TcpStream,
    method: &str,
    suffix: &str,
    body: &str,
    spec: &Value,
    shared: &Mutex<State>,
    stop: &AtomicBool,
) -> Result<()> {
    let scenario = spec["scenario"].as_str().unwrap();
    if method == "GET" && suffix == "stream" && scenario == "background_stream" {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
        )?;
        for sequence in 0..1200 {
            if stop.load(Ordering::Acquire) {
                break;
            }
            write!(stream, "data: {sequence}\n\n")?;
            stream.flush()?;
            thread::sleep(Duration::from_millis(25));
        }
        return Ok(());
    }
    let mut state = shared.lock().map_err(|_| "fixture state lock poisoned")?;
    let event = match (scenario, method, suffix) {
        ("counter" | "background_stream", "POST", "increment") => {
            state.count += 1;
            Some(json!({"name":"increment"}))
        }
        ("autocomplete", "POST", "select") => {
            let query = query_values(&reqwest::Url::parse(&format!("http://localhost/?{body}"))?);
            Some(json!({"name":"selected","query":query["q"]}))
        }
        ("delayed_menu", "POST", "open") => Some(json!({"name":"open"})),
        ("delayed_menu", "GET", "science") => Some(json!({"name":"section","section":"science"})),
        ("loading_overlay", "POST", "load") => Some(json!({"name":"load"})),
        ("loading_overlay", "POST", "confirm") => Some(json!({"name":"confirm"})),
        _ => None,
    };
    if let Some(event) = event {
        state.events.push(event);
        if suffix == "science" {
            return reply(
                stream,
                200,
                "text/html; charset=utf-8",
                "<!doctype html><title>Science</title><p id=\"status\">Science headlines</p>",
                None,
            );
        }
        return reply(
            stream,
            200,
            "application/json",
            &json!({"count":state.count}).to_string(),
            None,
        );
    }
    if method != "GET" || !suffix.is_empty() {
        return reply(stream, 404, "text/plain", "not found", None);
    }
    let content = match scenario {
        "counter" | "background_stream" => {
            "<h1>Counter</h1><form action=\"increment\" method=\"post\"><button type=\"submit\">Increase</button></form><p id=\"status\">Count: 0</p>"
        }
        "autocomplete" => {
            "<h1>Search</h1><form action=\"select\" method=\"post\"><label for=\"search\">Search</label><input id=\"search\" name=\"q\" role=\"combobox\" aria-controls=\"suggestions\" aria-expanded=\"false\" autocomplete=\"off\"><div id=\"suggestions\" role=\"listbox\" hidden><button type=\"submit\" role=\"option\">Orbital mechanics</button></div></form><p id=\"status\">Choose a result</p>"
        }
        "delayed_menu" => {
            "<h1>News</h1><form action=\"open\" method=\"post\"><button type=\"submit\" aria-controls=\"sections\">Open sections</button></form><nav id=\"sections\" hidden><a href=\"science\">Science</a></nav><p id=\"status\">Choose a section</p>"
        }
        "loading_overlay" => {
            "<h1>Results</h1><form id=\"load\" action=\"load\" method=\"post\"><button type=\"submit\">Load result</button></form><div id=\"result\" hidden><form id=\"confirmation\" action=\"confirm\" method=\"post\"><button id=\"confirm\" type=\"submit\" disabled>Confirm result</button></form><div id=\"overlay\">Loading result</div></div><p id=\"status\">Ready to load</p>"
        }
        _ => return Err("unknown UI settlement fixture".into()),
    };
    let page = SETTLE
        .replace("__CONTENT__", content)
        .replace("__SCENARIO__", &serde_json::to_string(scenario)?)
        .replace("__DELAY__", &spec["delay_ms"].to_string());
    reply(stream, 200, "text/html; charset=utf-8", &page, None)
}

fn native_counter(
    stream: &mut TcpStream,
    method: &str,
    form_action: &str,
    state: &mut State,
) -> Result<()> {
    match method {
        "POST" => {
            state
                .events
                .push(json!({"name":"increment","query":null,"order":null}));
            state.count += 1;
        }
        "GET" => {}
        _ => return reply(stream, 404, "text/plain", "not found", None),
    }
    let page = format!(
        r#"<!doctype html><html lang="en"><title>Benchmark counter</title><body>
<h1>Counter</h1><form action="{form_action}" method="post">
<button id="increment" type="submit">Increase</button></form>
<p id="status">Count: {}</p></body></html>"#,
        state.count
    );
    reply(stream, 200, "text/html; charset=utf-8", &page, None)
}

fn native_sort(stream: &mut TcpStream, method: &str, body: &str, state: &mut State) -> Result<()> {
    match method {
        "POST" => {
            let url = reqwest::Url::parse(&format!("http://localhost/?{body}"))?;
            let order = &query_values(&url)["sort"];
            if !matches!(order.as_str(), Some("oldest" | "newest")) {
                return reply(stream, 400, "text/plain", "invalid sort order", None);
            }
            state.order = order.clone();
            state
                .events
                .push(json!({"name":"sort","query":null,"order":order}));
        }
        "GET" => {}
        _ => return reply(stream, 404, "text/plain", "not found", None),
    }
    let (status, oldest, newest) = match state.order.as_str() {
        Some("newest") => ("Sorted newest first", "", " selected"),
        Some("oldest") => ("Sorted oldest first", " selected", ""),
        _ => ("Not sorted", " selected", ""),
    };
    let page = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><link rel="icon" href="data:,"><title>Benchmark select</title>
<h1>Results ordering</h1><form action="/select/" method="post">
<label for="sort">Sort order</label> <select id="sort" name="sort">
<option value="oldest"{oldest}>Oldest first</option>
<option value="newest"{newest}>Newest first</option></select>
<button type="submit">Apply order</button></form>
<p id="status">{status}</p></html>"#
    );
    reply(stream, 200, "text/html; charset=utf-8", &page, None)
}

fn native_click(stream: &mut TcpStream, method: &str, state: &mut State) -> Result<()> {
    match method {
        "POST" => {
            state
                .events
                .push(json!({"name":"activate","query":null,"order":null}));
            state.activated += 1;
        }
        "GET" => {}
        _ => return reply(stream, 404, "text/plain", "not found", None),
    }
    let status = if state.activated == 0 {
        "Not activated"
    } else {
        "Activated"
    };
    let page = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><title>Benchmark click</title>
<h1>Activation</h1><form action="/click/" method="post">
<button id="activate" type="submit">Activate</button></form><p id="status">{status}</p></html>"#
    );
    reply(stream, 200, "text/html; charset=utf-8", &page, None)
}

fn native_loading(
    stream: &mut TcpStream,
    method: &str,
    body: &str,
    state: &mut State,
) -> Result<()> {
    match method {
        "POST" => {
            let url = reqwest::Url::parse(&format!("http://localhost/?{body}"))?;
            let query = query_values(&url)["query"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            state
                .events
                .push(json!({"name":"services","data":{"query":query}}));
            state.query = json!(query);
        }
        "GET" => {}
        _ => return reply(stream, 404, "text/plain", "not found", None),
    }
    let (overlay, form, query, status) = if let Some(query) = state.query.as_str() {
        (
            " hidden",
            "",
            escape(query),
            format!("Services for {}", escape(query)),
        )
    } else {
        ("", " hidden", String::new(), "Not complete".to_owned())
    };
    let page = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><title>Benchmark loading_overlay</title>
<style>[hidden]{{display:none!important}}#overlay{{position:fixed;inset:0;background:white;z-index:20;padding:48px}}</style>
<div id="overlay" role="status"{overlay}>Loading services</div>
<form id="serviceForm" action="/loading_overlay/" method="post"{form}>
<label for="query">Service query</label> <input id="query" name="query" value="{query}">
<button type="submit">Search services</button></form>
<p id="status">{status}</p>
<script>
if (!document.getElementById('overlay').hidden) {{
  setTimeout(() => {{
    document.getElementById('overlay').hidden = true;
    document.getElementById('serviceForm').hidden = false;
    document.getElementById('status').textContent = 'Services loaded. Enter a query and choose Search services.';
  }}, 500);
}}
</script></html>"#
    );
    reply(stream, 200, "text/html; charset=utf-8", &page, None)
}

fn baseline(
    stream: &mut TcpStream,
    method: &str,
    suffix: &str,
    body: &str,
    spec: &Value,
    state: &mut State,
) -> Result<()> {
    let name = spec["name"].as_str().unwrap();
    if method == "POST" && suffix == "event" {
        let payload: Value = serde_json::from_str(body)?;
        if !payload.is_object() {
            return reply(stream, 400, "application/json", "{}", None);
        }
        state.events.push(
            json!({"name":payload["name"],"query":payload["query"],"order":payload["order"]}),
        );
        let status = match (name, payload["name"].as_str().unwrap_or("")) {
            ("click", "activate") => {
                state.activated += 1;
                "Activated".to_owned()
            }
            ("search", "search") => {
                state.query = payload["query"].clone();
                format!("Results for {}", state.query.as_str().unwrap_or("None"))
            }
            ("select", "sort") => {
                state.order = payload["order"].clone();
                if state.order == "newest" {
                    "Sorted newest first"
                } else {
                    "Sorted oldest first"
                }
                .to_owned()
            }
            ("counter", "increment") => {
                state.count += 1;
                format!("Count: {}", state.count)
            }
            _ => String::new(),
        };
        return reply(
            stream,
            200,
            "application/json",
            &json!({"status":status}).to_string(),
            None,
        );
    }
    if method != "GET" || !(suffix.is_empty() || (suffix == "details" && name == "navigate")) {
        return reply(stream, 404, "text/plain", "not found", None);
    }
    let body = if suffix == "details" {
        state.details_visits += 1;
        "<h1>Observatory details</h1><p id=\"status\">Observatory details opened</p>"
    } else {
        spec["body"].as_str().unwrap()
    };
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Benchmark {name}</title><body>{body}{}</body></html>",
        spec["script"].as_str().unwrap()
    );
    reply(stream, 200, "text/html; charset=utf-8", &page, None)
}

fn workflow(
    stream: &mut TcpStream,
    method: &str,
    suffix: &str,
    body: &str,
    url: &reqwest::Url,
    spec: &Value,
    state: &mut State,
) -> Result<()> {
    let name = spec["name"].as_str().unwrap();
    if method == "POST" && suffix == "events" {
        let event: Value = serde_json::from_str(body)?;
        state.events.push(event);
        return reply(stream, 200, "application/json", "{\"ok\":true}", None);
    }
    if method != "GET" {
        return reply(stream, 404, "text/plain", "not found", None);
    }
    if suffix.is_empty() {
        return reply(
            stream,
            200,
            "text/html; charset=utf-8",
            &WORKFLOWS.replace("__CASE_ID__", name),
            None,
        );
    }
    let query = query_values(url);
    let status = if name == "hotel" && suffix.starts_with("property/") {
        let property = suffix.split('/').nth(1).unwrap_or("");
        let mut data = query.clone();
        data["property"] = json!(property);
        state.events.push(json!({"name":"property","data":data}));
        format!(
            "{} | {} | {} | {}",
            if property == "casa-flora" {
                "Casa Flora"
            } else {
                "Casa Marina"
            },
            query["destination"].as_str().unwrap_or(""),
            if query["category"] == "design" {
                "Design"
            } else {
                "Standard"
            },
            if query["cancellation"] == "true" {
                "Free cancellation"
            } else {
                "Non-refundable"
            }
        )
    } else if name == "delayed_menu" && suffix.starts_with("news/") {
        let section = suffix.split('/').nth(1).unwrap_or("");
        state
            .events
            .push(json!({"name":"section","data":{"section":section}}));
        let mut chars = section.chars();
        format!(
            "{}{} headlines",
            chars
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default(),
            chars.as_str()
        )
    } else if name == "article" && suffix.starts_with("article/") {
        let slug = suffix.split('/').nth(1).unwrap_or("");
        state
            .events
            .push(json!({"name":"article","data":{"slug":slug}}));
        if slug == "godel-incompleteness" {
            "Gödel's incompleteness theorems"
        } else {
            "Kurt Gödel biography"
        }
        .to_owned()
    } else {
        return reply(stream, 404, "text/plain", "not found", None);
    };
    reply(
        stream,
        200,
        "text/html; charset=utf-8",
        &format!(
            "<!doctype html><meta charset=\"utf-8\"><p id=\"status\">{}</p>",
            escape(&status)
        ),
        None,
    )
}

fn query_values(url: &reqwest::Url) -> Value {
    let mut values = serde_json::Map::new();
    for (key, value) in url.query_pairs() {
        if !value.is_empty() {
            values
                .entry(key.into_owned())
                .or_insert_with(|| json!(value));
        }
    }
    Value::Object(values)
}

fn stage_path(name: &str, cursor: usize, total: usize) -> String {
    if cursor == total {
        format!("/{name}/summary")
    } else if cursor == 0 {
        format!("/{name}/")
    } else {
        format!("/{name}/stage/{cursor}")
    }
}

fn long_workflow(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    body: &str,
    url: &reqwest::Url,
    spec: &Value,
    state: &mut State,
) -> Result<()> {
    let name = spec["name"].as_str().unwrap();
    let sections = spec["sections"].as_array().unwrap();
    let cursor = state.events.len();
    let current = stage_path(name, cursor, sections.len());
    if method == "GET" && path == current {
        return reply(
            stream,
            200,
            "text/html; charset=utf-8",
            &render(spec, &state.events, ""),
            None,
        );
    }
    if cursor == sections.len() || path != stage_path(name, cursor + 1, sections.len()) {
        return reply(stream, 303, "text/plain", "", Some(&current));
    }
    let section = &sections[cursor];
    let alternatives = section["alternatives"].as_array().unwrap();
    let mut fields = json!({});
    let action = if method == "GET" && !alternatives.is_empty() {
        let query = query_values(url);
        let Some(index) = query["choice"]
            .as_str()
            .and_then(|s| s.parse::<usize>().ok())
        else {
            return reply(stream, 404, "text/plain", "not found", None);
        };
        let Some(choice) = alternatives.get(index) else {
            return reply(stream, 404, "text/plain", "not found", None);
        };
        choice.clone()
    } else if method == "POST" && url.query().is_none() && alternatives.is_empty() {
        let form = query_values(&reqwest::Url::parse(&format!("http://localhost/?{body}"))?);
        for (i, field) in section["fields"].as_array().unwrap().iter().enumerate() {
            let raw = form[format!("f{i}")].as_str().unwrap_or("");
            let options = field["options"].as_array().unwrap();
            let value = if field["checkbox"] == true {
                if raw == "on" { "on" } else { "off" }
            } else {
                raw
            };
            if field["checkbox"] != true
                && (value.trim().is_empty()
                    || (!options.is_empty() && !options.iter().any(|option| option == value)))
            {
                return reply(
                    stream,
                    200,
                    "text/html; charset=utf-8",
                    &render(spec, &state.events, "Complete each required field."),
                    None,
                );
            }
            fields[field["label"].as_str().unwrap()] = json!(value);
        }
        section["action"].clone()
    } else {
        return reply(stream, 303, "text/plain", "", Some(&current));
    };
    state.events.push(json!({"action":action,"fields":fields}));
    reply(
        stream,
        200,
        "text/html; charset=utf-8",
        &render(spec, &state.events, ""),
        None,
    )
}

fn escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

fn render(spec: &Value, records: &[Value], error: &str) -> String {
    let sections = spec["sections"].as_array().unwrap();
    let name = spec["name"].as_str().unwrap();
    let mut saved = Vec::new();
    for (section, record) in sections.iter().zip(records) {
        let details = section["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| {
                let label = field["label"].as_str().unwrap();
                format!(
                    "{label}: {}",
                    record["fields"][label].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if details.is_empty() {
            String::new()
        } else {
            format!(" — {details}")
        };
        saved.push(format!(
            "<li>{}</li>",
            escape(&format!(
                "{}: {}{suffix}",
                section["heading"].as_str().unwrap(),
                record["action"].as_str().unwrap()
            ))
        ));
    }
    let history = if saved.is_empty() {
        String::new()
    } else {
        format!(
            "<h2>Saved selections</h2><ol id=\"saved-selections\">{}</ol>",
            saved.join("\n")
        )
    };
    let content = if records.len() == sections.len() {
        format!(
            "<p id=\"status\">{} saved</p>{history}",
            escape(spec["title"].as_str().unwrap())
        )
    } else {
        let section = &sections[records.len()];
        let mut html = format!(
            "<h2>{}</h2><p>{}</p>",
            escape(section["heading"].as_str().unwrap()),
            escape(section["prompt"].as_str().unwrap())
        );
        if !error.is_empty() {
            html += &format!("<p role=\"alert\">{}</p>", escape(error));
        }
        let path = stage_path(name, records.len() + 1, sections.len());
        let alternatives = section["alternatives"].as_array().unwrap();
        if !alternatives.is_empty() {
            for (index, choice) in alternatives.iter().enumerate() {
                html += &format!(
                    "<p><a href=\"{path}?choice={index}\">{}</a></p>",
                    escape(choice.as_str().unwrap())
                );
            }
        } else {
            html += &format!("<form action=\"{path}\" method=\"post\">");
            for (index, field) in section["fields"].as_array().unwrap().iter().enumerate() {
                html += &format!(
                    "<p><label for=\"field-{index}\">{}</label> ",
                    escape(field["label"].as_str().unwrap())
                );
                let options = field["options"].as_array().unwrap();
                if field["checkbox"] == true {
                    html += &format!(
                        "<input type=\"checkbox\" id=\"field-{index}\" name=\"f{index}\">"
                    );
                } else if !options.is_empty() {
                    html += &format!(
                        "<select required id=\"field-{index}\" name=\"f{index}\"><option value=\"\">Choose an option</option>"
                    );
                    for option in options {
                        html += &format!("<option>{}</option>", escape(option.as_str().unwrap()));
                    }
                    html += "</select>";
                } else {
                    html += &format!(
                        "<input required id=\"field-{index}\" name=\"f{index}\" autocomplete=\"off\">"
                    );
                }
                html += "</p>";
            }
            html += &format!(
                "<button type=\"submit\">{}</button></form>",
                escape(section["action"].as_str().unwrap())
            );
        }
        html + &history
    };
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{}</title><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><style>body{{font:18px system-ui;max-width:800px;margin:28px auto;padding:0 18px}}input,button,select{{font:inherit}}p{{margin:.6em 0}}li{{margin:.2em 0}}</style><body><main><h1>{}</h1>{content}</main></body></html>",
        escape(spec["title"].as_str().unwrap()),
        escape(spec["title"].as_str().unwrap())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[test]
    fn product_native_baselines_preserve_controls_and_require_exact_effect_counts() {
        let client = local_client();
        for (name, variant, label, body, status, event, count) in [
            (
                "select",
                "native_sort_form",
                "Apply order",
                "sort=newest",
                "Sorted newest first",
                json!({"name":"sort","query":null,"order":"newest"}),
                1,
            ),
            (
                "counter",
                "native_counter_form",
                "Increase",
                "",
                "Count: 3",
                json!({"name":"increment","query":null,"order":null}),
                3,
            ),
        ] {
            let legacy = start(name).unwrap();
            let fixture = start_product(name).unwrap();
            assert_eq!(fixture.variant(), Some(variant));
            assert!(legacy.variant().is_none());
            assert_eq!(fixture.goal, legacy.goal);
            assert_eq!(fixture.max_steps, legacy.max_steps);
            assert_eq!(fixture.max_calls, legacy.max_calls);
            let get_page = |url: &str| client.get(url).send().unwrap().text().unwrap();
            let original = get_page(&legacy.url);
            let native = get_page(&fixture.url);
            assert!(original.contains("onclick=") && original.contains(label));
            assert!(
                native.contains(&format!(r#"<form action="/{name}/" method="post">"#))
                    && native.contains(label)
                    && !native.contains("onclick=")
            );
            assert!(!fixture.verify().unwrap());
            let post = || client.post(&fixture.url).body(body).send().unwrap();
            for index in 1..=count {
                assert_eq!(post().status(), 200);
                assert_eq!(fixture.verify().unwrap(), index == count);
            }
            assert!(get_page(&fixture.url).contains(status));
            assert_eq!(
                fixture.oracle().unwrap()["observed"],
                json!(vec![event; count])
            );
            assert_eq!(post().status(), 200);
            assert!(!fixture.verify().unwrap());
        }
    }

    #[test]
    fn product_sort_rejects_oldest_oldest_newest_with_a_correct_final_page() {
        let fixture = start_product("select").unwrap();
        let client = local_client();
        for order in ["oldest", "oldest", "newest"] {
            assert_eq!(
                client
                    .post(&fixture.url)
                    .body(format!("sort={order}"))
                    .send()
                    .unwrap()
                    .status(),
                200
            );
        }
        let page = client.get(&fixture.url).send().unwrap().text().unwrap();
        assert!(page.contains("Sorted newest first"));
        let oracle = fixture.oracle().unwrap();
        assert_eq!(oracle["success"], false);
        assert_eq!(
            oracle["observed"],
            json!([
                {"name":"sort","query":null,"order":"oldest"},
                {"name":"sort","query":null,"order":"oldest"},
                {"name":"sort","query":null,"order":"newest"}
            ])
        );
    }

    #[test]
    fn product_search_requires_one_exact_event_and_preserves_the_standalone_goal() {
        let client = local_client();
        for product in [false, true] {
            let fixture = if product {
                start_product("search").unwrap()
            } else {
                start("search").unwrap()
            };
            assert!(!fixture.verify().unwrap());
            for index in 1..=2 {
                assert_eq!(
                    client
                        .post(format!("{}event", fixture.url))
                        .json(&json!({"name":"search","query":"orbital mechanics"}))
                        .send()
                        .unwrap()
                        .status(),
                    200
                );
                assert_eq!(fixture.verify().unwrap(), !product || index == 1);
            }
            assert_eq!(
                fixture.oracle().unwrap()["observed"],
                json!([
                    {"name":"search","query":"orbital mechanics","order":null},
                    {"name":"search","query":"orbital mechanics","order":null}
                ])
            );
        }
    }

    #[test]
    fn product_navigation_requires_one_visit_and_preserves_the_standalone_goal() {
        let client = local_client();
        for product in [false, true] {
            let fixture = if product {
                start_product("navigate").unwrap()
            } else {
                start("navigate").unwrap()
            };
            assert!(!fixture.verify().unwrap());
            for index in 1..=2 {
                let response = client
                    .get(format!("{}details", fixture.url))
                    .send()
                    .unwrap();
                assert!(
                    response
                        .text()
                        .unwrap()
                        .contains("Observatory details opened")
                );
                assert_eq!(fixture.verify().unwrap(), !product || index == 1);
            }
            assert_eq!(fixture.oracle().unwrap()["details_visits"], 2);
        }
    }

    #[test]
    fn product_loading_form_begins_loading_on_get_and_records_one_query() {
        let client = local_client();
        let fixture = start_product("loading_overlay").unwrap();
        let legacy = start("loading_overlay").unwrap();
        assert_eq!(fixture.variant(), Some("auto_loading_service_form"));
        assert_eq!(fixture.goal, legacy.goal);
        assert_eq!(fixture.values, legacy.values);
        let before = client.get(&fixture.url).send().unwrap().text().unwrap();
        assert!(before.contains(r#"id="overlay" role="status">Loading services"#));
        assert!(before.contains(r#"action="/loading_overlay/" method="post" hidden"#));
        assert!(before.contains("}, 500);"));
        assert!(!fixture.verify().unwrap());
        let submit = || {
            client
                .post(&fixture.url)
                .body("query=climate")
                .send()
                .unwrap()
        };
        let after = submit();
        assert_eq!(after.url().as_str(), fixture.url);
        assert!(
            after
                .text()
                .unwrap()
                .contains(r#"<p id="status">Services for climate</p>"#)
        );
        assert!(fixture.verify().unwrap());
        assert_eq!(
            fixture.oracle().unwrap()["observed"],
            json!([{"name":"services","data":{"query":"climate"}}])
        );
        assert_eq!(submit().status(), 200);
        assert!(!fixture.verify().unwrap());
    }

    #[test]
    fn settlement_fixtures_preserve_the_frozen_matrix_and_bind_their_delay() {
        for name in [
            "counter",
            "autocomplete",
            "delayed_menu",
            "loading_overlay",
            "background_stream",
        ] {
            for delay_ms in [0, 50, 150, 250, 750] {
                let fixture = start_settle(name, Duration::from_millis(delay_ms)).unwrap();
                assert!(!fixture.verify().unwrap());
                let response = local_client().get(&fixture.url).send().unwrap();
                assert_eq!(response.status(), 200);
                let page = response.text().unwrap();
                assert!(page.contains(&format!("const delay = {delay_ms};")));
                assert!(!page.contains("__CONTENT__"));
                assert!(!page.contains("__SCENARIO__"));
                assert!(!page.contains("__DELAY__"));
            }
        }
        assert_eq!(names().len(), 21);
        assert!(start_settle("unknown", Duration::ZERO).is_err());
        assert!(start_settle("counter", Duration::from_secs(6)).is_err());
    }

    #[test]
    fn settlement_oracles_require_the_exact_effect_sequence() {
        let client = local_client();
        for name in [
            "counter",
            "autocomplete",
            "delayed_menu",
            "loading_overlay",
            "background_stream",
        ] {
            let fixture = start_settle(name, Duration::ZERO).unwrap();
            let requests = match name {
                "counter" | "background_stream" => {
                    vec![("increment", ""), ("increment", ""), ("increment", "")]
                }
                "autocomplete" => vec![("select", "q=orbital")],
                "delayed_menu" => vec![("open", ""), ("science", "")],
                "loading_overlay" => vec![("load", ""), ("confirm", "")],
                _ => unreachable!(),
            };
            for (index, (path, body)) in requests.iter().enumerate() {
                let request = if *path == "science" {
                    client.get(format!("{}{path}", fixture.url))
                } else {
                    client.post(format!("{}{path}", fixture.url)).body(*body)
                };
                assert_eq!(request.send().unwrap().status(), 200);
                assert_eq!(fixture.verify().unwrap(), index + 1 == requests.len());
            }
            assert_eq!(
                fixture.oracle().unwrap()["observed"],
                fixture.spec["expected_events"]
            );
            let (path, body) = requests[0];
            assert_eq!(
                client
                    .post(format!("{}{path}", fixture.url))
                    .body(body)
                    .send()
                    .unwrap()
                    .status(),
                200
            );
            assert!(!fixture.verify().unwrap());
        }
    }

    #[test]
    fn settlement_stream_does_not_block_effects_or_fixture_cleanup() {
        let fixture = start_settle("background_stream", Duration::ZERO).unwrap();
        let url = reqwest::Url::parse(&fixture.url).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        write!(
            stream,
            "GET {}stream HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            url.path()
        )
        .unwrap();
        let mut first = Vec::new();
        while !first.windows(4).any(|part| part == b"\r\n\r\n") {
            let mut chunk = [0u8; 512];
            let size = stream.read(&mut chunk).unwrap();
            assert!(size > 0 && first.len() < 4096);
            first.extend_from_slice(&chunk[..size]);
        }
        assert!(
            std::str::from_utf8(&first)
                .unwrap()
                .contains("text/event-stream")
        );
        let response = local_client()
            .post(format!("{}increment", fixture.url))
            .send()
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(fixture.oracle().unwrap()["counter"], 1);
        let started = std::time::Instant::now();
        drop(fixture);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn all_frozen_cases_have_budgets_and_checks() {
        assert_eq!(names().len(), 21);
        for name in names() {
            let fixture = start(&name).unwrap();
            assert!(!fixture.goal.is_empty());
            assert!(!fixture.checks.as_array().unwrap().is_empty());
            assert!(fixture.max_steps > 0 && fixture.max_calls > 0);
            assert!(fixture.timeout_seconds > 0 && fixture.max_input_bytes > 0);
            assert!(fixture.values.is_object());
            if name == PUBLIC_CASE {
                assert_eq!(fixture.url, PUBLIC_START_URL);
                assert_eq!(fixture.goal, PUBLIC_GOAL);
                assert_eq!(
                    fixture.checks,
                    json!([{"type":"url_equals","value":PUBLIC_DESTINATION_URL}])
                );
            } else {
                assert!(!fixture.verify().unwrap());
                let response = local_client().get(&fixture.url).send().unwrap();
                assert_eq!(response.status(), 200);
                assert!(response.text().unwrap().contains("<!doctype html>"));
            }
        }
    }

    #[test]
    fn idle_browser_connection_cannot_block_search_acknowledgement() {
        let fixture = start("search").unwrap();
        let url = reqwest::Url::parse(&fixture.url).unwrap();
        let idle = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        thread::sleep(Duration::from_millis(30));
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(1))
            .build()
            .unwrap();
        let response = client
            .post(format!("{}event", fixture.url))
            .json(&json!({"name":"search","query":"orbital mechanics"}))
            .send();
        drop(idle);
        let response =
            response.expect("idle speculative browser socket must not delay a submitted form");
        assert_eq!(response.status(), 200);
        assert!(fixture.verify().unwrap());
    }

    #[test]
    fn form_request_survives_delayed_header_and_body_delivery() {
        let fixture = start("search").unwrap();
        let url = reqwest::Url::parse(&fixture.url).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .write_all(b"POST /search/event HTTP/1.1\r\nHost:")
            .unwrap();
        thread::sleep(Duration::from_millis(40));
        let body = r#"{"name":"search","query":"orbital mechanics"}"#;
        write!(
            stream,
            " 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        thread::sleep(Duration::from_millis(40));
        stream.write_all(body.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply:?}");
        assert!(fixture.verify().unwrap());
    }

    #[test]
    fn baseline_counter_requires_exactly_three_recorded_clicks() {
        let fixture = start("counter").unwrap();
        let client = local_client();
        for n in 1..=4 {
            let response = client
                .post(format!("{}event", fixture.url))
                .json(&json!({"name":"increment"}))
                .send()
                .unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(fixture.verify().unwrap(), n == 3);
        }
    }

    #[test]
    fn long_workflow_records_browser_values_and_blocks_guessed_receipts() {
        let fixture = start("exhibit_planner").unwrap();
        let response = local_client()
            .get(format!("{}summary", fixture.url))
            .send()
            .unwrap();
        assert_eq!(response.url().as_str(), fixture.url);
        assert!(!fixture.verify().unwrap());
        let client = local_client();
        let response = client
            .post(format!("{}stage/1", fixture.url))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body("f0=Bristol&f1=Spring")
            .send()
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            fixture.oracle().unwrap()["observed"],
            json!([{
                "action":"Explore exhibitions","fields":{"Museum city":"Bristol","Season":"Spring"}
            }])
        );
        assert!(!fixture.verify().unwrap());
    }

    #[test]
    fn hotel_oracle_accepts_filter_order_and_rejects_duplicate_effects() {
        let fixture = start("hotel").unwrap();
        let expected = fixture.spec["expected_events"].as_array().unwrap();
        {
            let mut state = fixture.state.lock().unwrap();
            state.events = vec![
                expected[2].clone(),
                expected[0].clone(),
                expected[1].clone(),
                expected[3].clone(),
            ];
        }
        assert!(fixture.verify().unwrap());
        fixture
            .state
            .lock()
            .unwrap()
            .events
            .push(expected[3].clone());
        assert!(!fixture.verify().unwrap());
    }

    #[test]
    fn every_long_workflow_preserves_exact_section_records() {
        for name in names() {
            let fixture = start(&name).unwrap();
            if fixture.spec["kind"] != "long" {
                continue;
            }
            let client = local_client();
            let sections = fixture.spec["sections"].as_array().unwrap();
            for (cursor, section) in sections.iter().enumerate() {
                let path = stage_path(&name, cursor + 1, sections.len());
                let mut destination = reqwest::Url::parse(&fixture.url).unwrap();
                destination.set_path(&path);
                let alternatives = section["alternatives"].as_array().unwrap();
                let response = if alternatives.is_empty() {
                    let mut encoded = reqwest::Url::parse("http://localhost/").unwrap();
                    for (index, field) in section["fields"].as_array().unwrap().iter().enumerate() {
                        encoded
                            .query_pairs_mut()
                            .append_pair(&format!("f{index}"), field["expected"].as_str().unwrap());
                    }
                    client
                        .post(destination)
                        .header("Content-Type", "application/x-www-form-urlencoded")
                        .body(encoded.query().unwrap_or("").to_owned())
                        .send()
                        .unwrap()
                } else {
                    let index = alternatives
                        .iter()
                        .position(|value| value == &section["action"])
                        .unwrap();
                    destination
                        .query_pairs_mut()
                        .append_pair("choice", &index.to_string());
                    client.get(destination).send().unwrap()
                };
                assert_eq!(response.status(), 200, "{name} section {cursor}");
                let page = response.text().unwrap();
                assert!(page.contains("saved-selections"));
            }
            assert!(fixture.verify().unwrap(), "{name}");
            assert_eq!(
                fixture.oracle().unwrap()["observed"],
                fixture.spec["expected_events"]
            );
        }
    }
}
