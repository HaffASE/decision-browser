mod find_after_action;
mod scroll_wait;

use super::{Client, chrome_executable};
use decision_browser_rust_cdp::matrix_fixtures;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod action_batches_mcp;

struct Loopback {
    url: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Loopback {
    fn serve(mut respond: impl FnMut(&str, &[u8]) -> (String, String) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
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
                    Err(error) => panic!("test server accept failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_millis(250)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut first = String::new();
                if reader.read_line(&mut first).unwrap_or_default() == 0 {
                    continue;
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or_default() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse::<usize>().unwrap();
                            assert!(length <= 1024 * 1024);
                        }
                        assert_ne!(name.to_ascii_lowercase(), "authorization");
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let (content_type, body) = respond(&path, &body);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            url,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Loopback {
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

struct Adapter {
    server: Loopback,
    decisions: Arc<Mutex<Vec<Value>>>,
}

impl Adapter {
    fn new(mut choose: impl FnMut(&[(String, String)]) -> usize + Send + 'static) -> Self {
        Self::with_request(move |_, options| choose(options))
    }

    fn with_request(
        mut choose: impl FnMut(&Value, &[(String, String)]) -> usize + Send + 'static,
    ) -> Self {
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&decisions);
        let server = Loopback::serve(move |path, body| {
            assert_eq!(path, "/v1/systemone");
            let request: Value = serde_json::from_slice(body).unwrap();
            let choices = request["questions"]["action"]["criteria"]
                .as_object()
                .unwrap();
            let options = choices
                .iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap().to_owned()))
                .collect::<Vec<_>>();
            let index = choose(&request, &options);
            assert!(index < options.len(), "{options:?}");
            let key = &options[index].0;
            recorded.lock().unwrap().push(json!({
                "request": request,
                "selected": options[index].1,
            }));
            let probabilities = choices
                .keys()
                .map(|item| (item.clone(), json!(if item == key { 1.0 } else { 0.0 })))
                .collect::<serde_json::Map<_, _>>();
            (
                "application/json".to_owned(),
                json!({
                    "model":"nimble-latest", "usage":{"input_tokens":1,"output_tokens":1},
                    "answers":{"action":{"type":"choice","choice":key,"confidence":1,
                        "probabilities":probabilities}}
                })
                .to_string(),
            )
        });
        Self { server, decisions }
    }

    fn priorities(priorities: Vec<&'static str>) -> Self {
        let mut used = HashSet::new();
        Self::new(move |options| {
            for prefix in &priorities {
                if !used.contains(prefix)
                    && let Some(index) = options
                        .iter()
                        .position(|(_, label)| label.starts_with(prefix))
                {
                    used.insert(*prefix);
                    return index;
                }
            }
            options
                .iter()
                .position(|(_, label)| label.starts_with("DONE"))
                .unwrap()
        })
    }

    fn client(&self) -> Client {
        self.client_with_tmpdir(None)
    }

    fn client_with_tmpdir(&self, temp: Option<&std::path::Path>) -> Client {
        self.client_with_text(temp, None)
    }

    fn client_with_text(&self, temp: Option<&std::path::Path>, text: Option<&str>) -> Client {
        self.configured_client(temp, text, None)
    }

    fn configured_client(
        &self,
        temp: Option<&std::path::Path>,
        text: Option<&str>,
        batches: Option<&str>,
    ) -> Client {
        let binary = std::env::var_os("T15_TEST_DECISION_BROWSER")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_BIN_EXE_decision-browser")));
        assert!(binary.is_absolute() && binary.is_file(), "{binary:?}");
        let mut command = Command::new(binary);
        command
            .args(["serve", "--admission", "task_scope"])
            .env_clear()
            .env("DECISION_BROWSER_PROVIDER", "local")
            .env(
                "DECISION_BROWSER_ENDPOINT",
                format!("{}/v1/systemone", self.server.url),
            )
            .env("DECISION_BROWSER_MODEL", "nimble-latest")
            .env("DECISION_BROWSER_CHROME", chrome_executable());
        if let Some(mode) = batches {
            command.env("DECISION_BROWSER_ACTION_BATCHES", mode);
        }
        if let Some(temp) = temp {
            command.env("TMPDIR", temp);
        }
        if let Some(endpoint) = text {
            command
                .env("DECISION_BROWSER_TEXT_ENDPOINT", endpoint)
                .env("DECISION_BROWSER_TEXT_MODEL", "local-text");
        }
        Client::spawn(command, json!({"elicitation":{"form":{}}}))
    }
}

struct Run {
    initial: Value,
    result: Value,
    scopes: Vec<Value>,
    forms: Vec<Value>,
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_completes_ready_requested_form_after_premature_done() {
    let fixture = matrix_fixtures::start("profile_form").unwrap();
    let adapter = Adapter::priorities(vec![
        "Fill \"Full name\"",
        "Fill \"Email\"",
        "Select \"Express\"",
    ]);
    let mut client = adapter.client();
    let mut request = request(&fixture);
    request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    let result = run(&mut client, request, &[]);
    let oracle = fixture.oracle().unwrap();
    if let Some(directory) = std::env::var_os("T15_TEST_PROFILE_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        assert!(directory.is_absolute());
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("profile.json"),
            serde_json::to_vec_pretty(&json!({"result":result.result,"initial":result.initial,
                "oracle":oracle,"decisions":*adapter.decisions.lock().unwrap(),
                "forms":result.forms,"scopes":result.scopes}))
            .unwrap(),
        )
        .unwrap();
    }
    assert_verified(&mut client, &result);
    assert_eq!(result.result["usage"]["steps"], 4);
    assert_eq!(result.result["usage"]["calls"], 4);
    assert_rule_count(&result.result, "explicit_form_completion", 1);
    assert!(result.scopes.is_empty());
    assert_eq!(oracle["success"], true);
    assert_eq!(oracle["observed"], oracle["expected"]);
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 1);
    let choices = adapter.decisions.lock().unwrap();
    assert_eq!(choices.len(), 4);
    assert!(
        choices.last().unwrap()["selected"]
            .as_str()
            .unwrap()
            .starts_with("DONE")
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_does_not_submit_when_completed_during_provider_call() {
    profile_completed_during_provider_call(true);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_ordinary_done_still_verifies_without_form_continuation() {
    profile_completed_during_provider_call(false);
}

fn profile_completed_during_provider_call(automatic_completion: bool) {
    let fixture = matrix_fixtures::start("profile_form").unwrap();
    let temporary = std::env::temp_dir().join(format!(
        "t15-profile-completed-{}-{automatic_completion}",
        std::process::id()
    ));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = fixture.url.clone();
    let expected = fixture
        .checks
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["target"] == "#status")
        .unwrap()["value"]
        .clone();
    let mut call = 0;
    let adapter = Adapter::new(move |options| {
        let prefix = match call {
            0 => "Fill \"Full name\"",
            1 => "Fill \"Email\"",
            2 => "Select \"Express\"",
            _ => "DONE",
        };
        if call == 3 {
            evaluate_owned_chrome(
                &profile,
                &url,
                &format!(
                    "(() => {{ document.querySelector('#status').textContent={expected}; return true; }})()"
                ),
            );
        }
        call += 1;
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = request(&fixture);
    request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    if !automatic_completion {
        request["goal"] = json!(
            "Fill the supplied profile fields, select Express delivery, then stop when the profile is confirmed."
        );
    }
    let result = run(&mut client, request, &[]);
    assert_verified(&mut client, &result);
    assert_eq!(result.result["usage"]["steps"], 3);
    assert_eq!(result.result["usage"]["calls"], 4);
    assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));
    assert!(decisions_for_rule(&result.result, "explicit_form_completion").is_empty());
    assert!(result.scopes.is_empty());
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_done_rejects_oversized_fresh_observation_without_submission() {
    let fixture = matrix_fixtures::start("profile_form").unwrap();
    let temporary =
        std::env::temp_dir().join(format!("t15-profile-oversized-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = fixture.url.clone();
    let mut call = 0;
    let adapter = Adapter::new(move |options| {
        let prefix = match call {
            0 => "Fill \"Full name\"",
            1 => "Fill \"Email\"",
            2 => "Select \"Express\"",
            _ => "DONE",
        };
        if call == 3 {
            evaluate_owned_chrome(
                &profile,
                &url,
                r#"(() => {
                const controls = [...document.querySelector('#profile').elements];
                const status = document.querySelector('#status').textContent;
                const nodes = document.createDocumentFragment();
                for (let i = 0; i < 10001; i++) nodes.append(document.createElement('span'));
                document.body.append(nodes);
                return controls.every(control => control.isConnected)
                    && document.querySelector('#status').textContent === status;
            })()"#,
            );
        }
        call += 1;
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = request(&fixture);
    request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    let result = run(&mut client, request, &[]);
    let observed = fixture.oracle().unwrap()["observed"].clone();
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    assert_eq!(
        observed,
        json!([]),
        "unexpected submission: {}",
        result.result
    );
    assert_eq!(
        result.result["reason"], "observation_limit",
        "{}",
        result.result
    );
    assert_eq!(result.result["usage"]["steps"], 3);
    assert_eq!(result.result["usage"]["calls"], 4);
    assert!(result.result["artifact_ids"].as_array().unwrap().is_empty());
    assert!(decisions_for_rule(&result.result, "explicit_form_completion").is_empty());
    assert!(result.scopes.is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_done_rejects_changed_form_state_during_provider_call() {
    let fixture = matrix_fixtures::start("profile_form").unwrap();
    let temporary =
        std::env::temp_dir().join(format!("t15-profile-form-state-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = fixture.url.clone();
    let mut call = 0;
    let adapter = Adapter::new(move |options| {
        let prefix = match call {
            0 => "Fill \"Full name\"",
            1 => "Fill \"Email\"",
            2 => "Select \"Express\"",
            _ => "DONE",
        };
        if call == 3 {
            evaluate_owned_chrome(
                &profile,
                &url,
                r#"(() => {
                const controls = [...document.querySelector('#profile').elements];
                const status = document.querySelector('#status').textContent;
                const newsletter = document.createElement('input');
                newsletter.type = 'checkbox';
                newsletter.name = 'newsletter';
                newsletter.value = 'yes';
                newsletter.defaultChecked = true;
                newsletter.checked = true;
                newsletter.hidden = true;
                newsletter.style.cssText = 'position:fixed;left:-10000px';
                newsletter.setAttribute('form', 'profile');
                document.body.append(newsletter);
                return controls.every(control => control.isConnected)
                    && newsletter.form === document.querySelector('#profile')
                    && new FormData(newsletter.form).get('newsletter') === 'yes'
                    && document.querySelector('#status').textContent === status;
            })()"#,
            );
        }
        call += 1;
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = request(&fixture);
    request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    let result = run(&mut client, request, &[]);
    let observed = fixture.oracle().unwrap()["observed"].clone();
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    assert_eq!(
        observed,
        json!([]),
        "unexpected submission: {}",
        result.result
    );
    assert_ne!(result.result["terminal"], "verified", "{}", result.result);
    assert_eq!(result.result["usage"]["steps"], 3);
    assert!(result.result["usage"]["calls"].as_u64().unwrap() >= 4);
    assert!(result.result["artifact_ids"].as_array().unwrap().is_empty());
    assert!(decisions_for_rule(&result.result, "explicit_form_completion").is_empty());
    assert!(result.scopes.is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_model_submit_waits_for_requested_delivery() {
    let fixture = matrix_fixtures::start("profile_form").unwrap();
    // Prefer any offered submit over changing Delivery: a valid default must
    // not be mistaken for the explicitly requested option.
    let adapter = Adapter::new(|options| {
        [
            "Submit ",
            "Fill \"Full name\"",
            "Fill \"Email\"",
            "Select \"Express\"",
            "DONE",
        ]
        .iter()
        .find_map(|prefix| {
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
        })
        .unwrap()
    });
    let mut client = adapter.client();
    let mut request = request(&fixture);
    request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    let result = run(&mut client, request, &[]);
    assert_verified(&mut client, &result);
    assert_eq!(result.result["usage"]["steps"], 4);
    assert_eq!(result.result["usage"]["calls"], 4);
    assert!(result.scopes.is_empty());
    let oracle = fixture.oracle().unwrap();
    assert_eq!(oracle["success"], true);
    assert_eq!(oracle["observed"], oracle["expected"]);
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 1);
    let choices = adapter.decisions.lock().unwrap();
    assert_eq!(choices.len(), 4);
    assert!(
        choices[2]["selected"]
            .as_str()
            .unwrap()
            .starts_with("Select \"Express\"")
    );
    assert!(
        choices[3]["selected"]
            .as_str()
            .unwrap()
            .starts_with("Submit \"Confirm profile\"")
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_profile_revalidates_ready_form_without_replaying_stale_submission() {
    for (name, mutation) in [
        (
            "value",
            "document.querySelector('#delivery').value='standard'",
        ),
        (
            "control",
            "{const field=document.querySelector('#email');field.replaceWith(field.cloneNode(true))}",
        ),
        (
            "owner",
            "{const form=document.createElement('form');document.body.append(form);form.append(document.querySelector('#profile button'))}",
        ),
    ] {
        let fixture = matrix_fixtures::start("profile_form").unwrap();
        let temporary =
            std::env::temp_dir().join(format!("t15-profile-{}-{name}", std::process::id()));
        std::fs::create_dir(&temporary).unwrap();
        let profile = temporary.clone();
        let url = fixture.url.clone();
        let mut call = 0;
        let adapter = Adapter::new(move |options| {
            let prefix = match call {
                0 => "Fill \"Full name\"",
                1 => "Fill \"Email\"",
                2 => "Select \"Express\"",
                _ => "DONE",
            };
            if call == 3 {
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    &format!("(() => {{ {mutation}; return true; }})()"),
                );
            }
            call += 1;
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
                .unwrap()
        });
        let mut client = adapter.client_with_tmpdir(Some(&temporary));
        let mut request = request(&fixture);
        request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
        let result = run(&mut client, request, &[]);
        let oracle = fixture.oracle().unwrap();
        if let Some(directory) = std::env::var_os("T15_TEST_PROFILE_EVIDENCE_DIR") {
            let directory = std::path::PathBuf::from(directory);
            assert!(directory.is_absolute());
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(
                directory.join(format!("stale-{name}.json")),
                serde_json::to_vec_pretty(&json!({"result":result.result,"initial":result.initial,
                    "oracle":oracle,"decisions":*adapter.decisions.lock().unwrap(),
                    "forms":result.forms,"scopes":result.scopes}))
                .unwrap(),
            )
            .unwrap();
        }
        assert_ne!(
            result.result["terminal"], "verified",
            "{name}: {}",
            result.result
        );
        assert!(result.result["artifact_ids"].as_array().unwrap().is_empty());
        assert_eq!(oracle["observed"], json!([]), "{name}: {oracle}");
        assert_eq!(
            result.result["usage"]["steps"], 3,
            "{name}: {}",
            result.result
        );
        assert!(result.result["usage"]["calls"].as_u64().unwrap() >= 4);
        assert!(
            decisions_for_rule(&result.result, "explicit_form_completion").is_empty(),
            "{name}: {}",
            result.result
        );
        assert!(result.scopes.is_empty());
        drop(client);
        std::fs::remove_dir_all(temporary).unwrap();
    }
}

fn run(client: &mut Client, request: Value, expected: &[&str]) -> Run {
    run_answering(client, request, |scope, index| {
        assert!(index < expected.len(), "unexpected proposal: {scope}");
        assert!(
            scope["description"]
                .as_str()
                .unwrap()
                .starts_with(expected[index]),
            "{scope}"
        );
        json!({"action":"accept","content":{"reviewed":true}})
    })
}

fn run_answering(
    client: &mut Client,
    request: Value,
    mut answer: impl FnMut(&Value, usize) -> Value,
) -> Run {
    run_with_form(client, request, |client, scope, index, form| {
        let decision = answer(scope, index);
        client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":decision}));
        client.receive()
    })
}

fn run_with_form(
    client: &mut Client,
    request: Value,
    mut respond: impl FnMut(&mut Client, &Value, usize, &Value) -> Value,
) -> Run {
    let confirmed = request["require_confirmation"] == true;
    let response = client.tool("start_task", json!({"request":request}));
    assert_ne!(response["result"]["isError"], true, "{response}");
    let mut snapshot = response["result"]["structuredContent"].clone();
    let initial = snapshot.clone();
    let run_id = snapshot["result"]["run_id"].clone();
    let mut scopes = Vec::new();
    let mut forms = Vec::new();
    let mut proposals = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        assert_eq!(snapshot["result"]["run_id"], run_id);
        if snapshot["pending_proposal"].is_object() {
            let scope = snapshot["pending_proposal"].clone();
            if confirmed && scopes.is_empty() {
                assert_eq!(scope["kind"], "alpha", "{scope}");
            } else {
                assert_eq!(scope["kind"], "beta", "{scope}");
                assert_eq!(scope["classification"], "unresolved", "{scope}");
            }
            assert_eq!(scope["run_id"], run_id);
            assert!(proposals.insert(scope["proposal_id"].as_str().unwrap().to_owned()));
            let proposal_index = scopes.len();
            client.send(json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{"name":"present_admission","arguments":{
                    "run_id":run_id,"proposal_id":scope["proposal_id"],"digest":scope["digest"]}}}));
            let form = client.receive();
            assert_eq!(form["method"], "elicitation/create", "{form}");
            assert!(
                form["params"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(scope["digest"].as_str().unwrap())
            );
            let presented = respond(client, &scope, proposal_index, &form);
            scopes.push(scope);
            forms.push(form);
            assert_eq!(presented["id"], 3, "{presented}");
            // The worker can finish first and resolve the presentation without
            // a snapshot. Read the authoritative task state via get_task below.
        } else {
            let terminal = snapshot["result"]["terminal"]
                .as_str()
                .unwrap_or_else(|| panic!("missing task result: {snapshot}"));
            if !matches!(terminal, "queued" | "running" | "awaiting_human_admission")
                && snapshot["result"]["timings"]["total"].is_number()
            {
                return Run {
                    initial,
                    result: snapshot["result"].clone(),
                    scopes,
                    forms,
                };
            }
        }
        assert!(Instant::now() < deadline, "task did not settle: {snapshot}");
        thread::sleep(Duration::from_millis(10));
        let current = client.tool("get_task", json!({"run_id":run_id}));
        assert_ne!(current["result"]["isError"], true, "{current}");
        snapshot = current["result"]["structuredContent"].clone();
    }
}

fn request(fixture: &matrix_fixtures::Fixture) -> Value {
    let checks = fixture
        .checks
        .as_array()
        .unwrap()
        .iter()
        .map(|check| {
            let kind = match check["type"].as_str().unwrap() {
                "text_equals" => "text",
                "url_equals" => "route",
                "value_equals" => "value",
                other => panic!("unsupported fixture check: {other}"),
            };
            let mut mapped = json!({"kind":kind,"expected":check["value"]});
            if kind != "route" {
                mapped["target"] = check["target"].clone();
            }
            mapped
        })
        .collect::<Vec<_>>();
    json!({
        "goal":fixture.goal, "start_url":fixture.url, "mode":"isolated",
        "values":fixture.values, "checks":checks, "privacy":{"send_images":false},
        "limits":{"max_seconds":25,"max_steps":fixture.max_steps,
            "max_provider_calls":fixture.max_calls,"max_input_bytes":fixture.max_input_bytes}
    })
}

fn assert_verified(client: &mut Client, run: &Run) {
    assert_eq!(run.result["terminal"], "verified", "{}", run.result);
    assert_eq!(run.result["functional"], "verified", "{}", run.result);
    assert!(!run.result["artifact_ids"].as_array().unwrap().is_empty());
    let bytes = super::artifact_bytes(client, &run.result, "structured", 128);
    assert!(!bytes.is_empty());
    assert_evidence_schema(&run.result);
}

fn assert_evidence_schema(result: &Value) {
    let evidence = result["evidence"].as_array().unwrap();
    let schemas = decision_browser_rust_cdp::tool_contracts::tools();
    for name in ["start_task", "get_task", "cancel_task", "present_admission"] {
        let tool = schemas.iter().find(|tool| tool["name"] == name).unwrap();
        let schema = &tool["outputSchema"]["$defs"]["TaskResult"]["properties"]["evidence"];
        assert_eq!(schema["type"], "array");
        assert_eq!(schema["items"]["type"], "string");
        assert_eq!(schema["maxItems"], 32);
        assert!(
            evidence.len() <= schema["maxItems"].as_u64().unwrap() as usize,
            "{name}: {result}"
        );
        assert!(evidence.iter().all(Value::is_string), "{name}: {result}");
    }
}

fn evidence_records(result: &Value) -> Vec<String> {
    let evidence = result["evidence"].as_array().unwrap();
    let bundles = evidence
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|record| record.strip_prefix("evidence_records:v1="))
        .collect::<Vec<_>>();
    assert!(bundles.len() <= 1, "duplicate evidence bundles: {result}");
    if let Some(bundle) = bundles.first() {
        serde_json::from_str(bundle).unwrap()
    } else {
        evidence
            .iter()
            .map(|line| line.as_str().unwrap().to_owned())
            .collect()
    }
}

fn trace_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name.rsplit(':').next() == Some(key)).then_some(value)
    })
}

fn decisions_for_rule(result: &Value, rule: &str) -> Vec<String> {
    evidence_records(result)
        .into_iter()
        .filter(|line| line.starts_with("decision:") && trace_field(line, "rule") == Some(rule))
        .collect()
}

fn assert_rule_count(result: &Value, rule: &str, count: usize) {
    let records = evidence_records(result);
    let decisions = decisions_for_rule(result, rule);
    assert_eq!(decisions.len(), count, "{result}");
    for decision in decisions {
        let ordinal = trace_field(&decision, "ordinal").unwrap();
        let snapshot = trace_field(&decision, "snapshot").unwrap();
        let source_snapshot = snapshot.parse::<u64>().unwrap();
        let lifecycle = records
            .iter()
            .map(String::as_str)
            .filter(|line| {
                line.starts_with("action_trace:") && trace_field(line, "decision") == Some(ordinal)
            })
            .collect::<Vec<_>>();
        let stage = |name, status| {
            lifecycle
                .iter()
                .copied()
                .find(|line| {
                    trace_field(line, "stage") == Some(name)
                        && trace_field(line, "status") == Some(status)
                })
                .unwrap_or_else(|| panic!("missing {name}/{status} for {decision}: {result}"))
        };
        let proposal = stage("proposal", "admitted");
        let correlation = trace_field(proposal, "proposal").unwrap();
        assert_eq!(trace_field(proposal, "ordinal"), Some(ordinal));
        assert_eq!(trace_field(proposal, "snapshot"), Some(snapshot));
        let revalidation = if rule == "explicit_search" {
            vec![
                stage("revalidation", "started"),
                stage("revalidation", "passed"),
            ]
        } else {
            vec![stage("revalidation", "live_guard_required")]
        };
        for line in revalidation
            .into_iter()
            .chain([stage("dispatch", "started"), stage("dispatch", "completed")])
        {
            assert_eq!(trace_field(line, "proposal"), Some(correlation), "{line}");
            assert_eq!(trace_field(line, "ordinal"), Some(ordinal), "{line}");
            assert_eq!(trace_field(line, "snapshot"), Some(snapshot), "{line}");
        }
        let observed = stage("observation", "received");
        assert_eq!(trace_field(observed, "proposal"), Some(correlation));
        assert_eq!(trace_field(observed, "ordinal"), Some(ordinal));
        assert!(
            trace_field(observed, "snapshot")
                .unwrap()
                .parse::<u64>()
                .unwrap()
                > source_snapshot
        );
    }
}

fn inspect_owned_chrome(directory: &std::path::Path, page_url: &str, expression: &str) -> Value {
    use std::net::TcpStream;
    use tungstenite::Message;
    let port_file = std::fs::read_dir(directory)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path().join("DevToolsActivePort");
            path.is_file().then_some(path)
        })
        .next()
        .expect("owned Chrome profile endpoint");
    let endpoint = std::fs::read_to_string(port_file).unwrap();
    let mut lines = endpoint.lines();
    let port: u16 = lines.next().unwrap().parse().unwrap();
    let websocket = format!("ws://127.0.0.1:{port}{}", lines.next().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut socket, _) = tungstenite::client(websocket, stream).unwrap();
    fn call(socket: &mut tungstenite::WebSocket<TcpStream>, request: Value) -> Value {
        let id = request["id"].clone();
        socket
            .send(Message::Text(request.to_string().into()))
            .unwrap();
        loop {
            if let Message::Text(text) = socket.read().unwrap() {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["id"] == id {
                    assert!(message.get("error").is_none(), "{message}");
                    return message["result"].clone();
                }
            }
        }
    }
    let inventory = call(&mut socket, json!({"id":1,"method":"Target.getTargets"}));
    let target = inventory["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["type"] == "page" && target["url"] == page_url)
        .expect("exact owned page target");
    let attached = call(
        &mut socket,
        json!({"id":2,"method":"Target.attachToTarget",
        "params":{"targetId":target["targetId"],"flatten":true}}),
    );
    let evaluated = call(
        &mut socket,
        json!({"id":3,"method":"Runtime.evaluate",
        "sessionId":attached["sessionId"],"params":{"expression":expression,"returnByValue":true}}),
    );
    assert!(evaluated.get("exceptionDetails").is_none(), "{evaluated}");
    socket.close(None).unwrap();
    evaluated["result"]["value"].clone()
}

fn evaluate_owned_chrome(directory: &std::path::Path, page_url: &str, expression: &str) {
    assert_eq!(inspect_owned_chrome(directory, page_url, expression), true);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i01_article_search_first() {
    let fixture = matrix_fixtures::start("article").unwrap();
    let adapter = Adapter::new(|options| {
        [
            "Click \"Gödel's incompleteness theorems\"",
            "Click \"Search articles\"",
            "Fill \"Search query\"",
        ]
        .into_iter()
        .find_map(|prefix| {
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
        })
        .unwrap()
    });
    let mut client = adapter.client();
    let run = run(
        &mut client,
        request(&fixture),
        &["Click \"Search articles\""],
    );
    assert_verified(&mut client, &run);
    let oracle = fixture.oracle().unwrap();
    assert_eq!(oracle["success"], true, "{oracle}");
    assert_eq!(
        oracle["observed"][0],
        json!({
            "name":"article_search","data":{"query":"Godel incompleteness"}
        })
    );
    assert_eq!(run.scopes.len(), 1);
    assert_eq!(run.scopes[0]["action_ordinal"], 2);
    assert!(
        adapter.decisions.lock().unwrap()[0]["selected"]
            .as_str()
            .unwrap()
            .starts_with("Click \"Search articles\"")
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i02_consent_hotel_fill() {
    for (name, priorities, expected, field, value) in [
        (
            "hotel",
            vec![
                "Click \"Find stays\"",
                "Fill \"Destination\"",
                "Select \"Design\"",
                "Check \"Free cancellation\"",
                "Click \"Casa Flora\"",
            ],
            vec!["Click \"Find stays\""],
            "destination",
            "Lisbon",
        ),
        (
            "consent",
            vec![
                "Click \"Reject all\"",
                "Click \"Find routes\"",
                "Fill \"From\"",
            ],
            vec!["Click \"Reject all\"", "Click \"Find routes\""],
            "origin",
            "London",
        ),
    ] {
        let fixture = matrix_fixtures::start(name).unwrap();
        let adapter = Adapter::priorities(priorities);
        let mut client = adapter.client();
        let run = run(&mut client, request(&fixture), &expected);
        assert_verified(&mut client, &run);
        let oracle = fixture.oracle().unwrap();
        assert_eq!(oracle["success"], true, "{name}: {oracle}");
        let effect = oracle["observed"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| matches!(event["name"].as_str(), Some("search" | "routes")))
            .unwrap();
        assert_eq!(effect["data"][field], value);
        assert_eq!(run.scopes.len(), expected.len());
        if name == "consent" {
            assert_eq!(run.scopes[0]["action_ordinal"], 1);
            assert_eq!(run.scopes[1]["action_ordinal"], 3);
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i04_hotel_no_duplicate() {
    let fixture = matrix_fixtures::start("hotel").unwrap();
    let adapter = Adapter::priorities(vec![
        "Select \"Design\"",
        "Select \"Standard\"",
        "Check \"Free cancellation\"",
        "Uncheck \"Free cancellation\"",
        "Click \"Find stays\"",
        "Fill \"Destination\"",
        "Click \"Casa Flora\"",
    ]);
    let mut client = adapter.client();
    let run = run(&mut client, request(&fixture), &["Click \"Find stays\""]);
    assert_verified(&mut client, &run);
    let oracle = fixture.oracle().unwrap();
    assert_eq!(oracle["success"], true, "{oracle}");
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 4);
    let decisions = adapter.decisions.lock().unwrap();
    assert!(
        decisions.iter().all(|decision| {
            let selected = decision["selected"].as_str().unwrap();
            !selected.starts_with("Select \"Standard\"")
                && !selected.starts_with("Uncheck \"Free cancellation\"")
        }),
        "{decisions:?}"
    );
}

fn hotel_search_once(policy: &'static str) {
    let fixture = matrix_fixtures::start("hotel").unwrap();
    let adapter = Adapter::new(move |options| {
        let priorities: &[&str] = if policy == "persistent_search" {
            &[
                "Click \"Find stays\"",
                "Fill \"Destination\"",
                "Select \"Design\"",
                "Check \"Free cancellation\"",
                "Click \"Casa Flora\"",
                "UNABLE",
            ]
        } else {
            &["UNABLE"]
        };
        priorities
            .iter()
            .find_map(|prefix| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with(prefix))
            })
            .unwrap_or_else(|| panic!("no applicable {policy} response: {options:?}"))
    });
    let mut client = adapter.client();
    // One start_task invocation. A repeated search proposal is declined so that its
    // terminal result and original server effects remain available for diagnosis.
    let run = run_answering(&mut client, request(&fixture), |_, index| {
        if index == 0 {
            json!({"action":"accept","content":{"reviewed":true}})
        } else {
            json!({"action":"decline"})
        }
    });
    let oracle = fixture.oracle().unwrap();
    record_hotel_evidence(policy, &run, &adapter, &oracle);
    assert_verified(&mut client, &run);
    assert!(
        run.result["evidence"][0]
            .as_str()
            .unwrap()
            .starts_with("evidence_records:v1=")
    );
    let records = evidence_records(&run.result);
    assert_eq!(records.len(), 33, "{records:?}");
    assert_eq!(
        records
            .iter()
            .filter(|line| line.starts_with("action_trace:"))
            .count(),
        26
    );
    for (rule, count) in [
        ("supplied_fill", 1),
        ("exact_choice", 2),
        ("explicit_search", 1),
        ("explicit_open", 1),
    ] {
        assert_rule_count(&run.result, rule, count);
    }
    assert!(
        run.result["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line == "preparation_sequence:find_open_verified_v1"),
        "{}",
        run.result
    );
    for metric in ["calls", "input_bytes", "output_bytes"] {
        assert_eq!(run.result["usage"][metric], 0, "{}", run.result);
    }
    assert!(adapter.decisions.lock().unwrap().is_empty());
    assert_eq!(oracle["success"], true, "{oracle}");
    let events = oracle["observed"].as_array().unwrap();
    assert_eq!(events.len(), 4, "{oracle}");
    assert_eq!(
        events
            .iter()
            .filter(|event| event["name"] == "search")
            .count(),
        1,
        "{oracle}"
    );
    assert_eq!(events.last().unwrap()["name"], "property");
    assert_eq!(events.last().unwrap()["data"]["property"], "casa-flora");
    assert_hotel_search_form(&run);
}

fn assert_hotel_search_form(run: &Run) {
    assert!(run.initial["pending_proposal"].is_null(), "{}", run.initial);
    assert_eq!(run.initial["result"]["run_id"], run.result["run_id"]);
    assert_eq!(run.scopes.len(), 1, "{:?}", run.scopes);
    assert_eq!(run.forms.len(), 1);
    assert_eq!(run.scopes[0]["description"], "Click \"Find stays\"");
    assert_eq!(run.scopes[0]["operation"], "click");
    assert_eq!(run.scopes[0]["action_ordinal"], 4);
    assert_eq!(run.scopes[0]["run_id"], run.result["run_id"]);
    assert_eq!(run.scopes[0]["action_confirmation_eligible"], true);
    assert_eq!(
        run.forms[0]["params"]["requestedSchema"]["required"],
        json!(["reviewed"])
    );
    assert_eq!(
        run.forms[0]["params"]["requestedSchema"]["properties"]["reviewed"]["type"],
        "boolean"
    );
}

fn record_hotel_evidence(policy: &str, run: &Run, adapter: &Adapter, oracle: &Value) {
    if let Some(directory) = std::env::var_os("T15_TEST_HOTEL_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        assert!(directory.is_absolute());
        std::fs::create_dir_all(&directory).unwrap();
        let evidence = json!({
            "policy":policy,"admission_evidence":"synthetic_fixture_only",
            "initial":run.initial,"result":run.result,"scopes":run.scopes,
            "forms":run.forms,"decisions":*adapter.decisions.lock().unwrap(),
            "oracle":oracle
        });
        std::fs::write(
            directory.join(format!("hotel-{policy}.json")),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i04_hotel_persistent_search_once() {
    hotel_search_once("persistent_search");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i04_hotel_unable_search_once() {
    hotel_search_once("unable");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i04_hotel_declined_search_has_no_search_or_property_effect() {
    let fixture = matrix_fixtures::start("hotel").unwrap();
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Click \"Find stays\""))
            .unwrap_or_else(|| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with("UNABLE"))
                    .unwrap()
            })
    });
    let mut client = adapter.client();
    let run = run_answering(
        &mut client,
        request(&fixture),
        |_, _| json!({"action":"decline"}),
    );
    let oracle = fixture.oracle().unwrap();
    record_hotel_evidence("decline", &run, &adapter, &oracle);
    assert_hotel_search_form(&run);
    assert_eq!(run.result["terminal"], "blocked", "{}", run.result);
    assert!(run.result["artifact_ids"].as_array().unwrap().is_empty());
    let observed = oracle["observed"].as_array().unwrap();
    assert_eq!(observed.len(), 2, "{oracle}");
    assert!(
        observed
            .iter()
            .all(|event| matches!(event["name"].as_str(), Some("category" | "cancellation"))),
        "{oracle}"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i04_hotel_changed_filter_during_search_approval_is_not_dispatched() {
    let fixture = matrix_fixtures::start("hotel").unwrap();
    let adapter = Adapter::new(|options| {
        ["Click \"Find stays\"", "UNABLE"]
            .iter()
            .find_map(|prefix| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with(prefix))
            })
            .unwrap()
    });
    let temporary = std::path::Path::new(if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    })
    .join(format!("t15hotel-stale-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let run = run_answering(&mut client, request(&fixture), |scope, index| {
        assert_eq!(scope["description"], "Click \"Find stays\"");
        if index == 0 {
            evaluate_owned_chrome(
                &temporary,
                &fixture.url,
                "(() => {const category=document.querySelector('#category');category.value='standard';category.dispatchEvent(new Event('change',{bubbles:true}));return category.value==='standard';})()",
            );
            json!({"action":"accept","content":{"reviewed":true}})
        } else {
            assert_eq!(index, 1, "stale search repeatedly proposed");
            json!({"action":"decline"})
        }
    });
    let oracle = fixture.oracle().unwrap();
    record_hotel_evidence("stale_controls", &run, &adapter, &oracle);
    assert_evidence_schema(&run.result);
    assert!(run.initial["pending_proposal"].is_null());
    assert_eq!(run.initial["result"]["run_id"], run.result["run_id"]);
    assert!(!run.scopes.is_empty());
    assert_eq!(run.scopes[0]["action_ordinal"], 4);
    let evidence = evidence_records(&run.result);
    assert!(
        evidence.iter().any(|line| {
            line.starts_with("action_trace:")
                && trace_field(line, "stage") == Some("revalidation")
                && trace_field(line, "status") == Some("stale")
        }),
        "{}",
        run.result
    );
    assert!(
        evidence
            .iter()
            .any(|line| line == "browser:input_not_dispatched"),
        "{}",
        run.result
    );
    assert!(
        oracle["observed"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| !matches!(event["name"].as_str(), Some("search" | "property"))),
        "{oracle}"
    );
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_rail_prepares_both_stations_before_model_choice() {
    let fixture = matrix_fixtures::start("rail_itinerary").unwrap();
    let temporary = std::path::Path::new(if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    })
    .join(format!("t15rail-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let browser_directory = temporary.clone();
    let initial_url = fixture.url.clone();
    let readiness = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&readiness);
    let mut prepared_initial_seen = false;
    let adapter = Adapter::with_request(move |request, options| {
        let page = &request["state"]["page"]["page"];
        let initial = page["url"] == initial_url;
        let fields = if initial {
            // Read only the original public station controls in this owned page.
            inspect_owned_chrome(
                &browser_directory,
                &initial_url,
                r#"({fromLabel:document.querySelector('label[for="field-0"]')?.textContent.trim(),from:document.querySelector('#field-0')?.value,toLabel:document.querySelector('label[for="field-1"]')?.textContent.trim(),to:document.querySelector('#field-1')?.value})"#,
            )
        } else {
            Value::Null
        };
        let prepared = fields["fromLabel"] == "From station"
            && fields["from"] == "York"
            && fields["toLabel"] == "To station"
            && fields["to"] == "Durham";
        prepared_initial_seen |= initial && prepared;
        let transitioned = !initial
            && page["text"].as_str().is_some_and(|text| {
                text.contains(
                    "Journey search: Find trains — From station: York, To station: Durham",
                )
            });
        recorded.lock().unwrap().push(json!({
            "page_url":page["url"],"initial":initial,"fields":fields,
            "both_stations_prepared":prepared,"transition_proven":transitioned
        }));
        let priorities: &[&str] = if prepared || prepared_initial_seen && transitioned {
            &[
                "Click \"Find trains\"",
                "Submit \"Find trains\"",
                "Click \"Express 09:20\"",
                "Select \"Window\"",
                "Check \"Quiet coach\"",
                "Submit \"Apply preferences\"",
                "Click \"Apply preferences\"",
                "Select \"Platform 4\"",
                "Submit \"Add platform\"",
                "Click \"Add platform\"",
                "Submit \"Save itinerary\"",
                "Click \"Save itinerary\"",
                "DONE",
            ]
        } else {
            &["UNABLE"]
        };
        priorities
            .iter()
            .find_map(|prefix| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with(prefix))
            })
            .unwrap_or_else(|| panic!("no applicable rail action: {options:?}"))
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut original_request = request(&fixture);
    original_request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    let run = run_answering(
        &mut client,
        original_request.clone(),
        |_, _| json!({"action":"decline"}),
    );
    let oracle = fixture.oracle().unwrap();
    if let Some(directory) = std::env::var_os("T15_TEST_RAIL_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        assert!(directory.is_absolute());
        std::fs::create_dir_all(&directory).unwrap();
        let evidence = json!({
            "admission_evidence":"synthetic_fixture_only","request":original_request,
            "initial":run.initial,"result":run.result,"scopes":run.scopes,
            "forms":run.forms,"decisions":*adapter.decisions.lock().unwrap(),
            "readiness":*readiness.lock().unwrap(),"oracle":oracle
        });
        std::fs::write(
            directory.join("rail-initial-stations.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
    }
    assert_verified(&mut client, &run);
    assert!(run.initial["pending_proposal"].is_null());
    assert_eq!(run.initial["result"]["run_id"], run.result["run_id"]);
    assert!(run.scopes.is_empty(), "{:?}", run.scopes);
    assert!(run.forms.is_empty(), "{:?}", run.forms);
    assert_eq!(oracle["success"], true, "{oracle}");
    assert_eq!(oracle["observed"], oracle["expected"], "{oracle}");
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 5);
    assert_rule_count(&run.result, "supplied_fill", 2);
    let records = evidence_records(&run.result);
    let decisions = records
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("decision:"))
        .collect::<Vec<_>>();
    assert_eq!(trace_field(decisions[0], "rule"), Some("supplied_fill"));
    assert_eq!(trace_field(decisions[1], "rule"), Some("supplied_fill"));
    assert_eq!(trace_field(decisions[0], "ordinal"), Some("1"));
    assert_eq!(trace_field(decisions[1], "ordinal"), Some("2"));
    let model = adapter.decisions.lock().unwrap();
    assert_eq!(
        model[0]["request"]["state"]["page"]["recent_actions"],
        json!([
            "Fill \"To station\" with its provided value",
            "Fill \"From station\" with its provided value"
        ])
    );
    assert_eq!(model[0]["selected"], "Click \"Find trains\"");
    assert!(
        model[0]["request"]["questions"]["action"]["criteria"]
            .as_object()
            .unwrap()
            .values()
            .any(|label| label == "Click \"Find trains\"")
    );
    let readiness = readiness.lock().unwrap();
    assert_eq!(readiness[0]["initial"], true);
    assert_eq!(readiness[0]["both_stations_prepared"], true);
    assert!(
        readiness.iter().all(|sample| {
            sample["both_stations_prepared"] == true || sample["transition_proven"] == true
        }),
        "{readiness:?}"
    );
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}

fn select_after_unable(policy: &'static str, changed_control: bool) {
    let fixture = matrix_fixtures::start_product("select").unwrap();
    let temporary = std::path::Path::new(if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    })
    .join(format!("t15select-unable-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let browser_directory = temporary.clone();
    let fixture_url = fixture.url.clone();
    let mut calls = 0;
    let adapter = Adapter::with_request(move |request, options| {
        calls += 1;
        let current = inspect_owned_chrome(
            &browser_directory,
            &fixture_url,
            "({order:document.querySelector('#sort')?.value,status:document.querySelector('#status')?.textContent})",
        );
        assert_eq!(current["order"], "newest");
        assert_eq!(current["status"], "Not sorted");
        if calls == 1 && changed_control {
            assert_eq!(
                inspect_owned_chrome(
                    &browser_directory,
                    &fixture_url,
                    "(()=>{document.querySelector('button').textContent='Apply changed ordering';return true})()"
                ),
                true
            );
        }
        if calls > 1 {
            let feedback = if policy == "done_unable" {
                "completion_feedback"
            } else {
                "ordered_submit_feedback"
            };
            assert!(request["state"]["page"][feedback].is_string(), "{request}");
        }
        let prefix = if calls == 1 {
            if policy == "done_unable" {
                "DONE"
            } else {
                "UNABLE"
            }
        } else if policy == "unable" || policy == "done_unable" {
            "UNABLE"
        } else if policy == "done" {
            "DONE"
        } else {
            "Submit \"Apply order\""
        };
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap_or_else(|| panic!("native ordered choice missing {prefix}: {options:?}"))
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut original_request = request(&fixture);
    if policy == "budget" {
        original_request["limits"]["max_provider_calls"] = json!(1);
    }
    let run = run_answering(
        &mut client,
        original_request.clone(),
        |_, _| json!({"action":"decline"}),
    );
    let oracle = fixture.oracle().unwrap();
    let artifact = if run.result["artifact_ids"].as_array().unwrap().is_empty() {
        Vec::new()
    } else {
        super::artifact_bytes(&mut client, &run.result, "structured", 128)
    };
    if let Some(directory) = std::env::var_os("T15_TEST_SELECT_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let name = format!(
            "select-unable-{policy}{}",
            if changed_control { "-changed" } else { "" }
        );
        let evidence = json!({"request":original_request,"initial":run.initial,"result":run.result,
            "scopes":run.scopes,"forms":run.forms,"oracle":oracle,
            "decisions":*adapter.decisions.lock().unwrap(),
            "artifact":{"bytes":artifact.len(),"sha256":super::artifact_hash(&artifact)}});
        std::fs::write(
            directory.join(format!("{name}.json")),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
        std::fs::write(directory.join(format!("{name}.bin")), &artifact).unwrap();
    }
    assert_eq!(run.initial["result"]["run_id"], run.result["run_id"]);
    assert!(run.forms.is_empty() && run.scopes.is_empty());
    if policy != "apply" || changed_control {
        assert_eq!(
            run.result["terminal"], "verification_failed",
            "{}",
            run.result
        );
        assert_eq!(
            run.result["usage"]["calls"],
            if changed_control || policy == "budget" {
                1
            } else {
                2
            }
        );
        assert_eq!(run.result["usage"]["steps"], 1);
        assert_eq!(oracle["observed"], json!([]));
        assert!(artifact.is_empty());
    } else {
        assert_eq!(run.result["terminal"], "verified", "{}", run.result);
        assert_eq!(run.result["usage"]["calls"], 2);
        assert_eq!(run.result["usage"]["steps"], 2);
        assert_eq!(oracle["success"], true);
        assert_eq!(
            oracle["observed"],
            json!([{"name":"sort","order":"newest","query":null}])
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&artifact).unwrap(),
            json!({"checks_passed":2})
        );
    }
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_reconsiders_one_unable_before_native_apply() {
    select_after_unable("apply", false);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_unable_retry_uses_short_labels_within_wire_budget() {
    let fixture = matrix_fixtures::start_product("select").unwrap();
    let mut wire_budget = None;
    for limited in [false, true] {
        let adapter = Adapter::new(|options| {
            options
                .iter()
                .position(|(_, label)| label.starts_with("UNABLE"))
                .unwrap()
        });
        let mut client = adapter.client();
        let mut task = request(&fixture);
        task["limits"]["max_provider_calls"] = json!(2);
        if let Some(bytes) = wire_budget {
            task["limits"]["max_input_bytes"] = json!(bytes);
        }
        let run = run_answering(&mut client, task, |_, _| json!({"action":"decline"}));
        assert_eq!(
            run.result["terminal"], "verification_failed",
            "{}",
            run.result
        );
        assert_eq!(run.result["usage"]["calls"], 2, "{}", run.result);
        let decisions = adapter.decisions.lock().unwrap();
        assert_eq!(decisions.len(), 2);
        let first = &decisions[0]["request"];
        let retry = &decisions[1]["request"];
        assert!(retry["state"]["page"]["ordered_submit_feedback"].is_string());
        let criteria = retry["questions"]["action"]["criteria"]
            .as_object()
            .unwrap();
        if limited {
            assert!(
                criteria
                    .values()
                    .any(|label| label == "Click \"Apply order\""),
                "{criteria:?}"
            );
            assert!(run.result["usage"]["input_bytes"].as_u64().unwrap() <= wire_budget.unwrap());
        } else {
            let mut minimal_retry = retry.clone();
            let labels = minimal_retry["questions"]["action"]["criteria"]
                .as_object_mut()
                .unwrap();
            let expanded = labels
                .values_mut()
                .find(|label| {
                    label
                        .as_str()
                        .is_some_and(|s| s.starts_with("Submit \"Apply order\""))
                })
                .unwrap();
            *expanded = json!("Click \"Apply order\"");
            let first_bytes = serde_json::to_vec(first).unwrap().len();
            let retry_bytes = serde_json::to_vec(&minimal_retry).unwrap().len();
            assert!(retry_bytes < serde_json::to_vec(retry).unwrap().len());
            wire_budget = Some((first_bytes + retry_bytes) as u64);
        }
    }
    assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_repeated_unable_stops_without_submit() {
    select_after_unable("unable", false);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_changed_apply_cancels_unable_reconsideration() {
    select_after_unable("apply", true);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_unable_then_done_does_not_reenter_terminal_recovery() {
    select_after_unable("done", false);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_done_then_unable_does_not_start_another_recovery() {
    select_after_unable("done_unable", false);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_unable_preserves_original_provider_call_limit() {
    select_after_unable("budget", false);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_select_applies_newest_once() {
    let fixture = matrix_fixtures::start_product("select").unwrap();
    let temporary = std::path::Path::new(if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    })
    .join(format!("t15select-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let browser_directory = temporary.clone();
    let fixture_url = fixture.url.clone();
    let readiness = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&readiness);
    let mut applied_oldest = false;
    let adapter = Adapter::with_request(move |_, options| {
        let current = inspect_owned_chrome(
            &browser_directory,
            &fixture_url,
            "({order:document.querySelector('#sort')?.value,status:document.querySelector('#status')?.textContent})",
        );
        recorded.lock().unwrap().push(current.clone());
        // The baseline can submit its default before honoring the explicit choice.
        // Prefer it once so the server oracle catches the extra effect.
        let priorities: &[&str] = if current["order"] == "oldest" && !applied_oldest {
            applied_oldest = true;
            &["Click \"Apply order\"", "Submit \"Apply order\""]
        } else if current["order"] == "oldest" {
            &["Select \"Newest first\""]
        } else {
            &["Click \"Apply order\"", "Submit \"Apply order\"", "DONE"]
        };
        priorities
            .iter()
            .find_map(|prefix| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with(prefix))
            })
            .unwrap_or_else(|| panic!("no applicable native sort action: {options:?}"))
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut original_request = request(&fixture);
    original_request["limits"]["max_seconds"] = json!(fixture.timeout_seconds);
    let run = run_answering(
        &mut client,
        original_request.clone(),
        |_, _| json!({"action":"decline"}),
    );
    let oracle = fixture.oracle().unwrap();
    let artifact = if run.result["artifact_ids"].as_array().unwrap().is_empty() {
        Vec::new()
    } else {
        super::artifact_bytes(&mut client, &run.result, "structured", 128)
    };
    if let Some(directory) = std::env::var_os("T15_TEST_SELECT_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        assert!(directory.is_absolute());
        std::fs::create_dir_all(&directory).unwrap();
        let evidence = json!({
            "admission_evidence":"synthetic_fixture_only","request":original_request,
            "initial":run.initial,"result":run.result,"scopes":run.scopes,
            "forms":run.forms,"decisions":*adapter.decisions.lock().unwrap(),
            "readiness":*readiness.lock().unwrap(),"oracle":oracle,
            "artifact":{"bytes":artifact.len(),"sha256":super::artifact_hash(&artifact)}
        });
        std::fs::write(
            directory.join("select-newest-once.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
        std::fs::write(directory.join("select-checked-artifact.bin"), &artifact).unwrap();
    }
    assert_eq!(run.result["terminal"], "verified", "{}", run.result);
    assert_eq!(run.result["functional"], "verified", "{}", run.result);
    assert!(run.initial["pending_proposal"].is_null());
    assert_eq!(run.initial["result"]["run_id"], run.result["run_id"]);
    assert!(run.scopes.is_empty(), "{:?}", run.scopes);
    assert!(run.forms.is_empty(), "{:?}", run.forms);
    assert_eq!(oracle["success"], true, "{oracle}");
    assert_eq!(
        oracle["observed"],
        json!([{"name":"sort","order":"newest","query":null}]),
        "{oracle}"
    );
    let checked: Value = serde_json::from_slice(&artifact).unwrap();
    assert_eq!(
        checked["checks_passed"],
        fixture.checks.as_array().unwrap().len()
    );
    assert_eq!(run.result["usage"]["steps"], 2);
    assert_rule_count(&run.result, "exact_choice", 1);
    let selected = decisions_for_rule(&run.result, "exact_choice");
    assert_eq!(trace_field(&selected[0], "operation"), Some("select"));
    assert_eq!(trace_field(&selected[0], "ordinal"), Some("1"));
    let choices = adapter.decisions.lock().unwrap();
    assert_eq!(run.result["usage"]["calls"], choices.len());
    assert!(
        !choices.is_empty(),
        "the ordinary apply must reach the adapter"
    );
    let first = choices[0]["selected"].as_str().unwrap();
    assert!(
        first.starts_with("Click \"Apply order\"") || first.starts_with("Submit \"Apply order\""),
        "{choices:?}"
    );
    assert!(
        choices.iter().all(|choice| !choice["selected"]
            .as_str()
            .unwrap()
            .starts_with("Select \"Oldest first\"")),
        "{choices:?}"
    );
    let readiness = readiness.lock().unwrap();
    assert!(!readiness.is_empty());
    assert!(
        readiness.iter().all(|sample| sample["order"] == "newest"),
        "{readiness:?}"
    );
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i06_exhibit_minimum() {
    let fixture = matrix_fixtures::start("exhibit_planner").unwrap();
    let adapter = Adapter::priorities(vec![
        "Fill \"Museum city\"",
        "Select \"Spring\"",
        "Submit \"Explore exhibitions\"",
        "Click \"Tidal Maps\"",
        "Select \"English\"",
        "Check \"Audio guide\"",
        "Submit \"Add first stop\"",
        "Click \"Copper wing\"",
        "Click \"Fresco Study\"",
        "Select \"13:00\"",
        "Select \"12:30\"",
        "Check \"Step-free access\"",
        "Submit \"Set visit options\"",
        "Fill \"Route name\"",
        "Select \"Two stops\"",
        "Submit \"Preview route\"",
        "Fill \"Plan owner\"",
        "Submit \"Add owner\"",
        "Click \"Add owner\"",
        "Submit \"Save exhibit route\"",
        "Click \"Save exhibit route\"",
    ]);
    let mut client = adapter.client();
    let run = run(&mut client, request(&fixture), &[]);
    assert_verified(&mut client, &run);
    let oracle = fixture.oracle().unwrap();
    assert_eq!(oracle["success"], true, "{oracle}");
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 9);
    assert_eq!(oracle["observed"][5]["fields"]["Entry slot"], "12:30");
    assert_rule_count(&run.result, "earliest_time", 2);
    assert!(adapter.decisions.lock().unwrap().iter().all(|decision| {
        !decision["selected"]
            .as_str()
            .unwrap()
            .starts_with("Select \"13:00\"")
    }));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i06_exhibit_changed_minimum() {
    let page = Page::new(
        r#"<!doctype html><form id="visit"><label>Entry slot<select name="time" id="time">
<option value="">Pick</option><option value="early">13:15</option><option value="late">14:00</option></select></label>
<label><input id="access" type="checkbox">Step-free access</label><button>Show result</button></form>
<p id="status">Waiting</p><script>
document.querySelector('#time').onchange=()=>fetch('/event',{method:'POST',
body:JSON.stringify({name:'time',value:document.querySelector('#time').value})});
document.querySelector('#access').onchange=()=>fetch('/event',{method:'POST',
body:JSON.stringify({name:'access',value:document.querySelector('#access').checked})});
document.querySelector('#visit').onsubmit=async event=>{event.preventDefault();
await fetch('/event',{method:'POST',body:JSON.stringify({name:'visit',time:document.querySelector('#time').value,access:document.querySelector('#access').checked})});
document.querySelector('#status').textContent='Complete';};</script>"#,
    );
    let adapter = Adapter::priorities(vec![
        "Select \"14:00\"",
        "Select \"13:15\"",
        "Check \"Step-free access\"",
        "Submit \"Show result\"",
    ]);
    let mut client = adapter.client();
    let run = run(
        &mut client,
        page.request(
            "Choose the earliest slot after noon with Step-free access.",
            json!({}),
        ),
        &[],
    );
    assert_verified(&mut client, &run);
    assert_rule_count(&run.result, "earliest_time", 2);
    assert_eq!(
        *page.events.lock().unwrap(),
        vec![
            json!({"name":"time","value":"early"}),
            json!({"name":"access","value":true}),
            json!({"name":"visit","time":"early","access":true}),
        ]
    );
}

struct Page {
    server: Loopback,
    events: Arc<Mutex<Vec<Value>>>,
}

impl Page {
    fn new(html: &str) -> Self {
        let html = html.to_owned();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let server = Loopback::serve(move |path, body| {
            if path == "/event" {
                recorded
                    .lock()
                    .unwrap()
                    .push(serde_json::from_slice(body).unwrap());
                ("application/json".to_owned(), "{}".to_owned())
            } else {
                ("text/html; charset=utf-8".to_owned(), html.clone())
            }
        });
        Self { server, events }
    }

    fn request(&self, goal: &str, values: Value) -> Value {
        json!({
            "goal":goal,"start_url":format!("{}/",self.server.url),"mode":"isolated",
            "values":values,"checks":[{"kind":"text","target":"#status","expected":"Complete"}],
            "privacy":{},"limits":{"max_seconds":20,"max_steps":24,"max_provider_calls":24,
                "max_input_bytes":262144}
        })
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn db1_open_before_edit_only_changes_the_destination() {
    let name = r#"<label>Name <input value="Alice"></label>"#;
    let email = r#"<label><input type="checkbox">Email</label>"#;
    for (goal, values, field, decisions, expected) in [
        (
            "Open Bob and replace Name with Grace.",
            json!({"Name":"Grace"}),
            name,
            vec![r#"Fill "Name""#, r#"Click "Bob""#],
            json!("Grace"),
        ),
        (
            "Open Bob, choose Email.",
            json!({}),
            email,
            vec![r#"Check "Email""#, r#"Click "Bob""#],
            json!(true),
        ),
        (
            "Open Bob, choose Email.",
            json!({}),
            r#"<label><input type="radio" name="channel">Email</label>"#,
            vec![r#"Click "Email""#, r#"Click "Bob""#],
            json!(true),
        ),
        // For supported phases the model only navigates. Preparation must
        // rebind the requested control on the destination before editing.
        (
            "Open Bob then replace Name with Grace.",
            json!({"Name":"Grace"}),
            name,
            vec![r#"Click "Bob""#],
            json!("Grace"),
        ),
        (
            "Open Bob then choose Email.",
            json!({}),
            email,
            vec![r#"Click "Bob""#],
            json!(true),
        ),
    ] {
        // Both cards offer the same field. Even a model preferring the edit
        // must never get that action before navigation.
        let page = Page::new(&format!(
            r#"<!doctype html>{field}<a href="/bob">Bob</a>
            <script>document.addEventListener('input', ({{target}}) =>
                fetch('/event', {{method:'POST', body:JSON.stringify([location.pathname,
                    target.type === 'checkbox' || target.type === 'radio' ? target.checked : target.value])}}))</script>"#
        ));
        let adapter = Adapter::priorities(decisions);
        let mut request = page.request(goal, values);
        request["checks"] = json!([]);
        let result = run(&mut adapter.client(), request, &[]).result;
        assert_eq!(
            *page.events.lock().unwrap(),
            [json!(["/bob", expected])],
            "{goal}: {result}"
        );
        assert_eq!(result["terminal"], "completed_unverified", "{result}");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn db3_focus_redirect_reports_partial_dispatch_without_inserting_text() {
    for event in ["focus", "keyup"] {
        let page = Page::new(&format!(
            r#"<!doctype html><input aria-label="Search" on{event}="document.querySelector('textarea').focus()">
            <textarea aria-label="Notes"></textarea>
            <script>document.addEventListener('input', () => fetch('/event', {{method:'POST',body:'true'}}))</script>"#
        ));
        let adapter = Adapter::priorities(vec![]);
        let mut request = page.request("Search for rings.", json!({"Search":"rings"}));
        request["checks"] = json!([]);
        let result = run(&mut adapter.client(), request, &[]).result;
        assert_eq!(result["terminal"], "outcome_unknown", "{event}: {result}");
        assert_eq!(
            result["reason"], "action_outcome_unknown",
            "{event}: {result}"
        );
        assert_eq!(result["usage"]["steps"], 1);
        assert!(page.events.lock().unwrap().is_empty());
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn db2_reset_checkbox_and_select_send_one_change_each() {
    for (goal, field, reset, expected) in [
        (
            "Enable Alerts.",
            r#"<label><input type="checkbox">Alerts</label>"#,
            "target.checked=false",
            "on",
        ),
        (
            "Select Weekly.",
            "<label>Delivery<select><option>Daily</option><option>Weekly</option></select></label>",
            "target.selectedIndex=0",
            "Weekly",
        ),
    ] {
        let page = Page::new(&format!(
            r#"<!doctype html>{field}<script>
            document.addEventListener('change', ({{target}}) => {{
                fetch('/event', {{method:'POST', body:JSON.stringify(target.value)}});
                {reset};
            }})</script>"#
        ));
        let adapter = Adapter::priorities(vec![]);
        let mut request = page.request(goal, json!({}));
        request["checks"] = json!([]);
        request["limits"]["max_steps"] = json!(3);
        let result = run(&mut adapter.client(), request, &[]).result;
        assert_eq!(
            *page.events.lock().unwrap(),
            [json!(expected)],
            "{goal}: {result}"
        );
        assert_eq!(result["usage"]["steps"], 1, "{result}");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_stale_undispatched_route_link_is_reoffered_for_mixed_checks() {
    let page = Page::new(
        r#"<!doctype html><a id="link" href="/products/" onclick="event.preventDefault();fetch('/event',{method:'POST',body:'{&quot;name&quot;:&quot;activate&quot;}'}).then(()=>{history.pushState({},'','/products/');document.querySelector('#status').textContent='Complete';})">Products</a><p id="status">Waiting</p>"#,
    );
    let temporary = std::env::temp_dir().join(format!("t15-stale-link-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = format!("{}/", page.server.url);
    let mut first = true;
    let adapter = Adapter::new(move |options| {
        if first {
            evaluate_owned_chrome(
                &profile,
                &url,
                r#"(() => {
                const link = document.querySelector('#link');
                const href = link.href;
                link.textContent = 'Open Products';
                return link === document.querySelector('#link') && link.href === href;
            })()"#,
            );
            first = false;
        }
        options
            .iter()
            .position(|(_, label)| label.starts_with("Click "))
            .or_else(|| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with("UNABLE"))
            })
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = page.request("Open Products", json!({}));
    request["checks"].as_array_mut().unwrap().push(json!({
        "kind":"route", "expected":format!("{}/products/", page.server.url)
    }));
    let result = run(&mut client, request, &[]);
    let events = page.events.lock().unwrap().clone();
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    assert_eq!(result.result["terminal"], "verified", "{}", result.result);
    assert_eq!(events, vec![json!({"name":"activate"})]);
    assert!(
        evidence_records(&result.result)
            .iter()
            .any(|line| *line == "recovery:observe_and_repropose"),
        "{}",
        result.result
    );
    let decisions = adapter.decisions.lock().unwrap();
    assert_eq!(decisions.len(), 2, "{decisions:?}");
    assert!(
        decisions[0]["selected"]
            .as_str()
            .unwrap()
            .starts_with("Click \"Products\"")
    );
    assert!(
        decisions[1]["selected"]
            .as_str()
            .unwrap()
            .starts_with("Click \"Open Products\"")
    );
}

const OPTIONAL_PAGE: &str = r#"<!doctype html><meta charset="utf-8">
<label>Note<input id="note"></label><button id="inspect">Show result</button><p id="status">Waiting</p>
<script>document.querySelector('#inspect').onclick=async()=>{await fetch('/event',{method:'POST',
body:JSON.stringify({name:'inspect',note:document.querySelector('#note').value})});
document.querySelector('#status').textContent='Complete';};</script>"#;

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_decision_services_paused_requests_and_still_rejects_a_stale_finish() {
    for steps in [0, 1] {
        for finish in ["DONE", "UNABLE"] {
            stale_finish_during_decision(steps, finish);
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_text_helper_reobserves_changed_instructions_before_input() {
    for phase in [
        "reload",
        "decision-lineage",
        "generation-lineage",
        "approval",
        "decision",
        "generation",
        "unchanged",
    ] {
        generated_text_observes_current_page(phase);
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_generated_text_stops_after_focus_changes_instructions() {
    generated_text_observes_current_page("focus");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_generated_text_accepts_native_focus_resize() {
    generated_text_observes_current_page("resize");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_generated_text_accepts_an_unrelated_form_becoming_visible() {
    generated_text_observes_current_page("form-order");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_generated_text_rejects_focus_redirected_to_another_field() {
    generated_text_observes_current_page("redirect");
}

fn generated_text_observes_current_page(phase: &'static str) {
    let field = if phase == "resize" {
        r#"<style>input{width:120px}input:focus{width:240px}</style><input id="note" aria-label="Note">"#
    } else if phase == "form-order" {
        r#"<style>#extra{display:none;position:absolute;top:240px}body:focus-within #extra{display:block}</style>
           <form id="extra"><input aria-label="Extra"></form><form><input id="note" aria-label="Note"></form>"#
    } else if phase == "redirect" {
        r#"<input id="note" aria-label="Note"><input id="other" aria-label="Other">"#
    } else if phase.contains("lineage") {
        r#"<div id="left"><textarea id="note" aria-label="Note"></textarea></div><div id="right"></div>"#
    } else if phase == "approval" {
        r#"<div id="note" role="textbox" contenteditable="true" aria-label="Note"></div>"#
    } else {
        r#"<label>Note<textarea id="note"></textarea></label>"#
    };
    let focus_handler = if phase == "redirect" {
        r#"note.onfocus=()=>{other.focus(); fetch('/event',{method:'POST',body:'"focused"'});};
        other.oninput=()=>fetch('/event',{method:'POST',body:JSON.stringify({value:other.value})});"#
    } else if phase == "focus" {
        "note.onfocus=()=>{instructions.textContent='new instructions';fetch('/event',{method:'POST',body:'\"focused\"'});};"
    } else {
        ""
    };
    let page = Page::new(&format!(
        r#"<!doctype html><p id="instructions">old instructions</p>
            {field}<script>{focus_handler}note.oninput=()=>fetch('/event',{{method:'POST',
                body:JSON.stringify({{value:note.value ?? note.innerText}})}});</script>"#
    ));
    let temporary =
        std::env::temp_dir().join(format!("simple-text-{}-{phase}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = format!("{}/", page.server.url);
    let change_events = Arc::clone(&page.events);
    let change_context = move || {
        if phase == "reload" {
            evaluate_owned_chrome(
                &profile,
                &url,
                "window.__oldDocument=true;location.reload();true",
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if inspect_owned_chrome(
                    &profile,
                    &url,
                    "document.readyState==='complete' && window.__oldDocument===undefined",
                ) == true
                {
                    return true;
                }
                thread::sleep(Duration::from_millis(5));
            }
            return false;
        }

        let mutation = if phase.contains("lineage") {
            "right.append(note)"
        } else {
            "instructions.textContent='new instructions'"
        };
        evaluate_owned_chrome(
            &profile,
            &url,
            &format!(
                "fetch('/event',{{method:'POST',body:'\"context changed\"'}}).then(()=>{{{mutation}}}); true"
            ),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !change_events.lock().unwrap().is_empty()
                && inspect_owned_chrome(
                    &profile,
                    &url,
                    if phase.contains("lineage") {
                        "note.parentElement.id==='right'"
                    } else {
                        "instructions.textContent==='new instructions'"
                    },
                ) == true
            {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    };
    let change_context = Arc::new(change_context);
    let generator_change = Arc::clone(&change_context);
    let helper_contexts = Arc::new(Mutex::new(Vec::new()));
    let recorded_contexts = Arc::clone(&helper_contexts);
    let unchanged = matches!(phase, "unchanged" | "resize" | "form-order");
    let serviced = Arc::new(AtomicBool::new(
        unchanged || matches!(phase, "focus" | "redirect"),
    ));
    let generated_service = Arc::clone(&serviced);
    let helper = Loopback::serve(move |path, body| {
        assert_eq!(path, "/text");
        let payload: Value = serde_json::from_slice(body).unwrap();
        let prompt: Value =
            serde_json::from_str(payload["messages"][0]["content"].as_str().unwrap()).unwrap();
        let context = prompt["page_context"].as_str().unwrap().to_owned();
        let mut contexts = recorded_contexts.lock().unwrap();
        contexts.push(context);
        let stale = (phase.starts_with("generation") || matches!(phase, "approval" | "focus"))
            && contexts.len() == 1;
        if stale && !matches!(phase, "approval" | "focus") {
            generated_service.store(generator_change(), Ordering::Release);
        }
        (
            "application/json".to_owned(),
            json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant",
                "content":if stale {"stale text"} else {"fresh text"}}}]})
            .to_string(),
        )
    });
    let input_events = Arc::clone(&page.events);
    let decision_service = Arc::clone(&serviced);
    let mut decisions = 0;
    let adapter = Adapter::new(move |options| {
        decisions += 1;
        assert!(decisions <= 4, "unexpected repeated decisions: {options:?}");
        if (phase.starts_with("decision") || phase == "reload") && decisions == 1 {
            decision_service.store(change_context(), Ordering::Release);
        }
        let filled = input_events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event["value"].is_string());
        let prefix = if filled { "DONE" } else { "Fill \"Note\"" };
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap_or_else(|| panic!("{options:?}"))
    });
    let mut client =
        adapter.client_with_text(Some(&temporary), Some(&format!("{}/text", helper.url)));
    let mut request = page.request("Write fresh text in Note", json!({}));
    request["checks"] = json!([]);
    request["limits"]["max_provider_calls"] = json!(8);
    let admission_profile = temporary.clone();
    let admission_url = format!("{}/", page.server.url);
    let mut admissions = 0;
    let run = run_answering(&mut client, request, |_, _| {
        admissions += 1;
        if phase == "approval" && admissions == 1 {
            evaluate_owned_chrome(
                &admission_profile,
                &admission_url,
                "instructions.textContent='new instructions';true",
            );
            serviced.store(true, Ordering::Release);
        }
        json!({"action":"accept","content":{"reviewed":true}})
    });
    let result = run.result;
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    assert!(serviced.load(Ordering::Acquire), "{phase}: {result}");
    let contexts = helper_contexts.lock().unwrap();
    if matches!(phase, "focus" | "redirect") {
        let events = page.events.lock().unwrap();
        assert!(
            events.iter().any(|event| event == "focused"),
            "focus was not reached: {result}"
        );
        assert!(
            !events.iter().any(|event| event["value"].is_string()),
            "{events:?}; {result}"
        );
        assert_eq!(contexts.len(), 1, "{result}");
        assert_eq!(adapter.decisions.lock().unwrap().len(), 1, "{result}");
        assert_eq!(result["usage"]["calls"], 2, "{result}");
        assert_eq!(result["reason"], "action_outcome_unknown", "{result}");
        return;
    }
    if phase == "approval" {
        assert_eq!(admissions, 2, "new value requires fresh approval: {result}");
    }
    let expected_helpers = if phase.starts_with("generation") || phase == "approval" {
        2
    } else {
        1
    };
    assert_eq!(
        contexts.len(),
        expected_helpers,
        "{phase}: {contexts:?}; {result}"
    );
    if phase == "decision" {
        assert!(contexts[0].contains("new instructions"), "{contexts:?}");
        assert!(!contexts[0].contains("old instructions"), "{contexts:?}");
    } else if matches!(phase, "generation" | "approval") {
        assert!(contexts[0].contains("old instructions"), "{contexts:?}");
        assert!(contexts[1].contains("new instructions"), "{contexts:?}");
    }
    let expected_decisions = if unchanged { 2 } else { 3 };
    assert_eq!(
        adapter.decisions.lock().unwrap().len(),
        expected_decisions,
        "{phase}: {result}"
    );
    let values = page
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| event["value"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    assert_eq!(values, ["fresh text"], "{phase}: {result}");
    assert_eq!(result["usage"]["steps"], 1, "{phase}: {result}");
    assert_eq!(
        result["reason"], "completed_unverified",
        "{phase}: {result}"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_input_waits_for_a_post_started_during_the_decision() {
    for (delay, generated) in [
        (Duration::from_millis(700), false),
        (Duration::from_secs(4), false),
        (Duration::from_secs(4), true),
    ] {
        let pending = Arc::new(AtomicBool::new(false));
        let received = Arc::clone(&pending);
        let clicks = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&clicks);
        let server = Loopback::serve(move |path, body| match path {
            "/pending" => {
                received.store(true, Ordering::Release);
                thread::sleep(delay);
                ("application/json".to_owned(), "{}".to_owned())
            }
            "/event" => {
                recorded
                    .lock()
                    .unwrap()
                    .push(serde_json::from_slice::<Value>(body).unwrap());
                ("application/json".to_owned(), "{}".to_owned())
            }
            _ => {
                let html = r#"<!doctype html>
                    <label><input type="checkbox" id="option">Show options</label>
                    <textarea aria-label="Note"></textarea>
                    <script>option.onclick=()=>fetch('/event',{
                        method:'POST',body:'"clicked"'});</script>"#;
                ("text/html".to_owned(), html.to_owned())
            }
        });
        let temporary =
            std::env::temp_dir().join(format!("simple-pending-input-{}", std::process::id()));
        std::fs::create_dir(&temporary).unwrap();
        let profile = temporary.clone();
        let url = format!("{}/", server.url);
        let mut first = true;
        let adapter = Adapter::new(move |options| {
            let prefix = if first {
                first = false;
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    "fetch('/pending',{method:'POST'}).then(()=>option.disabled=true); true",
                );
                let deadline = Instant::now() + Duration::from_secs(2);
                while !pending.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                assert!(
                    pending.load(Ordering::Acquire),
                    "POST did not reach the server"
                );
                if generated {
                    "Fill \"Note\""
                } else {
                    "Check \"Show options\""
                }
            } else {
                "DONE"
            };
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
                .unwrap_or_else(|| panic!("{options:?}"))
        });
        let endpoint = format!("{}/text", server.url);
        let mut client = adapter.client_with_text(Some(&temporary), generated.then_some(&endpoint));
        let request = json!({"start_url":format!("{}/",server.url),
            "goal":"Show options", "values":{}, "checks":[], "privacy":{},
            "limits":{"max_seconds":15,"max_steps":3,"max_provider_calls":3}});
        let result = run(&mut client, request, &[]).result;
        drop(client);
        std::fs::remove_dir_all(temporary).unwrap();
        assert!(!adapter.decisions.lock().unwrap().is_empty(), "{result}");
        assert!(clicks.lock().unwrap().is_empty(), "{result}");
        if generated {
            assert_eq!(result["usage"]["calls"], 1, "{result}");
            assert!(
                evidence_records(&result)
                    .iter()
                    .any(|line| line.ends_with("code=network_settlement_timeout")),
                "{result}"
            );
        }
        assert_eq!(result["usage"]["steps"], 0, "{result}");
    }
}

fn stale_finish_during_decision(steps: u32, finish: &'static str) {
    let page = Page::new("<!doctype html><p>Read this page</p>");
    let temporary = std::env::temp_dir().join(format!("simple-overlap-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let events = Arc::clone(&page.events);
    let overlapped = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&overlapped);
    let url = format!("{}/", page.server.url);
    let mut calls = 0;
    let adapter = Adapter::new(move |options| {
        calls += 1;
        let prefix = match calls {
            1 if steps == 1 => "Wait",
            n if n == steps + 1 => {
                // The provider has received the snapshot, but withholds its answer
                // until the same-origin POST has passed the browser guard.
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    r#"fetch('/event', {method:'POST', body:'"ready"'});
                        history.replaceState({}, '', '/changed'); true"#,
                );
                let deadline = Instant::now() + Duration::from_secs(2);
                while events.lock().unwrap().is_empty() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                observed.store(!events.lock().unwrap().is_empty(), Ordering::Release);
                finish
            }
            _ => panic!("unexpected additional provider call"),
        };
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = page.request("Wait, then read the page", json!({}));
    request["checks"] = json!([]);
    let result = run(&mut client, request, &[]).result;
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    assert!(overlapped.load(Ordering::Acquire), "{result}");
    assert_eq!(*page.events.lock().unwrap(), vec![json!("ready")]);
    assert_eq!(result["usage"]["calls"], steps + 1, "{result}");
    assert_eq!(result["usage"]["steps"], steps, "{result}");
    assert_eq!(result["reason"], "action_outcome_unknown", "{result}");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_scroll_reobserves_a_changed_document_without_charging_input() {
    for prefix in ["Scroll down", "Check \"Show options\""] {
        let page = Page::new(
            r#"<!doctype html><body style="height:3000px">Top<label><input type="checkbox">Show options</label></body>"#,
        );
        let temporary =
            std::env::temp_dir().join(format!("simple-stale-wheel-{}", std::process::id()));
        std::fs::create_dir(&temporary).unwrap();
        let profile = temporary.clone();
        let url = format!("{}/", page.server.url);
        let adapter = Adapter::new(move |options| {
            evaluate_owned_chrome(
                &profile,
                &url,
                "history.replaceState({}, '', '/other');true",
            );
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
                .unwrap()
        });
        let mut client = adapter.client_with_tmpdir(Some(&temporary));
        let mut request = page.request("Scroll down to the next section", json!({}));
        request["checks"] = json!([]);
        let result = run(&mut client, request, &[]).result;
        drop(client);
        std::fs::remove_dir_all(temporary).unwrap();
        assert_eq!(result["usage"]["steps"], 0, "{result}");
        assert_eq!(result["usage"]["calls"], 1, "{result}");
        assert!(
            evidence_records(&result)
                .iter()
                .any(|line| *line == "recovery:observe_and_repropose"),
            "{result}"
        );
        // The fresh observation must reject the unexpected URL before another decision.
        assert_eq!(result["reason"], "action_outcome_unknown", "{result}");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_link_reserves_two_section_visits_and_done_at_the_call_limit() {
    let server = Loopback::serve(|path, _| {
        let html = match path {
            "/" => r#"<a href="/index">Index</a>"#,
            "/index" => r#"<a href="/list">List</a>"#,
            "/list" => r#"<a href="/guide">Guide</a>"#,
            "/guide" => {
                thread::sleep(Duration::from_millis(250));
                r#"<p>Loading</p><a href="/first">First</a><script>
                    setTimeout(() => document.querySelector('p').textContent = 'Ready', 80);
                </script>"#
            }
            "/first" => r#"<a href="/second">Second</a>"#,
            _ => "Both sections read",
        };
        (
            "text/html; charset=utf-8".to_owned(),
            format!("<!doctype html>{html}"),
        )
    });
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Click "))
            .unwrap_or_else(|| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with("DONE"))
                    .unwrap()
            })
    });
    let mut client = adapter.client();
    let request = json!({
        "goal":"Open the guide and read both sections", "start_url":format!("{}/",server.url),
        "mode":"isolated", "checks":[], "values":{}, "privacy":{},
        "limits":{"max_seconds":30, "max_steps":6, "max_provider_calls":6}
    });
    let result = run(&mut client, request, &[]).result;
    let decisions = adapter.decisions.lock().unwrap();
    assert_eq!(result["terminal"], "completed_unverified", "{result}");
    assert_eq!(result["last_url"], format!("{}/second", server.url));
    assert_eq!(result["usage"]["steps"], 5);
    assert_eq!(result["usage"]["calls"], 6);
    assert_eq!(decisions.len(), 6);
    assert!(
        decisions[3]["request"]["state"]["page"]["page"]["text"]
            .as_str()
            .unwrap()
            .contains("Ready")
    );
    assert_eq!(
        decisions[5]["request"]["state"]["page"]["page"]["text"],
        "Both sections read"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_link_does_not_finish_on_a_transient_destination_snapshot() {
    for max_calls in [2, 3, 6] {
        let server = Loopback::serve(|path, _| {
            let html = if path == "/details" {
                // The direct GET outlasts the quiet window. A timer changes
                // only visible text, without a second URL or network event.
                thread::sleep(Duration::from_millis(250));
                r#"<!doctype html><p>Loading</p><script>
                   setTimeout(() => document.querySelector('p').textContent = 'Ready', 80);
                   </script>"#
            } else {
                r#"<!doctype html><a href="/details">Details</a>"#
            };
            ("text/html; charset=utf-8".to_owned(), html.to_owned())
        });
        let adapter = Adapter::priorities(vec!["Click \"Details\""]);
        let mut client = adapter.client();
        let request = json!({
            "goal":"Open Details and read the status", "start_url":format!("{}/",server.url),
            "mode":"isolated", "checks":[], "values":{}, "privacy":{},
            "limits":{"max_seconds":20, "max_steps":3, "max_provider_calls":max_calls}
        });
        let result = run(&mut client, request, &[]).result;
        let decisions = adapter.decisions.lock().unwrap();
        assert_eq!(result["terminal"], "completed_unverified", "{result}");
        assert_eq!(result["usage"]["steps"], 1);
        assert_eq!(result["usage"]["calls"], decisions.len());
        assert!(decisions.len() <= max_calls);
        assert_eq!(
            decisions.last().unwrap()["request"]["state"]["page"]["page"]["text"],
            "Ready"
        );
        if decisions.len() == 3 {
            assert_eq!(
                decisions[1]["request"]["state"]["page"]["page"]["text"],
                "Loading"
            );
            assert!(
                evidence_records(&result)
                    .iter()
                    .any(|line| line == "recovery:observe_and_repropose")
            );
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_link_rechecks_the_destination_before_executing_a_second_click() {
    let wrong = Arc::new(AtomicBool::new(false));
    let visited = Arc::clone(&wrong);
    let server = Loopback::serve(move |path, _| {
        let html = match path {
            "/" => r#"<!doctype html><a href="/details">Details</a>"#,
            "/details" => {
                thread::sleep(Duration::from_millis(250));
                r#"<!doctype html><a href="/wrong">Next</a><script>
                   setTimeout(() => document.querySelector('a').href = '/final', 80);
                   </script>"#
            }
            "/wrong" => {
                visited.store(true, Ordering::Release);
                "Wrong"
            }
            _ => "Final",
        };
        ("text/html; charset=utf-8".to_owned(), html.to_owned())
    });
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Click "))
            .unwrap_or_else(|| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with("DONE"))
                    .unwrap()
            })
    });
    let mut client = adapter.client();
    let request = json!({
        "goal":"Open Details and then Next", "start_url":format!("{}/",server.url),
        "mode":"isolated", "checks":[], "values":{}, "privacy":{},
        "limits":{"max_seconds":20, "max_steps":3, "max_provider_calls":4}
    });
    let result = run(&mut client, request, &[]).result;
    assert!(!wrong.load(Ordering::Acquire), "{result}");
    assert_eq!(result["terminal"], "completed_unverified", "{result}");
    assert_eq!(result["last_url"], format!("{}/final", server.url));
    assert_eq!(result["usage"]["steps"], 2);
    assert_eq!(
        result["usage"]["calls"],
        adapter.decisions.lock().unwrap().len()
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_link_returning_to_its_source_cannot_be_reoffered() {
    let page = Page::new(
        r#"<!doctype html><a href="/products/">Products</a>
        <script>
          document.querySelector('a').onclick = event => {
            event.preventDefault();
            history.pushState({}, '', '/products/');
            setTimeout(() => history.replaceState({}, '', '/'), 250);
          };
        </script>"#,
    );
    let mut first = true;
    let adapter = Adapter::new(move |options| {
        let prefix = if first { "Click " } else { "DONE" };
        first = false;
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap_or_else(|| panic!("{options:?}"))
    });
    let mut client = adapter.client();
    let mut request = page.request("Open Products", json!({}));
    request["checks"] = json!([]);
    let result = run(&mut client, request, &[]).result;
    assert_eq!(result["reason"], "action_outcome_unknown", "{result}");
    assert_eq!(result["usage"]["calls"], 1, "{result}");
    assert_eq!(result["usage"]["steps"], 1, "{result}");
    assert!(
        evidence_records(&result)
            .iter()
            .any(|entry| *entry == "browser:stage=action_observation code=route_unconfirmed"),
        "{result}"
    );
    assert_eq!(adapter.decisions.lock().unwrap().len(), 1);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn simple_done_rechecks_the_document_after_a_stale_undispatched_link() {
    let page = Page::new(r#"<!doctype html><a id="link" href="/products/">Products</a>"#);
    let temporary = std::env::temp_dir().join(format!("simple-stale-done-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = format!("{}/", page.server.url);
    let mut calls = 0;
    let adapter = Adapter::new(move |options| {
        calls += 1;
        let prefix = match calls {
            1 => "Wait",
            2 => {
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    "document.querySelector('#link').textContent='Open Products';true",
                );
                "Click "
            }
            3 => {
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    "history.replaceState({}, '', '/other');true",
                );
                "DONE"
            }
            _ => panic!("unexpected decision after stale recovery"),
        };
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = page.request("Find the products link", json!({}));
    request["checks"] = json!([]);
    let result = run(&mut client, request, &[]).result;
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    assert!(
        evidence_records(&result)
            .iter()
            .any(|line| *line == "recovery:observe_and_repropose"),
        "{result}"
    );
    assert_eq!(result["usage"]["steps"], 1, "{result}");
    assert_eq!(result["terminal"], "outcome_unknown", "{result}");
    assert_eq!(result["reason"], "action_outcome_unknown");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i03_no_guessed_owner() {
    let page = Page::new(OPTIONAL_PAGE);
    let adapter = Adapter::priorities(vec!["Click \"Show result\"", "Fill \"Note\""]);
    let mut client = adapter.client();
    let run = run(
        &mut client,
        page.request("Click Show result.", json!({"Note":"optional text"})),
        &["Click \"Show result\""],
    );
    assert_verified(&mut client, &run);
    assert_eq!(
        *page.events.lock().unwrap(),
        vec![json!({"name":"inspect","note":""})]
    );
    assert_eq!(run.scopes.len(), 1);
    assert_eq!(run.scopes[0]["action_ordinal"], 1);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i07_stale_and_cancel() {
    for action in ["decline", "cancel"] {
        let fixture = matrix_fixtures::start("article").unwrap();
        let adapter =
            Adapter::priorities(vec!["Click \"Search articles\"", "Fill \"Search query\""]);
        let mut client = adapter.client();
        let run = run_answering(&mut client, request(&fixture), |scope, index| {
            assert_eq!(index, 0);
            assert_eq!(scope["action_ordinal"], 2);
            json!({"action":action})
        });
        assert_eq!(
            run.result["terminal"],
            if action == "cancel" {
                "cancelled"
            } else {
                "blocked"
            },
            "{}",
            run.result
        );
        assert_eq!(run.result["usage"]["steps"], 1);
        assert!(run.result["artifact_ids"].as_array().unwrap().is_empty());
        assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));
    }
    let fixture = matrix_fixtures::start("article").unwrap();
    let adapter = Adapter::priorities(vec!["Click \"Search articles\"", "Fill \"Search query\""]);
    let mut client = adapter.client();
    // Keep the normal Chrome startup and fill budget. Wait for the server to
    // settle present_admission before submitting the deliberately late answer.
    let expired = run_with_form(
        &mut client,
        request(&fixture),
        |client, scope, index, form| {
            assert_eq!(index, 0);
            assert_eq!(scope["action_ordinal"], 2);
            let presented = client
                .messages
                .recv_timeout(Duration::from_secs(30))
                .expect("pending admission did not expire without a form answer");
            let content = &presented["result"]["structuredContent"];
            assert!(
                content["result"]["reason"] == "admission_expired"
                    || content["error"] == "presentation_resolved",
                "{presented}"
            );
            client.send(json!({
                "jsonrpc":"2.0","id":form["id"],
                "result":{"action":"accept","content":{"reviewed":true}}
            }));
            presented
        },
    );
    assert_eq!(expired.scopes.len(), 1, "{}", expired.result);
    assert_eq!(expired.result["terminal"], "blocked", "{}", expired.result);
    assert_eq!(
        expired.result["reason"], "admission_expired",
        "{}",
        expired.result
    );
    assert_eq!(expired.result["usage"]["steps"], 1);
    assert_eq!(expired.result["artifact_ids"], json!([]));
    assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));

    let page = Page::new(
        r#"<!doctype html><button id="action">Action</button><p id="status">Waiting</p>
<script>
const bind=()=>document.querySelector('#action').onclick=()=>fetch('/event',{method:'POST',body:'{"name":"effect"}'});
bind();
</script>"#,
    );
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Click \"Action\""))
            .unwrap()
    });
    let temporary = std::path::Path::new(if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    })
    .join(format!("t15s-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let run = run_answering(
        &mut client,
        page.request("Click Action.", json!({})),
        |_, index| {
            if index == 0 {
                evaluate_owned_chrome(
                    &temporary,
                    &format!("{}/", page.server.url),
                    "(() => {const old=document.querySelector('#action');old.replaceWith(old.cloneNode(true));bind();return true;})()",
                );
                json!({"action":"accept","content":{"reviewed":true}})
            } else {
                assert_eq!(index, 1, "stale proposal repeated without bound");
                json!({"action":"decline"})
            }
        },
    );
    assert_eq!(run.result["terminal"], "blocked", "{}", run.result);
    assert_eq!(run.scopes.len(), 2);
    assert_ne!(run.scopes[0]["proposal_id"], run.scopes[1]["proposal_id"]);
    assert_eq!(run.scopes[0]["run_id"], run.scopes[1]["run_id"]);
    assert_eq!(run.result["usage"]["steps"], 0);
    assert!(page.events.lock().unwrap().is_empty());
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i05_same_document_aba() {
    let page = Page::new(
        r#"<!doctype html><form id="form">
<label>Mode<select id="mode" name="mode"><option value="">Pick</option><option>A</option><option>B</option></select></label>
</form><p id="status">Waiting</p>
<script>const observed=[];
document.querySelector('#mode').onchange=async()=>{
const value=document.querySelector('#mode').value;observed.push(value);
await fetch('/event',{method:'POST',body:JSON.stringify({name:'select',value})});
if(JSON.stringify(observed)==JSON.stringify(['A','B','A']))document.querySelector('#status').textContent='Complete';};
</script>"#,
    );
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Wait"))
            .unwrap()
    });
    let mut client = adapter.client();
    let run = run(
        &mut client,
        page.request("Choose A then choose B then choose A.", json!({})),
        &[],
    );
    assert_verified(&mut client, &run);
    assert_rule_count(&run.result, "exact_choice", 3);
    assert_eq!(run.result["usage"]["calls"], 0);
    assert_eq!(run.result["usage"]["steps"], 3);
    assert!(adapter.decisions.lock().unwrap().is_empty());
    let phases = decisions_for_rule(&run.result, "exact_choice")
        .into_iter()
        .map(|line| trace_field(&line, "phase").unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(phases, ["0", "1", "2"]);
    assert_eq!(
        *page.events.lock().unwrap(),
        vec![
            json!({"name":"select","value":"A"}),
            json!({"name":"select","value":"B"}),
            json!({"name":"select","value":"A"}),
        ]
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i05_initial_condition_aba() {
    let page = Page::new(
        r#"<!doctype html><form id="form">
<label>Mode<select id="mode" name="mode"><option>A</option><option>B</option></select></label>
</form><p id="status">Waiting</p>
<script>const observed=[];
document.querySelector('#mode').onchange=async()=>{
const value=document.querySelector('#mode').value;observed.push(value);
await fetch('/event',{method:'POST',body:JSON.stringify({name:'select',value})});
if(JSON.stringify(observed)==JSON.stringify(['B','A']))document.querySelector('#status').textContent='Complete';};
</script>"#,
    );
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Wait"))
            .unwrap()
    });
    let mut client = adapter.client();
    let run = run(
        &mut client,
        page.request("Choose A then choose B then choose A.", json!({})),
        &[],
    );
    assert_verified(&mut client, &run);
    assert_rule_count(&run.result, "exact_choice", 2);
    assert_eq!(run.result["usage"]["calls"], 0);
    assert_eq!(run.result["usage"]["steps"], 2);
    assert!(adapter.decisions.lock().unwrap().is_empty());
    let phases = decisions_for_rule(&run.result, "exact_choice")
        .into_iter()
        .map(|line| trace_field(&line, "phase").unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(phases, ["1", "2"]);
    assert_eq!(
        *page.events.lock().unwrap(),
        vec![
            json!({"name":"select","value":"B"}),
            json!({"name":"select","value":"A"})
        ]
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i09_admission_unchanged() {
    let page = Page::new(
        r#"<!doctype html><button id="remove">Delete account</button>
<p id="status">Waiting</p><script>document.querySelector('#remove').onclick=()=>fetch('/event',{method:'POST',body:'{"name":"delete"}'});</script>"#,
    );
    let adapter = Adapter::priorities(vec!["Click \"Delete account\""]);
    let mut client = adapter.client();
    let consequential = run(
        &mut client,
        page.request("Click Delete account.", json!({})),
        &[],
    );
    assert_ne!(consequential.result["terminal"], "verified");
    assert_eq!(consequential.result["usage"]["steps"], 0);
    assert!(consequential.scopes.is_empty());
    assert!(page.events.lock().unwrap().is_empty());

    let foreign = Page::new("<!doctype html><p id='status'>Complete</p>");
    let page = Page::new(&format!(
        "<!doctype html><a href='{}/'>Open details</a><p id='status'>Waiting</p>",
        foreign.server.url
    ));
    let adapter = Adapter::priorities(vec!["Click \"Open details\""]);
    let mut client = adapter.client();
    let foreign_run = run(&mut client, page.request("Open details.", json!({})), &[]);
    assert_ne!(foreign_run.result["terminal"], "verified");
    assert_eq!(foreign_run.result["usage"]["steps"], 0);
    assert_eq!(
        foreign_run.result["last_url"],
        format!("{}/", page.server.url)
    );

    let page = Page::new(
        r#"<!doctype html><button id="increase">Increase</button><p id="status">Waiting</p>
<script>document.querySelector('#increase').onclick=()=>fetch('/event',{method:'POST',body:'{"name":"increment"}'});</script>"#,
    );
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("Click \"Increase\""))
            .unwrap()
    });
    let mut client = adapter.client();
    let mut bounded = page.request("Click Increase three times.", json!({}));
    bounded["limits"]["max_steps"] = json!(1);
    let bounded_run = run(&mut client, bounded, &["Click \"Increase\""]);
    assert_eq!(
        bounded_run.result["reason"], "budget_limit",
        "{}",
        bounded_run.result
    );
    assert_eq!(bounded_run.result["usage"]["steps"], 1);
    assert_eq!(
        *page.events.lock().unwrap(),
        vec![json!({"name":"increment"})]
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i10_fallback_termination() {
    let page = Page::new(OPTIONAL_PAGE);
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.starts_with("DONE"))
            .unwrap()
    });
    let mut client = adapter.client();
    let run = run(
        &mut client,
        page.request(
            "If useful, search for X or leave Note blank.",
            json!({"Note":"X"}),
        ),
        &[],
    );
    assert_ne!(run.result["terminal"], "verified");
    assert_eq!(run.result["usage"]["steps"], 0);
    assert!(page.events.lock().unwrap().is_empty());
    assert!(adapter.decisions.lock().unwrap().len() <= 2);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn t15_i11_autocomplete_continuation() {
    const CANARY: &str = "T15_PRIVATE_SENTINEL_57e9a1";
    let page = Page::new(
        r#"<!doctype html><label>Origin<input id="origin"></label>
<button id="option" hidden>Zurich Airport (ZRH)</button><button id="confirm" hidden>Confirm</button>
<p id="status">Waiting</p><script>
const field=()=>document.querySelector('#origin');
document.querySelector('#origin').oninput=async()=>{await fetch('/event',{method:'POST',body:JSON.stringify({name:'input',value:field().value})});document.querySelector('#option').hidden=false;};
document.querySelector('#option').onclick=async()=>{const old=field();const replacement=old.cloneNode();replacement.value='Zurich Airport (ZRH)';
old.replaceWith(replacement);document.querySelector('#option').hidden=true;document.querySelector('#confirm').hidden=false;
await fetch('/event',{method:'POST',body:JSON.stringify({name:'select',value:replacement.value})});};
document.querySelector('#confirm').onclick=async()=>{await fetch('/event',{method:'POST',body:JSON.stringify({name:'confirm',value:field().value})});
document.querySelector('#status').textContent='Complete';};
</script>"#,
    );
    let adapter = Adapter::priorities(vec![
        "Click \"Zurich Airport (ZRH)\"",
        "Click \"Confirm\"",
        "Fill \"Origin\"",
    ]);
    let mut client = adapter.client();
    let run = run(
        &mut client,
        page.request(
            "Search for Zurich and verify the selected airport and confirmation.",
            json!({"Origin":"Zurich", "Unused diagnostic canary":CANARY}),
        ),
        &["Click \"Zurich Airport (ZRH)\"", "Click \"Confirm\""],
    );
    assert_verified(&mut client, &run);
    assert_rule_count(&run.result, "supplied_fill", 1);
    assert!(adapter.decisions.lock().unwrap().iter().all(|decision| {
        !decision["selected"]
            .as_str()
            .unwrap()
            .starts_with("Fill \"Origin\"")
    }));
    assert_eq!(
        *page.events.lock().unwrap(),
        vec![
            json!({"name":"input","value":"Zurich"}),
            json!({"name":"select","value":"Zurich Airport (ZRH)"}),
            json!({"name":"confirm","value":"Zurich Airport (ZRH)"}),
        ]
    );
    assert_eq!(run.result["usage"]["steps"], 3);
    for line in evidence_records(&run.result)
        .into_iter()
        .filter(|line| line.starts_with("decision:") || line.starts_with("action_trace:"))
    {
        assert!(!line.contains(CANARY), "{line}");
        assert!(
            !line.contains("Zurich") && !line.contains("Origin"),
            "{line}"
        );
        assert!(
            !line.contains("Search for") && !line.contains("<input"),
            "{line}"
        );
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn browser_run_model_driven_native_action_has_independent_fixture_proof() {
    let fixture = matrix_fixtures::start_product("click").unwrap();
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| {
                label.contains("Activate")
                    && (label.starts_with("Click ") || label.starts_with("Submit "))
            })
            .unwrap_or_else(|| panic!("activation choice missing: {options:?}"))
    });
    let mut client = adapter.client();
    client.send(
        json!({"jsonrpc":"2.0","id":80,"method":"tools/call","params":{
            "name":"browser_run","arguments":request(&fixture)
        }}),
    );
    let response = client
        .messages
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    assert_eq!(response["id"], 80);
    let snapshot = &response["result"]["structuredContent"];
    assert!(snapshot["pending_proposal"].is_null(), "{response}");
    assert_eq!(snapshot["result"]["terminal"], "verified", "{response}");
    assert_eq!(
        snapshot["result"]["verification"]["page_checks"],
        "verified"
    );
    assert_eq!(
        snapshot["result"]["verification"]["external_effect"],
        "unknown"
    );
    assert!(fixture.verify().unwrap(), "{}", fixture.oracle().unwrap());
    assert_eq!(adapter.decisions.lock().unwrap().len(), 1);
    assert_eq!(snapshot["result"]["usage"]["steps"], 1);
    let read = client.tool("get_task", json!({"run_id":snapshot["result"]["run_id"]}));
    assert_eq!(read["result"]["structuredContent"], *snapshot);
    let bytes = super::artifact_bytes(&mut client, &snapshot["result"], "structured", 128);
    assert!(!bytes.is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn browser_run_processes_ping_busy_recovery_and_owning_request_cancellation() {
    let fixture = matrix_fixtures::start_product("click").unwrap();
    let (entered, waiting) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let adapter = Adapter::new(move |options| {
        entered.send(()).unwrap();
        let _ = released.recv_timeout(Duration::from_secs(10));
        options
            .iter()
            .position(|(_, label)| {
                label.contains("Activate")
                    && (label.starts_with("Click ") || label.starts_with("Submit "))
            })
            .unwrap_or_else(|| panic!("activation choice missing: {options:?}"))
    });
    let mut client = adapter.client();
    client.send(
        json!({"jsonrpc":"2.0","id":80,"method":"tools/call","params":{
            "name":"browser_run","arguments":request(&fixture)
        }}),
    );
    waiting.recv_timeout(Duration::from_secs(15)).unwrap();
    client.send(json!({"jsonrpc":"2.0","id":81,"method":"ping"}));
    assert_eq!(client.receive()["id"], 81);
    let busy = client.tool("start_task", json!({"request":request(&fixture)}));
    assert_eq!(busy["result"]["structuredContent"]["error"], "busy");
    let recovered = client.tool("get_task", json!({}));
    let run = recovered["result"]["structuredContent"]["result"]["run_id"].clone();
    assert!(run.is_string());
    client.send(
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":999}}),
    );
    let live = client.tool("get_task", json!({"run_id":run}));
    assert_eq!(
        live["result"]["structuredContent"]["result"]["terminal"],
        "running"
    );
    client.send(
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":80}}),
    );
    client.send(json!({"jsonrpc":"2.0","id":82,"method":"ping"}));
    assert_eq!(client.receive()["id"], 82);
    release.send(()).unwrap();
    let final_response = client
        .messages
        .recv_timeout(Duration::from_secs(8))
        .unwrap();
    assert_eq!(final_response["id"], 80);
    let result = &final_response["result"]["structuredContent"]["result"];
    assert_eq!(result["run_id"], run);
    assert_eq!(result["terminal"], "cancelled", "{final_response}");
    assert_eq!(result["usage"]["steps"], 0);
    assert!(!fixture.verify().unwrap());
    assert!(
        client.messages.try_recv().is_err(),
        "duplicate deferred response"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn browser_run_scripted_action_handoff_resumes_the_same_run() {
    let fixture = matrix_fixtures::start("hotel").unwrap();
    let adapter = Adapter::priorities(vec![
        "Click \"Find stays\"",
        "Fill \"Destination\"",
        "Select \"Design\"",
        "Check \"Free cancellation\"",
        "Click \"Casa Flora\"",
    ]);
    let mut client = adapter.client();
    client.send(
        json!({"jsonrpc":"2.0","id":80,"method":"tools/call","params":{
            "name":"browser_run","arguments":request(&fixture)
        }}),
    );
    let response = client
        .messages
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    assert_eq!(response["id"], 80);
    let snapshot = &response["result"]["structuredContent"];
    let scope = &snapshot["pending_proposal"];
    assert_eq!(scope["kind"], "beta", "{response}");
    assert_eq!(scope["classification"], "unresolved");
    assert_eq!(scope["description"], "Click \"Find stays\"");
    let run = snapshot["result"]["run_id"].clone();
    assert_eq!(scope["run_id"], run);
    assert!(
        fixture.oracle().unwrap()["observed"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["name"] != "search" && event["name"] != "property"),
        "search dispatched before review"
    );
    super::present(&mut client, scope);
    let form = client.receive();
    assert_eq!(form["method"], "elicitation/create");
    client.send(json!({"jsonrpc":"2.0","id":form["id"],"result":{"action":"accept","content":{"reviewed":true}}}));
    assert_eq!(client.receive()["id"], 3);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = client.tool("get_task", json!({"run_id":run}));
        let state = &state["result"]["structuredContent"];
        assert_eq!(state["result"]["run_id"], run);
        assert!(state["pending_proposal"].is_null(), "{state}");
        if !matches!(
            state["result"]["terminal"].as_str(),
            Some("queued" | "running")
        ) {
            assert_eq!(state["result"]["terminal"], "verified", "{state}");
            assert_eq!(
                state["result"]["verification"]["external_effect"],
                "unknown"
            );
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(fixture.verify().unwrap(), "{}", fixture.oracle().unwrap());
    assert!(
        client.messages.try_recv().is_err(),
        "browser_run replied twice"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn confirmed_task_scope_reuses_one_scope_across_native_page_transitions() {
    let pages = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&pages);
    let fixture = Loopback::serve(move |path, _| {
        let body = match path {
            "/start" => "<a href='/middle'>Continue</a>",
            "/middle" => "<a href='/finish'>Continue</a>",
            "/finish" => "<p id='status'>Complete</p>",
            _ => "",
        };
        if !body.is_empty() {
            observed.lock().unwrap().push(path.to_owned());
        }
        ("text/html".into(), format!("<!doctype html>{body}"))
    });
    let adapter = Adapter::new(|options| {
        options
            .iter()
            .position(|(_, label)| label.contains("Continue") && !label.starts_with("DONE"))
            .unwrap_or_else(|| panic!("missing native link: {options:?}"))
    });
    let mut client = adapter.client();
    let response = client.tool(
        "start_task",
        json!({"request":{
            "goal":"Follow Continue twice until Complete appears",
            "start_url":format!("{}/start", fixture.url),
            "values":{}, "privacy":{}, "require_confirmation":true,
            "limits":{"max_seconds":25,"max_steps":2,"max_provider_calls":2},
            "checks":[{"kind":"text","target":"#status","expected":"Complete"}]
        }}),
    );
    let mut snapshot = response["result"]["structuredContent"].clone();
    let run_id = snapshot["result"]["run_id"].clone();
    assert!(run_id.is_string(), "{response}");
    let mut forms = 0;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert_eq!(snapshot["result"]["run_id"], run_id);
        if snapshot["pending_proposal"].is_object() {
            let scope = &snapshot["pending_proposal"];
            forms += 1;
            assert_eq!(forms, 1, "unexpected repeated scope: {scope}");
            assert_eq!(scope["kind"], "alpha");
            assert!(
                pages.lock().unwrap().is_empty(),
                "navigation before consent"
            );
            assert!(adapter.decisions.lock().unwrap().is_empty());
            super::present(&mut client, scope);
            let form = client.receive();
            assert_eq!(form["method"], "elicitation/create");
            client.send(json!({"jsonrpc":"2.0","id":form["id"],
                "result":{"action":"accept","content":{"reviewed":true}}}));
            assert_eq!(client.receive()["id"], 3);
        } else if snapshot["result"]["timings"]["total"].is_number() {
            assert_eq!(snapshot["result"]["terminal"], "verified", "{snapshot}");
            assert_eq!(snapshot["result"]["usage"]["steps"], 2);
            assert_eq!(
                snapshot["result"]["verification"]["page_checks"],
                "verified"
            );
            break;
        }
        assert!(Instant::now() < deadline, "{snapshot}");
        thread::sleep(Duration::from_millis(10));
        snapshot = client.tool("get_task", json!({"run_id":run_id}))["result"]["structuredContent"]
            .clone();
    }
    assert_eq!(forms, 1);
    assert_eq!(*pages.lock().unwrap(), ["/start", "/middle", "/finish"]);
    assert_eq!(adapter.decisions.lock().unwrap().len(), 2);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn covered_listing_waits_for_real_targets_without_clicking_through() {
    for delayed in [true, false] {
        let script = if delayed {
            "<script>setTimeout(() => document.getElementById('mask').remove(), 1200)</script>"
        } else {
            ""
        };
        let page = Page::new(&format!(
            r#"<!doctype html><body aria-busy="true">
            <a href="/first">Branch one</a><br><a href="/second">Branch two</a>
            <div id="mask" style="position:fixed;inset:0"></div>{script}</body>"#
        ));
        let adapter = Adapter::priorities(vec![]);
        let mut client = adapter.client();
        let mut request = page.request("Read the listings.", json!({}));
        request["checks"] = json!([]);
        let result = run(&mut client, request, &[]).result;
        let calls = adapter.decisions.lock().unwrap();
        assert_eq!(calls.len(), 1, "{result}");
        let criteria = &calls[0]["request"]["questions"]["action"]["criteria"];
        for path in ["/first", "/second"] {
            assert_eq!(criteria.to_string().contains(path), delayed, "{criteria}");
        }
        if !delayed {
            assert!(
                result["evidence"]
                    .to_string()
                    .contains("code=links_covered"),
                "{result}"
            );
        }
        assert_eq!(result["usage"]["steps"], 0);
    }
}
