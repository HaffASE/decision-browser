use super::*;

fn baseline() -> Snapshot {
    Snapshot {
        rows: ["a", "b"]
            .into_iter()
            .map(|key| (key.into(), json!({"status":"open","title":"report"})))
            .collect(),
        history: vec![],
    }
}

fn correct() -> Snapshot {
    let mut state = baseline();
    state.rows.get_mut("a").unwrap()["status"] = json!("done");
    state.history.push(json!({"seq":1,"id":"a","status":"done","result":"ok",
        "operations":[{"id":"a","before":"open","after":"done","source":"direct","result":"changed"}]}));
    state
}

fn step(operation: &str, name: &str, value: Option<&str>) -> PlannedAction {
    PlannedAction {
        operation: operation.into(),
        name: name.into(),
        value: value.map(str::to_owned),
    }
}

fn plan(after: Option<Snapshot>) -> BusinessPlan {
    BusinessPlan {
        steps: vec![step("click", "save", None)],
        before: baseline(),
        target: "a".into(),
        field: "status".into(),
        value: json!("done"),
        unchanged: Box::new(|| true),
        finish: Box::new(move || after),
    }
}

fn page() -> Value {
    json!({"choices":[{"id":"1","label":"save","operation":"click"},
                      {"id":"2","label":"draft","operation":"select","current":"open"},
                      {"id":"3","label":"reverse","operation":"click"}]})
}

fn dispatch(p: BusinessPlan) -> Findings {
    let mut op = Operation::new(p).unwrap();
    assert!(op.reserve(&page(), "click", "1", None));
    op.close()
}

fn result() -> Value {
    json!({"terminal":"verified","functional":"verified","verification":pending("business")})
}

#[test]
fn failure_dominates_unknown_and_only_three_positives_can_succeed() {
    for observation in [
        PageEvidence::NotRun,
        PageEvidence::Passed(29),
        PageEvidence::Mismatch,
    ] {
        for data in [Some(true), Some(false), None] {
            for history in [Some(true), Some(false), None] {
                let mut r = result();
                publish(
                    &mut r,
                    observation,
                    true,
                    Findings {
                        data,
                        history,
                        reasons: vec![],
                    },
                );
                let expected = if data == Some(false)
                    || history == Some(false)
                    || observation == PageEvidence::Mismatch
                {
                    "verification_failed"
                } else if data == Some(true)
                    && history == Some(true)
                    && observation == PageEvidence::Passed(29)
                {
                    "verified"
                } else {
                    "completed_unverified"
                };
                assert_eq!(
                    r["terminal"], expected,
                    "{observation:?}, {data:?}, {history:?}"
                );
                assert_eq!(r["functional"] == "verified", expected == "verified");
            }
        }
    }
}

#[test]
fn unknown_delivery_or_lost_artifact_never_becomes_success() {
    let mut r = result();
    publish(
        &mut r,
        PageEvidence::Passed(29),
        false,
        dispatch(plan(Some(correct()))),
    );
    assert_eq!(r["terminal"], "completed_unverified");
    assert_eq!(r["verification"]["page_checks"], "not_established");
    let mut r = result();
    publish(&mut r, PageEvidence::Passed(29), true, dispatch(plan(None)));
    assert_eq!(r["terminal"], "completed_unverified");
    assert_eq!(
        r["verification"]["reasons"],
        json!(["observer_unavailable", "missing_evidence"])
    );
    for terminal in [
        "blocked",
        "cancelled",
        "limit_exceeded",
        "outcome_unknown",
        "failed",
    ] {
        let mut r = result();
        r["terminal"] = json!(terminal);
        r["functional"] = json!("failed");
        publish(
            &mut r,
            PageEvidence::Passed(29),
            true,
            dispatch(plan(Some(correct()))),
        );
        assert_eq!(r["terminal"], terminal);
        assert_eq!(r["functional"], "failed");
        assert_eq!(r["verification"]["page_checks"], "verified");
    }
}

#[test]
fn only_an_explicit_page_goal_can_complete_by_observation_alone() {
    for (goal, expected) in [
        ("business", "completed_unverified"),
        ("page", "verified"),
        ("unspecified", "completed_unverified"),
    ] {
        let mut r = result();
        r["verification"] = pending(goal);
        publish(&mut r, PageEvidence::Passed(1), true, Findings::default());
        assert_eq!(r["terminal"], expected);
        assert_eq!(r["verification"]["external_effect"], "unknown");
    }
}

