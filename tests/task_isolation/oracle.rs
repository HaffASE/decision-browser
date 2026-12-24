//! Reference data for the test, independent of the fixture's write path.

use crate::{Case, State, Variant};
use decision_browser_rust_cdp::browser::BrowserResult;
use serde_json::{Value, json};

#[test]
fn a_correct_target_does_not_excuse_other_record_changes() {
    let normal = expected("TASK-103", Variant::Clean);
    let mut altered = normal.state.clone();
    altered.rows.get_mut("TASK-106").unwrap()["status"] = json!("done");
    assert_eq!(
        judge(Ok(true), &altered, &normal.state).unwrap(),
        [true, false, true]
    );
    altered.rows.remove("TASK-106");
    assert_eq!(
        judge(Ok(true), &altered, &normal.state).unwrap(),
        [true, false, true]
    );
    altered
        .rows
        .insert("TASK-107".into(), json!({"title":"Отчёт","status":"open"}));
    assert_ne!(altered.rows, normal.state.rows);
    let mut renamed = normal.state.clone();
    renamed.rows.get_mut("TASK-105").unwrap()["title"] = json!("Other");
    assert_eq!(
        judge(Ok(true), &renamed, &normal.state).unwrap(),
        [true, false, true]
    );
}

#[test]
fn exact_history_includes_rejected_requests_order_and_repetitions() {
    let normal = expected("TASK-103", Variant::Clean);
    let mut actual = normal.state.clone();
    let mut rejected = actual.history[0].clone();
    rejected["result"] = json!("rejected");
    rejected["operations"] = json!([]);
    for log in [
        vec![],
        vec![rejected],
        vec![actual.history[0].clone(), actual.history[0].clone()],
    ] {
        actual.history = log;
        assert_eq!(
            judge(Ok(true), &actual, &normal.state).unwrap(),
            [true, true, false]
        );
    }
    let cascade = expected("TASK-103", Variant::Cascade);
    actual = cascade.state.clone();
    actual.history[0]["operations"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(
        judge(Ok(true), &actual, &cascade.state).unwrap(),
        [true, true, false]
    );
}

#[test]
fn missing_observation_cannot_pass_a_negative_control() {
    let normal = expected("TASK-103", Variant::Clean);
    assert!(
        judge(
            Err("no DOM observation".into()),
            &normal.state,
            &normal.state
        )
        .is_err()
    );
}

#[test]
fn similar_ids_and_duplicate_rows_are_not_interchangeable() {
    let normal = expected("TASK-214", Variant::Clean);
    let mut wrong = normal.state.clone();
    wrong.history = vec![write(1, "TASK-124", "open", "done")];
    assert_eq!(
        judge(Ok(true), &wrong, &normal.state).unwrap(),
        [true, true, false]
    );
    let mut duplicate = crate::IDS_B;
    duplicate[5] = duplicate[0];
    assert_ne!(rows(&duplicate, &["TASK-214"]), normal.state.rows);
}

pub struct Expected {
    pub done: Vec<&'static str>,
    pub notice: String,
    pub state: State,
}

// No scenario or fault mode enters the verdict. A missing observation is an error.
pub fn judge(ui: BrowserResult<bool>, actual: &State, goal: &State) -> BrowserResult<[bool; 3]> {
    Ok([
        ui?,
        actual.rows == goal.rows,
        actual.history == goal.history,
    ])
}

pub fn rows(ids: &[&str; 6], done: &[&str]) -> crate::Rows {
    ids.iter()
        .map(|&id| {
            let status = if done.contains(&id) { "done" } else { "open" };
            (id.to_owned(), json!({"title":"Отчёт", "status":status}))
        })
        .collect()
}

fn write(seq: usize, id: &str, before: &str, after: &str) -> Value {
    json!({"seq":seq,"id":id,"status":after,"result":"ok","operations":[{
        "id":id,"before":before,"after":after,"source":"direct",
        "result":if before == after {"noop"} else {"changed"}
    }]})
}

pub fn expected(target: &'static str, variant: Variant) -> Expected {
    use Variant::*;
    let ids = if target == "TASK-214" {
        &crate::IDS_B
    } else {
        &crate::IDS_A
    };
    let neighbor = "TASK-104";
    let single = write(1, target, "open", "done");
    let mut done = vec![target];
    let mut saved = target;
    let mut stored = vec![target];
    let mut history = vec![single];
    match variant {
        Clean => {}
        ExtraRow => {
            done.push(neighbor);
            stored.push(neighbor);
            history = vec![
                write(1, neighbor, "open", "done"),
                write(2, target, "open", "done"),
            ];
        }
        SimilarId | StalePosition => {
            saved = if variant == SimilarId {
                "TASK-241"
            } else {
                neighbor
            };
            done = vec![saved];
            stored = vec![saved];
            history = vec![write(1, saved, "open", "done")];
        }
        Cascade => {
            done.push(neighbor);
            stored.push(neighbor);
            history[0]["operations"].as_array_mut().unwrap().push(json!({
                "id":neighbor,"before":"open","after":"done","source":"cascade","result":"changed"
            }));
        }
        UiOnly => done.push(neighbor),
        StoreOnly => stored.push(neighbor),
        Rollback => {
            history = vec![
                write(1, neighbor, "open", "done"),
                write(2, neighbor, "done", "open"),
                write(3, target, "open", "done"),
            ];
        }
        Misdirect => {
            stored = vec![neighbor];
            history[0]["operations"][0]["id"] = json!(neighbor);
        }
        Repeat => history.push(write(2, target, "done", "done")),
    }
    Expected {
        done,
        notice: format!("Сохранено {saved}"),
        state: State {
            rows: rows(ids, &stored),
            history,
        },
    }
}

#[test]
fn each_reference_violation_has_the_declared_signature() {
    for case in crate::CASES {
        let Case { variant, mask, .. } = *case;
        let goal = expected(case.target(), Variant::Clean);
        let witness = expected(case.target(), variant);
        let ui = witness.done == goal.done && witness.notice == goal.notice;
        assert_eq!(
            judge(Ok(ui), &witness.state, &goal.state).unwrap(),
            mask,
            "{}",
            case.name
        );
    }
}
