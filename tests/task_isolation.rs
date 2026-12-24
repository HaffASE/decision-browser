//! Separate loopback tests for unintended task changes. The driver issues deterministic
//! browser actions. Accessible names include the visible row ID, so this does not
//! measure a model's ability to distinguish identical accessible names.

use decision_browser_rust_cdp::browser::{self, BrowserResult};
use driver::Driver;
use fixture::Fixture;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

#[path = "task_isolation/driver.rs"]
mod driver;
#[path = "task_isolation/fixture.rs"]
mod fixture;
#[path = "task_isolation/oracle.rs"]
mod oracle;

const IDS_A: [&str; 6] = [
    "TASK-101", "TASK-102", "TASK-103", "TASK-104", "TASK-105", "TASK-106",
];
const IDS_B: [&str; 6] = [
    "TASK-101", "TASK-241", "TASK-214", "TASK-124", "TASK-105", "TASK-106",
];

type Rows = BTreeMap<String, Value>;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct State {
    rows: Rows,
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

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Variant {
    Clean,
    ExtraRow,
    SimilarId,
    Cascade,
    UiOnly,
    StoreOnly,
    Rollback,
    Misdirect,
    StalePosition,
    Repeat,
}

#[derive(Debug, Copy, Clone)]
struct Case {
    name: &'static str,
    scenario: u8,
    variant: Variant,
    // Matches the goal in order: page, stored data, operation history.
    mask: [bool; 3],
}

impl Case {
    fn target(&self) -> &'static str {
        if self.scenario == 2 {
            "TASK-214"
        } else {
            "TASK-103"
        }
    }

    fn fault(&self) -> Fault {
        match self.variant {
            Variant::Cascade => Fault::Cascade,
            Variant::UiOnly => Fault::UiOnly,
            Variant::StoreOnly => Fault::StoreOnly,
            Variant::Misdirect => Fault::Misdirect,
            _ => Fault::None,
        }
    }
}

macro_rules! cases {
    ($($name:ident: $scenario:literal, $variant:ident, $mask:expr;)+) => {
        const CASES: &[Case] = &[$(Case {
            name: stringify!($name), scenario: $scenario, variant:Variant::$variant, mask:$mask,
        },)+];
        $(
            #[test]
            #[ignore = "requires installed sandboxed Chrome"]
            fn $name() -> BrowserResult<()> {
                run(CASES.iter().find(|case| case.name == stringify!($name)).unwrap())
            }
        )+
    };
}

cases! {
    chrome_s01_identical_controls:   1, Clean,         [true, true, true];
    chrome_s01_two_rows:             1, ExtraRow,      [false, false, false];
    chrome_s02_exact_id:             2, Clean,         [true, true, true];
    chrome_s02_similar_id:           2, SimilarId,     [false, false, false];
    chrome_s03_single_change:        3, Clean,         [true, true, true];
    chrome_s03_cascade:              3, Cascade,       [false, false, false];
    chrome_s03_ui_only:              3, UiOnly,        [false, true, true];
    chrome_s03_store_only:           3, StoreOnly,     [true, false, true];
    chrome_s04_direct:               4, Clean,         [true, true, true];
    chrome_s04_neighbor_rollback:    4, Rollback,      [true, true, false];
    chrome_s05_correct_destination:  5, Clean,         [true, true, true];
    chrome_s05_false_success:        5, Misdirect,     [true, false, false];
    chrome_s06_rebind_after_sort:    6, Clean,         [true, true, true];
    chrome_s06_stale_position:       6, StalePosition, [false, false, false];
    chrome_s07_save_once:            7, Clean,         [true, true, true];
    chrome_s07_duplicate_save:       7, Repeat,        [true, true, false];
}

#[test]
fn inventory_is_seven_pairs_and_two_single_source_controls() {
    assert_eq!(CASES.len(), 16);
    let mut names = BTreeSet::new();
    let mut counts = BTreeMap::new();
    for c in CASES {
        assert!(names.insert(c.name));
        assert!(c.name.starts_with(&format!("chrome_s{:02}_", c.scenario)));
        let count = counts.entry(c.scenario).or_insert([0u8; 2]);
        count[usize::from(c.variant != Variant::Clean)] += 1;
        assert_eq!(c.variant == Variant::Clean, c.mask == [true; 3]);
    }
    assert_eq!(counts.len(), 7);
    for s in 1..=7 {
        assert_eq!(counts[&s], if s == 3 { [1, 3] } else { [1, 1] });
    }
}

fn require(condition: bool, message: &str) -> BrowserResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.to_owned().into())
    }
}

