use super::*;
use crate::browser::{BATCH_WITNESS, QualificationEvent};

#[derive(Debug, PartialEq)]
enum Event {
    Begin,
    Snapshot,
    Approval(u64, &'static str),
    Guard,
    Dispatch(&'static str),
    Edit(u64, &'static str),
    Submit(u64),
    End(u64),
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static CONTEXT: Cell<Option<u64>> = const { Cell::new(None) };
}

fn observe(event: QualificationEvent<'_>) {
    let code = match event {
        QualificationEvent::Snapshot => Event::Snapshot,
        QualificationEvent::Input(
            phase @ ("before_insert_text" | "before_select" | "before_mouse_press"),
        ) => Event::Dispatch(phase),
        QualificationEvent::Input(_) => return,
        QualificationEvent::Console(params) => {
            let args = params["args"].as_array().unwrap();
            let Some(label) = args.first().and_then(|arg| arg["value"].as_str()) else {
                return;
            };
            if params["type"] != "debug" || !label.starts_with("batch-") {
                return;
            }
            let context = params["executionContextId"].as_u64().unwrap();
            let seq = args[1]["value"].as_u64().unwrap();
            if label == "batch-begin" {
                assert_eq!(CONTEXT.replace(Some(context)), None);
            }
            assert_eq!(CONTEXT.get(), Some(context));
            match (label, seq, args.len()) {
                ("batch-begin", 0, 2) => Event::Begin,
                ("batch-observation", _, 3) => {
                    let id = ["f0", "f1", "f2", "f3", "f4", "f5"]
                        .into_iter()
                        .find(|id| args[2]["value"] == *id)
                        .unwrap();
                    Event::Edit(seq, id)
                }
                ("batch-submit", _, 2) => Event::Submit(seq),
                ("batch-end", _, 2) => Event::End(seq),
                _ => panic!("unexpected qualification event"),
            }
        }
    };
    EVENTS.with_borrow_mut(|events| events.push(code));
}

struct Admissions;

impl RunControl for Admissions {
    fn cancelled(&self) -> bool {
        false
    }
    fn approve(&self, scope: Value) -> Result<(), &'static str> {
        assert_eq!(scope["kind"], "alpha");
        Ok(())
    }
    fn approve_step(&self, scope: Value) -> Result<Option<Instant>, &'static str> {
        assert_eq!(scope["kind"], "beta");
        let operation = ["fill", "click", "select", "submit"]
            .into_iter()
            .find(|op| scope["operation"] == *op)
            .unwrap();
        let ordinal = scope["action_ordinal"].as_u64().unwrap();
        EVENTS.with_borrow_mut(|events| events.push(Event::Approval(ordinal, operation)));
        Ok(Some(Instant::now() + Duration::from_secs(30)))
    }
    fn action_permit_now(&self, _: bool) -> Instant {
        // Multiple live guard checks are expected. Witness the first for each proposal.
        EVENTS.with_borrow_mut(|events| {
            if matches!(events.last(), Some(Event::Approval(..))) {
                events.push(Event::Guard);
            }
        });
        Instant::now()
    }
}

#[test]
#[ignore = "requires Node and installed sandboxed Chrome"]
fn action_batches_qualify_admissions_and_dom() {
    let Ok(case) = std::env::var("TEST_BATCH_CASE") else {
        let status = Command::new("node")
            .arg("src/task_runner/batch_execution/tests/qualification.mjs")
            .arg(std::env::current_exe().unwrap())
            .arg(std::thread::current().name().unwrap())
            .arg(crate::browser::chrome_executable().unwrap())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let task: Value = serde_json::from_str(&std::env::var("TEST_BATCH_TASK").unwrap()).unwrap();
    let mode = BatchMode::parse(&std::env::var("TEST_BATCH_MODE").unwrap()).unwrap();
    let fields = case.starts_with('F');
    let edits = case[1..].parse::<usize>().unwrap();
    let grouped = mode == BatchMode::Mixed || fields && mode == BatchMode::Fields;
    let steps = edits + usize::from(fields);
    let calls = if grouped {
        steps - edits.min(5) + 1
    } else {
        steps
    };
    BATCH_WITNESS.set(Some(observe));
    let result = execute_with_policy(
        &task,
        TaskExecution::Model(Provider::Local, None),
        &Admissions,
        ExistingTabPresentation::Foreground,
        ActionMenu::All,
        mode,
    );
    BATCH_WITNESS.set(None);
    assert_eq!(
        result.terminal, "verified",
        "{case} {mode:?} {:?}",
        result.reason
    );
    assert_eq!(result.artifacts.len(), 1);
    assert_eq!(result.usage["steps"], steps);
    assert_eq!(result.usage["calls"], calls);
    let mut expected = vec![Event::Begin, Event::Snapshot];
    for index in 0..steps {
        let ordinal = index as u64 + 1;
        let (op, phase) = if index == edits {
            ("submit", "before_mouse_press")
        } else if fields {
            ("fill", "before_insert_text")
        } else if case != "G2" && matches!(index, 1 | 2) {
            ("select", "before_select")
        } else {
            ("click", "before_mouse_press")
        };
        expected.extend([
            Event::Approval(ordinal, op),
            Event::Guard,
            Event::Dispatch(phase),
        ]);
        if index == edits {
            expected.push(Event::Submit(edits as u64));
        } else {
            expected.push(Event::Edit(
                ordinal,
                ["f0", "f1", "f2", "f3", "f4", "f5"][index],
            ));
        }
        if ordinal == steps as u64 {
            expected.push(Event::End(edits as u64));
        }
        expected.push(Event::Snapshot);
    }
    assert_eq!(EVENTS.take(), expected, "{case} {mode:?}");
}
