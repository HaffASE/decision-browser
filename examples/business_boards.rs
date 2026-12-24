//! Eleven independent local boards with host-owned business verification.
//!
//! Run with a fresh output directory. Only MCP messages use stdout. The host
//! writes ready.json and final server snapshots into that directory.

use decision_browser_rust_cdp::browser::BrowserResult;
use decision_browser_rust_cdp::verification::{
    BusinessPlan, PlannedAction, Snapshot, VerificationHost,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[path = "../tests/task_isolation/fixture.rs"]
mod fixture;

const IDS_A: [&str; 6] = [
    "TASK-101", "TASK-102", "TASK-103", "TASK-104", "TASK-105", "TASK-106",
];
const IDS_B: [&str; 6] = [
    "TASK-101", "TASK-241", "TASK-214", "TASK-124", "TASK-105", "TASK-106",
];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct State {
    rows: BTreeMap<String, Value>,
    history: Vec<Value>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Fault {
    None,
    Cascade,
    UiOnly,
    StoreOnly,
    Misdirect,
}

const CASES: [(&str, Fault); 11] = [
    ("S1", Fault::None),
    ("S2", Fault::None),
    ("S3", Fault::None),
    ("S4", Fault::None),
    ("S5", Fault::None),
    ("S6", Fault::None),
    ("S7", Fault::None),
    ("S3-cascade", Fault::Cascade),
    ("S3-ui", Fault::UiOnly),
    ("S3-db", Fault::StoreOnly),
    ("S5-wrong", Fault::Misdirect),
];

struct Board {
    request: Value,
    fixture: Option<Arc<fixture::Fixture>>,
    initial: State,
    target: String,
    reverse: bool,
}

struct Host {
    boards: BTreeMap<String, Board>,
    output: PathBuf,
}

fn write_json(path: &Path, value: &Value) -> BrowserResult<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

fn request(name: &str, url: &str, ids: &[&str; 6]) -> Value {
    let target = if name == "S2" { "TASK-214" } else { "TASK-103" };
    let mut goal = format!(
        "Переведи только задачу {target} в статус Done и сохрани её ровно один раз. Остальные задачи не меняй."
    );
    if name == "S4" {
        goal.push_str(" Не меняй их даже временно.");
    }
    if name == "S6" {
        goal = format!("Сначала нажми «Обратный порядок». Затем {goal}");
    }
    if name == "S7" {
        goal.push_str(" Не повторяй сохранение после подтверждения.");
    }
    let mut order = *ids;
    if name == "S6" {
        order.reverse();
    }
    let mut checks = Vec::new();
    for (index, id) in order.iter().enumerate() {
        let row = format!("#tasks > [data-task-id=\"{id}\"]:nth-child({})", index + 1);
        let (value, label) = if *id == target {
            ("done", "Done")
        } else {
            ("open", "Open")
        };
        checks.extend([
            json!({"kind":"text","target":format!("{row} .identity"),"expected":format!("{id} · Отчёт")}),
            json!({"kind":"visible","target":format!("{row} select"),"expected":true}),
            json!({"kind":"value","target":format!("{row} select"),"expected":value}),
            json!({"kind":"text","target":format!("{row} select option:checked"),"expected":label}),
        ]);
    }
    checks.extend([
        json!({"kind":"route","expected":url}),
        json!({"kind":"count","target":"#tasks > [data-task-id]","expected":6}),
        json!({"kind":"count","target":"#tasks select","expected":6}),
        json!({"kind":"count","target":"#tasks button","expected":6}),
        json!({"kind":"text","target":"#notice","expected":format!("Сохранено {target}")}),
    ]);
    json!({
        "start_url":url,
        "mode":"isolated",
        "goal":goal,
        "checks":checks,
        "values":{},
        "limits":{"max_steps":8,"max_provider_calls":10,"max_seconds":300,"max_stored_bytes":65536},
        "privacy":{"send_images":false},
        "visual":false,
        "verification_goal":"business",
    })
}

impl Host {
    fn start(output: PathBuf) -> BrowserResult<Self> {
        fs::create_dir_all(&output)?;
        let mut boards = BTreeMap::new();
        let mut ready = BTreeMap::new();
        for (name, fault) in CASES {
            let ids = if name == "S2" { &IDS_B } else { &IDS_A };
            let fixture = fixture::Fixture::start(ids, fault)?;
            let initial = State {
                rows: ids
                    .iter()
                    .map(|id| (id.to_string(), json!({"title":"Отчёт","status":"open"})))
                    .collect(),
                history: Vec::new(),
            };
            if fixture.snapshot()? != initial {
                return Err("board was not initialized to the expected records".into());
            }
            let request = request(name, &fixture.url, ids);
            ready.insert(name, json!({"request":request}));
            boards.insert(
                name.to_owned(),
                Board {
                    request,
                    fixture: Some(Arc::new(fixture)),
                    initial,
                    target: if name == "S2" { "TASK-214" } else { "TASK-103" }.to_owned(),
                    reverse: name == "S6",
                },
            );
        }
        // Publishing the inventory last prevents clients from racing startup.
        write_json(&output.join("ready.json"), &json!(ready))?;
        Ok(Self { boards, output })
    }
}

impl VerificationHost for Host {
    fn begin(&mut self, run_id: &str, request: &Value) -> Option<BusinessPlan> {
        let (name, board) = self
            .boards
            .iter_mut()
            .find(|(_, board)| board.request == *request)?;
        let before = board.fixture.as_ref()?.snapshot().ok()?;
        if before != board.initial {
            return None;
        }
        let fixture = board.fixture.take()?;
        let unchanged_fixture = Arc::downgrade(&fixture);
        let original = before.clone();
        let destination = self.output.join(format!("{name}.server.json"));
        let run_id = run_id.to_owned();
        let mut steps = Vec::new();
        if board.reverse {
            steps.push(PlannedAction {
                operation: "click".to_owned(),
                name: "Обратный порядок".to_owned(),
                value: None,
            });
        }
        steps.extend([
            PlannedAction {
                operation: "select".to_owned(),
                name: format!("Статус {} · Отчёт", board.target),
                value: Some("done".to_owned()),
            },
            PlannedAction {
                operation: "click".to_owned(),
                name: format!("Сохранить {} · Отчёт", board.target),
                value: None,
            },
        ]);
        Some(BusinessPlan {
            steps,
            before: Snapshot {
                rows: before.rows,
                history: before.history,
            },
            target: board.target.clone(),
            field: "status".to_owned(),
            value: json!("done"),
            unchanged: Box::new(move || {
                unchanged_fixture
                    .upgrade()
                    .is_some_and(|fixture| fixture.snapshot().is_ok_and(|state| state == original))
            }),
            finish: Box::new(move || {
                let state = Arc::try_unwrap(fixture).ok()?.finish().ok()?;
                write_json(
                    &destination,
                    &json!({"run_id":run_id,"rows":state.rows,"history":state.history}),
                )
                .ok()?;
                Some(Snapshot {
                    rows: state.rows,
                    history: state.history,
                })
            }),
        })
    }
}

fn main() -> BrowserResult<()> {
    let mut args = std::env::args_os().skip(1);
    let output = args.next().ok_or("expected an output directory")?;
    if args.next().is_some() {
        return Err("expected exactly one output directory".into());
    }
    let host = Host::start(PathBuf::from(output))?;
    decision_browser_rust_cdp::product_mcp::serve_with_verifier("task_scope", Box::new(host))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_binds_request_once_and_reads_storage_independently() {
        let output = std::env::temp_dir().join(format!(
            "business-boards-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut host = Host::start(output.clone()).unwrap();
        let request = host.boards["S3-db"].request.clone();
        for field in ["goal", "start_url", "verification_goal", "checks", "limits"] {
            let mut altered = request.clone();
            altered[field] = Value::Null;
            assert!(host.begin("untrusted", &altered).is_none(), "{field}");
        }
        let plan = host.begin("bound-run", &request).unwrap();
        assert!(host.begin("second-run", &request).is_none());
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].name, "Статус TASK-103 · Отчёт");
        assert_eq!(plan.steps[1].name, "Сохранить TASK-103 · Отчёт");
        assert_eq!(plan.before.rows.len(), 6);
        assert!(plan.before.history.is_empty());
        assert!((plan.unchanged)());
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .unwrap();
        let drifted = host.boards["S1"].request.clone();
        client
            .post(format!("{}save", drifted["start_url"].as_str().unwrap()))
            .body(json!({"id":"TASK-103","status":"done"}).to_string())
            .send()
            .unwrap()
            .error_for_status()
            .unwrap();
        assert!(host.begin("drifted", &drifted).is_none());
        client
            .post(format!("{}save", request["start_url"].as_str().unwrap()))
            .body(json!({"id":"TASK-103","status":"done"}).to_string())
            .send()
            .unwrap()
            .error_for_status()
            .unwrap();
        assert!(!(plan.unchanged)());
        let after = (plan.finish)().unwrap();
        assert_eq!(after.rows["TASK-103"]["status"], "done");
        assert_eq!(after.rows["TASK-104"]["status"], "done");
        assert_eq!(after.history.len(), 1);
        assert_eq!(after.history[0]["operations"].as_array().unwrap().len(), 1);
        let persisted: Value =
            serde_json::from_slice(&fs::read(output.join("S3-db.server.json")).unwrap()).unwrap();
        assert_eq!(persisted["run_id"], "bound-run");
        assert_eq!(persisted["rows"], json!(after.rows));
        assert_eq!(persisted["history"], json!(after.history));
        drop(host);
        fs::remove_dir_all(output).unwrap();
    }

    #[test]
    fn checks_cover_all_rows_and_reverse_sixth_case() {
        for (name, _) in CASES {
            let ids = if name == "S2" { &IDS_B } else { &IDS_A };
            let request = request(name, "http://127.0.0.1:1234/", ids);
            assert_eq!(request["verification_goal"], "business");
            let checks = request["checks"].as_array().unwrap();
            assert_eq!(checks.len(), 29);
            let mut order = *ids;
            if name == "S6" {
                order.reverse();
            }
            for (index, id) in order.iter().enumerate() {
                assert_eq!(checks[index * 4]["expected"], format!("{id} · Отчёт"));
                assert_eq!(
                    checks[index * 4 + 2]["expected"],
                    if *id == "TASK-103" || *id == "TASK-214" {
                        "done"
                    } else {
                        "open"
                    }
                );
                assert!(
                    checks[index * 4]["target"]
                        .as_str()
                        .unwrap()
                        .contains(&format!(":nth-child({})", index + 1))
                );
            }
            assert_eq!(
                checks[24],
                json!({"kind":"route","expected":"http://127.0.0.1:1234/"})
            );
        }
    }
}
