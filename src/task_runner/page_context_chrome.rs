//! Offline Luna wire tests. The controller follows a fixed path, so these
//! measure request sizes and coverage only, never model quality or pricing.
use super::page_context::Mode;
use super::{Provider, RunControl, execute};
use crate::provider::page_context_lab::offline_luna;
use crate::tool_contracts;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct Ordinary;
impl RunControl for Ordinary {
    fn cancelled(&self) -> bool {
        false
    }
    fn approve(&self, proposal: Value) -> Result<(), &'static str> {
        if proposal["kind"] == "alpha" || proposal["classification"] == "ordinary" {
            Ok(())
        } else {
            Err("declined")
        }
    }
}

const SECTIONS: [&str; 15] = [
    "Overview and examples",
    "Getting started",
    "Installation and setup",
    "Language reference",
    "Configuration options",
    "Command line tools",
    "Working with data",
    "Performance guidelines",
    "Compatibility notes",
    "Frequently asked questions",
    "Troubleshooting",
    "Testing and debugging",
    "Version history",
    "Community resources",
    "Glossary and index",
];

fn links(count: usize) -> String {
    SECTIONS[..count]
        .iter()
        .enumerate()
        .map(|(index, text)| format!("<a href='/section/{index}'>{text}</a>"))
        .collect()
}

struct Scenario {
    goal: String,
    start: String,
    next: String,
    scroll: bool,
    // Extra click on a link in the replaced prefix for the regression case.
    follow_prefix: bool,
}

#[derive(Default, Debug)]
struct Sizes {
    chrome_restarts: usize,
    calls: usize,
    baseline: usize,
    candidate: usize,
    sent: usize,
    alternate: usize,
    alternate_bytes: usize,
    replaced: Vec<usize>,
}

fn decode(bytes: &[u8]) -> (Value, Vec<String>) {
    let body: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(body["model"], "gpt-6-luna");
    let choices = body["questions"][0]["choices"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, choice)| {
            assert_eq!(choice["value"], format!("c{i}"));
            choice["description"].as_str().unwrap().to_owned()
        })
        .collect();
    (
        serde_json::from_str(body["input"].as_str().unwrap()).unwrap(),
        choices,
    )
}

// Read only the current serialized request to recover the missing lines.
fn restored(bytes: &[u8]) -> Value {
    let (mut state, choices) = decode(bytes);
    let text = state["page"]["page"]["text"].as_str().unwrap();
    let (marker, tail) = text.split_once('\n').unwrap();
    let n: usize = marker.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert_eq!(
        marker,
        format!("[First {n} lines match the labels of the first {n} actions, in order]")
    );
    let mut original = String::new();
    for choice in &choices[..n] {
        let quoted = choice.strip_prefix("Click ").unwrap();
        let label = serde_json::Deserializer::from_str(quoted)
            .into_iter::<String>()
            .next()
            .unwrap()
            .unwrap();
        original.push_str(&label);
        original.push('\n');
    }
    original.push_str(tail);
    state["page"]["page"]["text"] = json!(original);
    state
}