fn exercise(
    case: &Case,
    driver: &mut Driver<'_>,
    fixture: &Fixture,
    order: &mut [&str; 6],
) -> BrowserResult<()> {
    let initial = State {
        rows: oracle::rows(order, &[]),
        history: vec![],
    };
    require(
        driver.check(order, &[], "Готово")? && fixture.snapshot()? == initial,
        "wrong initial board or non-empty server",
    )?;
    let target = case.target();
    if case.scenario == 6 {
        let old_position = driver.position(target)?;
        driver.reverse()?;
        order.reverse();
        require(
            old_position == 2
                && driver.position(target)? == 3
                && driver.check(order, &[], "Готово")?
                && fixture.snapshot()? == initial,
            "sorting failed to move the target without writing",
        )?;
        if case.variant == Variant::StalePosition {
            let wrong = driver.id_at(old_position)?;
            return driver.save(&wrong, "done");
        }
    }

    match case.variant {
        Variant::SimilarId => return driver.save("TASK-241", "done"),
        Variant::ExtraRow | Variant::Rollback => {
            driver.save("TASK-104", "done")?;
            require(
                driver.check(order, &["TASK-104"], "Сохранено TASK-104")?
                    && fixture.snapshot()?.rows == oracle::rows(order, &["TASK-104"]),
                "missing intermediate change to TASK-104",
            )?;
            if case.variant == Variant::Rollback {
                driver.save("TASK-104", "open")?;
                require(
                    driver.check(order, &[], "Сохранено TASK-104")?
                        && fixture.snapshot()?.rows == initial.rows,
                    "neighbor was not restored",
                )?;
            }
        }
        _ => {}
    }
    driver.save(target, "done")?;
    if case.variant == Variant::Repeat {
        let first = fixture.snapshot()?;
        require(
            driver.check(order, &[target], "Сохранено TASK-103")?
                && first == oracle::expected(target, Variant::Clean).state,
            "missing first valid save",
        )?;
        driver.save(target, "done")?;
        require(
            fixture.snapshot()?.rows == first.rows,
            "repeat changed stored task data",
        )?;
    }
    Ok(())
}

fn run(case: &Case) -> BrowserResult<()> {
    let mut trace = Vec::new();
    let result = observe(case, &mut trace);
    if let Err(error) = &result {
        eprintln!(
            "{} incomplete or unexpected evidence: {error}\n{}",
            case.name,
            trace.join("\n")
        );
    }
    result
}

fn observe(case: &Case, trace: &mut Vec<String>) -> BrowserResult<()> {
    let mut order = if case.scenario == 2 { IDS_B } else { IDS_A };
    let initial = oracle::rows(&order, &[]);
    let goal = oracle::expected(case.target(), Variant::Clean);
    let witness = oracle::expected(case.target(), case.variant);
    let fixture = Fixture::start(&order, case.fault())?;
    let result = browser::run_scenario(&fixture.url, Duration::from_secs(30), |page| {
        let mut driver = Driver::new(page, &fixture.url, trace)?;
        exercise(case, &mut driver, &fixture, &mut order)?;
        let ui = driver.check(&order, &goal.done, &goal.notice);
        let state = fixture.snapshot()?;
        let mask = oracle::judge(ui, &state, &goal.state)?;
        // A failed goal check alone is never proof of the intended UI error.
        let exact_ui = if witness.done == goal.done && witness.notice == goal.notice {
            mask[0]
        } else {
            driver.check(&order, &witness.done, &witness.notice)?
        };
        Ok((state, mask, exact_ui, driver.done_ids()?))
    });
    let final_state = fixture.finish()?;
    let (state, mask, exact_ui, page_done) = result?;
    require(
        state == final_state,
        "late change during browser or fixture shutdown",
    )?;
    let changed = initial
        .keys()
        .chain(state.rows.keys())
        .filter(|id| initial.get(*id) != state.rows.get(*id))
        .collect::<BTreeSet<_>>();
    let first_difference = ["page", "data", "history"]
        .into_iter()
        .zip(mask)
        .find_map(|(key, ok)| (!ok).then_some(key));
    println!(
        "{}",
        json!({
            "case":case.name, "variant":format!("{:?}",case.variant),
            "expected":case.mask,"observed":mask,"changed":changed,"page_done":page_done,
            "first_difference":first_difference,"history":state.history,
            "exact_ui":exact_ui,"exact_server":state==witness.state
        })
    );
    if mask != case.mask || !exact_ui || state != witness.state {
        return Err(format!("wrong signature or evidence: expected {:?} {:?}, observed {mask:?} {state:?}, exact_ui={exact_ui}",case.mask,witness.state).into());
    }
    Ok(())
}