#[test]
fn independent_store_and_operation_checks_detect_all_four_faults() {
    let mut cascade = correct();
    cascade.rows.get_mut("b").unwrap()["status"] = json!("done");
    let hidden = cascade.clone();
    let mut extra = cascade.history[0]["operations"][0].clone();
    extra["id"] = json!("b");
    extra["source"] = json!("cascade");
    cascade.history[0]["operations"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    let mut wrong = correct();
    wrong.rows.get_mut("a").unwrap()["status"] = json!("open");
    wrong.rows.get_mut("b").unwrap()["status"] = json!("done");
    wrong.history[0]["operations"][0]["id"] = json!("b");
    for (actual, obs, d, h, reason) in [
        (
            cascade,
            PageEvidence::Mismatch,
            false,
            false,
            "extra_operation",
        ),
        (
            correct(),
            PageEvidence::Mismatch,
            true,
            true,
            "page_mismatch",
        ),
        (
            hidden,
            PageEvidence::Passed(29),
            false,
            true,
            "unexpected_row_change",
        ),
        (
            wrong,
            PageEvidence::Passed(29),
            false,
            false,
            "wrong_destination",
        ),
    ] {
        let findings = dispatch(plan(Some(actual)));
        assert_eq!((findings.data, findings.history), (Some(d), Some(h)));
        let mut r = result();
        publish(&mut r, obs, true, findings);
        assert_eq!(r["terminal"], "verification_failed");
        assert_eq!(r["verification"]["external_effect"] == "verified", d && h);
        assert!(
            r["verification"]["reasons"]
                .as_array()
                .unwrap()
                .contains(&json!(reason))
        );
    }
}

#[test]
fn noop_rollback_missing_and_rewritten_journal_cannot_hide_behind_final_rows() {
    let mut repeated = correct();
    for seq in 2..=3 {
        let mut repeat = repeated.history[0].clone();
        repeat["seq"] = json!(seq);
        repeat["operations"][0]["before"] = json!("done");
        repeat["operations"][0]["result"] = json!("noop");
        repeated.history.push(repeat);
    }
    let mut rollback = correct();
    for (before, after) in [("open", "done"), ("done", "open")] {
        rollback.history.push(json!({"seq":rollback.history.len()+1,"id":"b","status":after,"result":"ok",
            "operations":[{"id":"b","before":before,"after":after,"source":"direct","result":"changed"}]}));
    }
    let mut missing = correct();
    missing.history.clear();
    for state in [repeated, rollback, missing] {
        let findings = dispatch(plan(Some(state)));
        assert_eq!(findings.data, Some(true));
        assert_eq!(findings.history, Some(false));
    }
    let mut p = plan(Some(baseline()));
    p.before.history.push(json!({"seq":1}));
    let rewritten = dispatch(p);
    assert_eq!(rewritten.data, Some(false));
    assert_eq!(rewritten.history, Some(false));
    assert!(rewritten.reasons.contains(&"journal_rewritten"));
    // A matching state and event without our dispatch cannot establish causation.
    assert_eq!(
        Operation::new(plan(Some(correct())))
            .unwrap()
            .close()
            .history,
        Some(false)
    );
}

#[test]
fn altered_draft_duplicate_labels_and_stale_revision_stop_before_save() {
    let mut p = plan(None);
    p.steps.insert(0, step("select", "draft", Some("done")));
    p.steps.insert(0, step("click", "reverse", None));
    let mut op = Operation::new(p).unwrap();
    let mut ui = page();
    assert!(!op.reserve(&ui, "click", "1", None));
    assert!(op.reserve(&ui, "click", "3", None));
    assert!(!op.spent());
    assert!(!op.reserve(&ui, "select", "2", Some("other")));
    assert!(op.reserve(&ui, "select", "2", Some("done")));
    assert!(!op.reserve(&ui, "click", "1", None));
    ui["choices"][1]["current"] = json!("done");
    assert!(op.matches(&ui, "click", "1", None));
    let mut duplicate = ui.clone();
    duplicate["choices"][2]["label"] = json!("save");
    assert!(!op.reserve(&duplicate, "click", "1", None));
    op.plan.unchanged = Box::new(|| false);
    assert!(!op.reserve(&ui, "click", "1", None));
}

#[test]
fn one_permit_survives_duplicate_admission_changed_dom_and_lost_reply() {
    let mut op = Operation::new(plan(None)).unwrap();
    let mut ui = page();
    assert!(op.current());
    assert!(op.reserve(&ui, "click", "1", None));
    assert!(!op.current());
    for operation in ["click", "enter", "submit", "select", "fill", "click"] {
        assert!(!op.matches(&ui, operation, "1", None));
        assert!(!op.reserve(&ui, operation, "1", None));
    }
    ui["choices"][0]["id"] = json!("new");
    assert!(!op.reserve(&ui, "click", "new", None));
    assert!(op.spent());
    assert_eq!(op.close().data, None);
}