fn run(scenario: Scenario, mode: Mode, checked: bool) -> Sizes {
    let Scenario {
        goal,
        start,
        next,
        scroll,
        follow_prefix,
    } = scenario;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let final_path = if follow_prefix { "/section/0" } else { "/next" };
    let expected = format!("{origin}{final_path}");
    let mut arguments = json!({"start_url":format!("{origin}/"),"goal":goal,
        "limits":{"max_seconds":30,"max_steps":5,"max_provider_calls":5}});
    if checked {
        arguments["checks"] = json!([{"kind":"route","expected":expected}]);
    }
    tool_contracts::validate("browser_run", &arguments).unwrap();
    let request = tool_contracts::browser_run_request(&arguments);

    let paths = Mutex::new(Vec::new());
    let stats = Arc::new(Mutex::new(Sizes::default()));
    let captured = stats.clone();
    let result = thread::scope(|scope| {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let handle = |mut socket: std::net::TcpStream| {
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines();
            let Some(Ok(first)) = lines.next() else {
                return;
            };
            if !lines
                .map_while(Result::ok)
                .take(128)
                .any(|line| line.is_empty())
            {
                return;
            }
            let path = first.split_whitespace().nth(1).unwrap();
            let page = match path {
                "/" => start.as_str(),
                "/next" => next.as_str(),
                "/section/0" => "<h1>Examples</h1>",
                "/favicon.ico" => "",
                _ => panic!("unexpected route {path}"),
            };
            if !page.is_empty() {
                paths.lock().unwrap().push(path.to_owned());
            }
            let body = format!(
                "<!doctype html><meta charset=utf-8><style>a{{display:block;width:fit-content}}</style>{page}"
            );
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        };
        // A speculative idle socket must not delay the document request.
        scope.spawn(move || {
            while matches!(
                stopped.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        scope.spawn(move || handle(socket));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        let outcome = offline_luna(
            mode,
            move |wire, measurement| {
                let (input, choices) = decode(wire);
                let mut sizes = captured.lock().unwrap();
                sizes.calls += 1;
                sizes.sent += wire.len();
                let mut target = wire.len();
                let m = measurement.expect("missing lab measurement");
                assert_eq!(m.mode, mode);
                sizes.baseline += m.baseline.len();
                assert_eq!(choices, decode(&m.baseline).1);
                if m.reason == "eligible" {
                    let candidate = m.candidate.as_deref().unwrap();
                    assert_eq!(restored(candidate), decode(&m.baseline).0);
                    assert_eq!(decode(candidate).1, choices);
                    target = candidate.len();
                    let call = sizes.calls;
                    sizes.replaced.push(call);
                    if matches!(mode, Mode::B1) {
                        assert_eq!(wire, candidate);
                    }
                } else if m.reason == "no_match" {
                    sizes.alternate += 1;
                    sizes.alternate_bytes += m.baseline.len() - m.candidate.as_ref().unwrap().len();
                }
                if m.reason != "eligible" || matches!(mode, Mode::Shadow) {
                    assert_eq!(wire, m.baseline);
                }
                sizes.candidate += target;
                let step = sizes.calls - 1;
                let prefix = if scroll && step == 0 {
                    "Scroll down"
                } else if step == usize::from(scroll) {
                    "Click \"Open"
                } else if follow_prefix && step == 1 {
                    "Click \"Overview and examples\""
                } else {
                    assert!(
                        input["page"]["page"]["text"]
                            .as_str()
                            .unwrap()
                            .contains(if follow_prefix { "Examples" } else { "Result" })
                    );
                    "DONE"
                };
                choices
                    .iter()
                    .position(|c| c.starts_with(prefix))
                    .unwrap_or_else(|| panic!("missing {prefix} in {choices:?}"))
            },
            || {
                // Retry only pre-task Chrome setup in the development screen.
                // Each execute creates a fresh isolated browser and session.
                let launch = || execute(&request, Provider::Luna, &Ordinary);
                let mut outcome = launch();
                for _ in 0..2 {
                    if mode != Mode::Shadow
                        || outcome.terminal != "failed"
                        || outcome.reason.as_deref() != Some("execution_failed")
                        || outcome.usage["calls"] != 0
                        || stats.lock().unwrap().calls != 0
                        || !paths.lock().unwrap().is_empty()
                        || !matches!(outcome.evidence.as_slice(), [message] if matches!(message.as_str(),
                            "browser:stage=cdp_ready code=connection_failed" |
                            "browser:stage=cdp_ready code=endpoint_timeout"))
                    {
                        break;
                    }
                    stats.lock().unwrap().chrome_restarts += 1;
                    eprintln!(
                        "Chrome setup restart before first request: {}",
                        outcome.evidence[0]
                    );
                    outcome = launch();
                }
                outcome
            },
        );
        drop(stop);
        outcome
    });
    assert_eq!(
        result.terminal,
        if checked {
            "verified"
        } else {
            "completed_unverified"
        },
        "{:?} {:?}",
        result.reason,
        result.evidence
    );
    assert_eq!(result.last_url.as_deref(), Some(expected.as_str()));
    let mut visits = vec!["/", "/next"];
    if follow_prefix {
        visits.push(final_path);
    }
    assert_eq!(paths.into_inner().unwrap(), visits);
    let sizes = Arc::into_inner(stats).unwrap().into_inner().unwrap();
    assert_eq!(
        sizes.calls,
        2 + usize::from(scroll) + usize::from(follow_prefix) - usize::from(checked)
    );
    assert_eq!(result.usage["calls"], sizes.calls);
    assert_eq!(result.usage["input_bytes"], sizes.sent);
    sizes
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn ordinary_navigation() {
    let menu = links(15).replace("Language reference", "Language reference; path syntax");
    let case = || Scenario {
        goal: "Open the chapter and then follow Overview and examples.".into(),
        start: format!("{menu}<h1>Index</h1><a href=/next>Open chapter</a>"),
        next: format!("{menu}<h1>Chapter contents</h1>"),
        scroll: false,
        follow_prefix: true,
    };
    let b = run(case(), Mode::B1, false);
    assert_eq!(b.replaced, [2]);
    assert_eq!(b.sent, b.candidate);
    assert!(b.sent < b.baseline);
    let checked = run(case(), Mode::B1, true);
    assert!(checked.replaced.is_empty());
    assert_eq!(checked.sent, checked.baseline);
}

// Each topic uses the same menu size across the five classes. Keep this
// development set independent of the forced positive above and paid holdouts.
#[cfg(feature = "page-context-lab")]
#[test]
#[ignore = "50 Chrome sessions, offline page context development screen"]
fn shadow_screen() {
    let topics = [
        ("Maps", 0),
        ("Reports", 2),
        ("Scripts", 4),
        ("Samples", 5),
        ("Images", 7),
        ("Tables", 8),
        ("Charts", 10),
        ("Diagrams", 12),
        ("Fonts", 14),
        ("Templates", 15),
    ];
    let mut all = Vec::new();
    for kind in ["docs", "catalog", "article", "scroll", "route"] {
        let mut rows = Vec::new();
        for (topic, count) in topics {
            let menu = links(count);
            let (goal, content) = match kind {
                "docs" => (
                    format!("Open the {topic} chapter."),
                    format!("<h1>Documentation</h1><p>See the {topic} tutorial below.</p>"),
                ),
                "catalog" => (
                    format!("Find the available {topic} edition below $20."),
                    format!(
                        "<h1>{topic} editions</h1><p>Extended, $40</p><a href='/extended'>View extended</a><p>Standard, $15 in stock</p>"
                    ),
                ),
                "article" => (
                    format!("Read the review and follow its recommended {topic} guide."),
                    format!(
                        "<h1>{topic} review</h1><p>The new edition covers current standards. We recommend the new guide over the archived edition.</p><a href='/archive'>Archived edition</a>"
                    ),
                ),
                "scroll" => (
                    format!("Scroll down to the {topic} appendix and open it."),
                    format!(
                        "<h1>{topic} contents</h1><div style='height:calc(100vh - 60px)'></div><p>Appendix</p>"
                    ),
                ),
                "route" => (
                    format!("Go to the {topic} page."),
                    "<h1>Directory</h1>".to_owned(),
                ),
                _ => unreachable!(),
            };
            let destination_menu = if kind == "route" {
                String::new()
            } else {
                menu.clone()
            };
            let scenario = Scenario {
                goal,
                start: format!(
                    "<title>Library</title>{menu}{content}<a href='/next'>Open {topic}</a>"
                ),
                next: format!(
                    "<title>{topic}</title>{destination_menu}<h1>Result for {topic}</h1>"
                ),
                scroll: kind == "scroll",
                follow_prefix: false,
            };
            let sizes = run(scenario, Mode::Shadow, false);
            assert_eq!(sizes.sent, sizes.baseline);
            rows.push(sizes);
        }
        report(kind, &rows);
        all.extend(rows);
    }
    assert_eq!(all.len(), 50);
    report("all", &all);

    fn report(kind: &str, rows: &[Sizes]) {
        let sum = |field: fn(&Sizes) -> usize| rows.iter().map(field).sum::<usize>();
        let covered = rows.iter().filter(|row| !row.replaced.is_empty()).count();
        let a = sum(|row| row.baseline);
        let b = sum(|row| row.candidate);
        println!(
            "{}",
            json!({"class":kind,"tasks":rows.len(),"covered":covered,
            "chrome_restarts":sum(|r|r.chrome_restarts),
            "calls":sum(|r|r.calls),"eligible":sum(|r|r.replaced.len()),"baseline_bytes":a,"candidate_bytes":b,
            "no_match_calls":sum(|r|r.alternate),"no_match_extra_bytes":sum(|r|r.alternate_bytes),
            "meets_screen_thresholds":covered*5>=rows.len() && (a-b)*20>=a})
        );
    }
}
