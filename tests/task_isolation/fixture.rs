use crate::{Fault, State};
use decision_browser_rust_cdp::browser::BrowserResult;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_HEADER: usize = 8192;
const MAX_BODY: usize = 4096;
const MAX_CONNECTIONS: usize = 16;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct Fixture {
    pub url: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<BrowserResult<()>>>,
}

impl Fixture {
    pub fn start(ids: &[&str; 6], fault: Fault) -> BrowserResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        Self::start_on(listener, Arc::new(AtomicBool::new(false)), ids, fault)
    }

    fn start_on(
        listener: TcpListener,
        stop: Arc<AtomicBool>,
        ids: &[&str; 6],
        fault: Fault,
    ) -> BrowserResult<Self> {
        let rows = ids
            .iter()
            .map(|id| (id.to_string(), json!({"title":"Отчёт","status":"open"})))
            .collect();
        let state = Arc::new(Mutex::new(State {
            rows,
            history: vec![],
        }));
        let page = include_str!("board.html")
            .replace("__IDS__", &serde_json::to_string(ids)?)
            .replace(
                "__UI_ONLY__",
                if fault == Fault::UiOnly {
                    "true"
                } else {
                    "false"
                },
            );
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/", listener.local_addr()?);
        let stopped = Arc::clone(&stop);
        let shared = Arc::clone(&state);
        let worker = thread::spawn(move || {
            let mut connections: Vec<JoinHandle<BrowserResult<()>>> = vec![];
            let mut failure = None;
            // On shutdown, drain already queued requests before comparing the final
            // journal. A client can send a complete save without reading its reply.
            let mut drain_budget = MAX_CONNECTIONS;
            loop {
                let mut index = 0;
                while index < connections.len() {
                    if connections[index].is_finished() {
                        let result = join_connection(connections.swap_remove(index));
                        if let Err(error) = result {
                            failure.get_or_insert(error);
                        }
                    } else {
                        index += 1;
                    }
                }
                let draining = stopped.load(Ordering::Acquire);
                match listener.accept() {
                    Ok((stream, _)) => {
                        if draining {
                            if drain_budget == 0 {
                                failure.get_or_insert_with(|| "fixture did not quiesce".into());
                                break;
                            }
                            drain_budget -= 1;
                        }
                        if connections.len() >= MAX_CONNECTIONS {
                            failure
                                .get_or_insert_with(|| "fixture connection limit exceeded".into());
                            continue;
                        }
                        let page = page.clone();
                        let state = Arc::clone(&shared);
                        let stop = Arc::clone(&stopped);
                        connections.push(thread::spawn(move || {
                            serve(stream, &page, &state, fault, &stop)
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if draining {
                            break;
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => {
                        failure.get_or_insert_with(|| error.into());
                        break;
                    }
                }
            }
            for connection in connections {
                if let Err(error) = join_connection(connection) {
                    failure.get_or_insert(error);
                }
            }
            match failure {
                Some(error) => Err(error),
                None => Ok(()),
            }
        });
        Ok(Self {
            url,
            state,
            stop,
            worker: Some(worker),
        })
    }

    pub fn snapshot(&self) -> BrowserResult<State> {
        Ok(self
            .state
            .lock()
            .map_err(|_| "fixture state lock poisoned")?
            .clone())
    }

    pub fn finish(mut self) -> BrowserResult<State> {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            join_connection(worker)?;
        }
        self.snapshot()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            // Explicit finish propagates errors. Drop still joins every worker on unwind.
            let _ = worker.join();
        }
    }
}

fn join_connection(worker: JoinHandle<BrowserResult<()>>) -> BrowserResult<()> {
    worker.join().map_err(|_| "fixture worker panicked")?
}

fn reply(stream: &mut TcpStream, code: u16, content_type: &str, body: &str) -> BrowserResult<()> {
    write!(
        stream,
        "HTTP/1.1 {code} Fixture\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn rejected(state: &Mutex<State>, payload: &Value) -> BrowserResult<()> {
    let mut state = state.lock().map_err(|_| "fixture state lock poisoned")?;
    let seq = state.history.len() + 1;
    state.history.push(json!({"seq":seq,"id":payload["id"],"status":payload["status"],"result":"rejected","operations":[]}));
    Ok(())
}

fn read_chunk(
    stream: &mut TcpStream,
    bytes: &mut Vec<u8>,
    deadline: Instant,
    stop: &AtomicBool,
) -> BrowserResult<bool> {
    loop {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        let mut chunk = [0; 2048];
        let draining = stop.load(Ordering::Acquire);
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(false),
            Ok(count) => {
                bytes.extend_from_slice(&chunk[..count]);
                return Ok(true);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                // Only abandon idle connections. Read buffered bytes first.
                if draining && bytes.is_empty() {
                    return Ok(false);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
}

fn serve(
    mut stream: TcpStream,
    page: &str,
    state: &Mutex<State>,
    fault: Fault,
    stop: &AtomicBool,
) -> BrowserResult<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(20)))?;
    stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut bytes = Vec::new();
    let boundary = loop {
        if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break index + 4;
        }
        if bytes.len() >= MAX_HEADER || !read_chunk(&mut stream, &mut bytes, deadline, stop)? {
            // Chrome can open a speculative connection without sending a request.
            if bytes.starts_with(b"POST /save ") {
                rejected(state, &Value::Null)?;
            }
            return Ok(());
        }
    };
    let header = String::from_utf8_lossy(&bytes[..boundary]);
    let mut first = header.lines().next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default();
    let target = first.next().unwrap_or_default();
    let saving = method == "POST" && target == "/save";
    let reading_board = method == "GET" && target == "/";
    let lengths: Vec<_> = header
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse::<usize>())
        .collect();
    let chunked = header
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .any(|(name, _)| name.eq_ignore_ascii_case("transfer-encoding"));
    let length = match lengths.as_slice() {
        [] => Some(0),
        [Ok(length)] => Some(*length),
        _ => None,
    };
    let invalid = boundary > MAX_HEADER || chunked || length.is_none_or(|size| size > MAX_BODY);
    if invalid {
        if saving {
            rejected(state, &Value::Null)?;
        }
        return reply(
            &mut stream,
            400,
            "application/json",
            "{\"error\":\"invalid request framing\"}",
        );
    }
    let length = length.unwrap();
    while bytes.len() < boundary + length {
        if !read_chunk(&mut stream, &mut bytes, deadline, stop)? {
            if saving {
                rejected(state, &Value::Null)?;
            }
            return Ok(());
        }
    }
    if saving {
        let payload = serde_json::from_slice::<Value>(&bytes[boundary..boundary + length])
            .unwrap_or(Value::Null);
        return save(&mut stream, state, fault, payload);
    }
    if reading_board {
        return reply(&mut stream, 200, "text/html; charset=utf-8", page);
    }
    reply(
        &mut stream,
        404,
        "application/json",
        "{\"error\":\"not found\"}",
    )
}

fn apply(state: &mut State, id: &str, status: &str, source: &str) -> Value {
    let row = state.rows.get_mut(id).expect("validated task ID");
    let before = row["status"].as_str().expect("fixture status").to_owned();
    row["status"] = json!(status);
    json!({"id":id,"before":before,"after":status,"source":source,
        "result":if before == status {"noop"} else {"changed"}})
}

fn save(
    stream: &mut TcpStream,
    state: &Mutex<State>,
    fault: Fault,
    payload: Value,
) -> BrowserResult<()> {
    let mut state = state.lock().map_err(|_| "fixture state lock poisoned")?;
    let seq = state.history.len() + 1;
    let valid = payload.as_object().is_some_and(|fields| fields.len() == 2)
        && payload["id"]
            .as_str()
            .is_some_and(|id| state.rows.contains_key(id))
        && matches!(payload["status"].as_str(), Some("open" | "done"));
    if !valid {
        state.history.push(json!({"seq":seq,"id":payload["id"],"status":payload["status"],"result":"rejected","operations":[]}));
        drop(state);
        return reply(
            stream,
            400,
            "application/json",
            "{\"error\":\"invalid save\"}",
        );
    }
    let id = payload["id"].as_str().unwrap();
    let status = payload["status"].as_str().unwrap();
    let actual = if fault == Fault::Misdirect && id == "TASK-103" {
        "TASK-104"
    } else {
        id
    };
    let mut operations = vec![apply(&mut state, actual, status, "direct")];
    let mut changes = json!({id:status});
    if fault == Fault::Cascade && id == "TASK-103" {
        operations.push(apply(&mut state, "TASK-104", "done", "cascade"));
        changes["TASK-104"] = json!("done");
    }
    state
        .history
        .push(json!({"seq":seq,"id":id,"status":status,"result":"ok","operations":operations}));
    let response = json!({"id":id,"ack":seq,"changes":changes}).to_string();
    if fault == Fault::StoreOnly && id == "TASK-103" {
        // This injected defect deliberately bypasses operation recording.
        state
            .rows
            .get_mut("TASK-104")
            .expect("fault requires board A")["status"] = json!("done");
    }
    drop(state);
    reply(stream, 200, "application/json", &response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IDS_A, IDS_B};

    fn client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
    }

    fn submit(fixture: &Fixture, id: &str, status: &str) -> Value {
        let response = client()
            .post(format!("{}save", fixture.url))
            .header("Content-Type", "application/json")
            .body(json!({"id":id,"status":status}).to_string())
            .send()
            .unwrap();
        assert_eq!(response.status(), 200);
        serde_json::from_str(&response.text().unwrap()).unwrap()
    }

    #[test]
    fn http_initial_boards_and_reads_have_no_effect() {
        for ids in [&IDS_A, &IDS_B] {
            let fixture = Fixture::start(ids, Fault::None).unwrap();
            let initial = fixture.snapshot().unwrap();
            assert_eq!(initial.rows.len(), 6);
            assert!(initial.history.is_empty());
            assert!(
                initial
                    .rows
                    .values()
                    .all(|row| row == &json!({"title":"Отчёт","status":"open"}))
            );
            for id in ids {
                assert!(initial.rows.contains_key(*id));
            }
            let page = client().get(&fixture.url).send().unwrap().text().unwrap();
            for id in ids {
                assert!(page.contains(id));
            }
            assert!(!page.contains("__IDS__"));
            assert!(!page.contains("__UI_ONLY__"));
            assert_eq!(
                client()
                    .get(format!("{}events", fixture.url))
                    .send()
                    .unwrap()
                    .status(),
                404
            );
            assert_eq!(fixture.finish().unwrap(), initial);
        }
    }

    #[test]
    fn http_faults_keep_response_storage_and_operations_distinct() {
        for fault in [
            Fault::None,
            Fault::Cascade,
            Fault::UiOnly,
            Fault::StoreOnly,
            Fault::Misdirect,
        ] {
            let fixture = Fixture::start(&IDS_A, fault).unwrap();
            let response = submit(&fixture, "TASK-103", "done");
            let state = fixture.snapshot().unwrap();
            let actual = if fault == Fault::Misdirect {
                "TASK-104"
            } else {
                "TASK-103"
            };
            let mut expected_rows: std::collections::BTreeMap<String, Value> = IDS_A
                .iter()
                .map(|id| (id.to_string(), json!({"title":"Отчёт","status":"open"})))
                .collect();
            expected_rows.get_mut(actual).unwrap()["status"] = json!("done");
            if matches!(fault, Fault::Cascade | Fault::StoreOnly) {
                expected_rows.get_mut("TASK-104").unwrap()["status"] = json!("done");
            }
            assert_eq!(state.rows, expected_rows, "{fault:?}");
            let mut operations = vec![
                json!({"id":actual,"before":"open","after":"done","source":"direct","result":"changed"}),
            ];
            let mut changes = json!({"TASK-103":"done"});
            if fault == Fault::Cascade {
                operations.push(json!({"id":"TASK-104","before":"open","after":"done","source":"cascade","result":"changed"}));
                changes["TASK-104"] = json!("done");
            }
            assert_eq!(response, json!({"id":"TASK-103","ack":1,"changes":changes}));
            assert_eq!(
                state.history,
                vec![
                    json!({"seq":1,"id":"TASK-103","status":"done","result":"ok","operations":operations})
                ]
            );
            assert_eq!(fixture.finish().unwrap(), state);
        }
    }

    #[test]
    fn http_rollback_and_noop_retain_every_request() {
        let fixture = Fixture::start(&IDS_A, Fault::None).unwrap();
        for (index, (id, status)) in [
            ("TASK-104", "done"),
            ("TASK-104", "open"),
            ("TASK-103", "done"),
            ("TASK-103", "done"),
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(submit(&fixture, id, status)["ack"], index + 1);
        }
        let state = fixture.finish().unwrap();
        assert_eq!(state.rows["TASK-104"]["status"], "open");
        assert_eq!(state.rows["TASK-103"]["status"], "done");
        let history: Vec<_> = state
            .history
            .iter()
            .map(|entry| {
                (
                    &entry["seq"],
                    &entry["id"],
                    &entry["operations"][0]["before"],
                    &entry["operations"][0]["after"],
                    &entry["operations"][0]["result"],
                )
            })
            .collect();
        assert_eq!(
            json!(history),
            json!([
                [1, "TASK-104", "open", "done", "changed"],
                [2, "TASK-104", "done", "open", "changed"],
                [3, "TASK-103", "open", "done", "changed"],
                [4, "TASK-103", "done", "done", "noop"]
            ])
        );
    }

    #[test]
    fn http_rejected_saves_are_recorded_without_changing_rows() {
        let fixture = Fixture::start(&IDS_A, Fault::None).unwrap();
        let initial = fixture.snapshot().unwrap();
        let payloads = [
            "{",
            r#"{"id":"TASK-999","status":"done"}"#,
            r#"{"id":"TASK-103","status":"invalid"}"#,
            r#"{"id":"TASK-103","status":"done","extra":true}"#,
        ];
        for payload in payloads {
            assert_eq!(
                client()
                    .post(format!("{}save", fixture.url))
                    .body(payload)
                    .send()
                    .unwrap()
                    .status(),
                400
            );
        }
        let state = fixture.finish().unwrap();
        assert_eq!(state.rows, initial.rows);
        assert_eq!(state.history.len(), payloads.len());
        for (index, entry) in state.history.iter().enumerate() {
            assert_eq!(entry["seq"], index + 1);
            assert_eq!(entry["result"], "rejected");
            assert_eq!(entry["operations"], json!([]));
        }
        assert_eq!(state.history[0]["id"], Value::Null);
        assert_eq!(state.history[1]["id"], "TASK-999");
    }

    #[test]
    fn http_oversized_and_duplicate_length_requests_cannot_write() {
        let fixture = Fixture::start(&IDS_A, Fault::None).unwrap();
        for framing in [
            "Content-Length: 4097\r\n",
            "Content-Length: 1\r\nContent-Length: 1\r\n",
            "Transfer-Encoding: chunked\r\n",
        ] {
            let address = fixture
                .url
                .trim_start_matches("http://")
                .trim_end_matches('/');
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(
                stream,
                "POST /save HTTP/1.1\r\nHost: localhost\r\n{framing}\r\n"
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.1 400"), "{response}");
        }
        let state = fixture.finish().unwrap();
        assert_eq!(state.history.len(), 3);
        assert!(
            state
                .history
                .iter()
                .all(|entry| entry["result"] == "rejected")
        );
        assert!(state.rows.values().all(|row| row["status"] == "open"));
    }

    #[test]
    fn http_idle_connections_do_not_block_saves_or_shutdown() {
        let fixture = Fixture::start(&IDS_A, Fault::None).unwrap();
        let address = fixture
            .url
            .trim_start_matches("http://")
            .trim_end_matches('/');
        let _idle = TcpStream::connect(address).unwrap();
        let started = Instant::now();
        submit(&fixture, "TASK-103", "done");
        assert!(started.elapsed() < REQUEST_TIMEOUT);
        let expected = fixture.snapshot().unwrap();
        let started = Instant::now();
        assert_eq!(fixture.finish().unwrap(), expected);
        assert!(started.elapsed() < REQUEST_TIMEOUT);
    }

    #[test]
    fn http_shutdown_records_a_save_already_sent_without_waiting_for_its_reply() {
        // Queue the request before the worker can accept it. Its very first
        // iteration must see the stop signal, regardless of thread scheduling.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let body = r#"{"id":"TASK-103","status":"done"}"#;
        let request = format!(
            "POST /save HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let stopped = Arc::new(AtomicBool::new(true));
        let fixture = Fixture::start_on(listener, stopped, &IDS_A, Fault::None).unwrap();
        let state = fixture.finish().unwrap();
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.rows["TASK-103"]["status"], "done");
    }

    #[test]
    fn http_instances_do_not_share_rows_or_history() {
        let first = Fixture::start(&IDS_A, Fault::None).unwrap();
        let second = Fixture::start(&IDS_A, Fault::None).unwrap();
        assert_ne!(first.url, second.url);
        let initial = second.snapshot().unwrap();
        submit(&first, "TASK-103", "done");
        assert_eq!(second.finish().unwrap(), initial);
        assert_eq!(first.finish().unwrap().history.len(), 1);
    }
}
