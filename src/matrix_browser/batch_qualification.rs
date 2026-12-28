//! Test-only event witness for trusted loopback fixtures. The journal stores
//! codes from a closed vocabulary, never raw console arguments or field values.
use super::*;
use crate::browser::run_task_scenario;

const CODES: &[&str] = &[
    "begin", "first", "second", "toggle", "select", "submit", "end",
];

pub(in crate::browser) struct Journal {
    session: String,
    context: Option<u64>,
    events: Vec<&'static str>,
    invalid: bool,
}

impl Journal {
    fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            context: None,
            events: Vec::new(),
            invalid: false,
        }
    }

    pub(in crate::browser) fn observe(&mut self, event: &Value) {
        if self.invalid
            || event["method"] != "Runtime.consoleAPICalled"
            || event["sessionId"] != self.session
            || event["params"]["type"] != "debug"
        {
            return;
        }
        let params = &event["params"];
        let args = &params["args"];
        if args[0]["value"] != "batch-fixture" {
            return;
        }
        let context = params["executionContextId"].as_u64();
        let code = CODES.iter().copied().find(|code| args[2]["value"] == *code);
        if let Some(code) = code
            && args.as_array().is_some_and(|items| items.len() == 3)
            && args[1]["value"].as_u64() == Some(self.events.len() as u64)
            && context.is_some()
            && (self.events.is_empty() && code == "begin" || self.context == context)
            && self.events.len() < CODES.len()
        {
            self.context = context;
            self.events.push(code);
        } else {
            self.invalid = true;
        }
    }

    fn assert_prefix(&self, expected: &[&str]) {
        assert!(!self.invalid);
        assert_eq!(self.events, expected);
    }
}

#[test]
fn batch_journal_rejects_gaps_foreign_contexts_and_unexpected_codes() {
    for (context, seq, code) in [(1, 2, "first"), (2, 1, "first"), (1, 1, "unexpected")] {
        let mut journal = Journal::new("owned");
        let message = |context: u64, seq: u64, code: &str| {
            json!({
                "method":"Runtime.consoleAPICalled","sessionId":"owned","params":{
                    "type":"debug","executionContextId":context,
                    "args":[{"value":"batch-fixture"},{"value":seq},{"value":code}]}
            })
        };
        journal.observe(&message(1, 0, "begin"));
        journal.assert_prefix(&["begin"]);
        journal.observe(&message(context, seq, code));
        assert!(journal.invalid);
        assert_eq!(journal.events, ["begin"]);
    }
}

fn qualify(fields: bool) -> BrowserResult<()> {
    let fixture = crate::matrix_fixtures::start_product("select")?;
    run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
        page.enable_strict_forms();
        page.cdp.batch_journal = Some(Journal::new(&page.session));
        let setup = r#"(() => {
            const fields = FIELDS;
            const controls = fields
                ? '<label>First<input required></label><label>Second<input required></label>'
                : '<label>Stock<input type=checkbox></label><label>Delivery<select><option>Basic</option><option>Express</option></select></label>';
            document.body.innerHTML = '<form>' + controls + '<button>Save</button></form>';
            const form = document.forms[0];
            let seq = 0;
            const emit = code => console.debug('batch-fixture', seq++, code);
            emit('begin');
            form.elements[0].oninput = () => emit(fields ? 'first' : 'toggle');
            form.elements[1].oninput = () => emit(fields ? 'second' : 'select');
            form.elements[1].onchange = () => { if (!fields) emit('end'); };
            form.onsubmit = event => { event.preventDefault(); emit('submit'); emit('end'); };
            return true;
        })()"#.replace("FIELDS", if fields { "true" } else { "false" });
        page.cdp.evaluate(&setup, &page.session)?;
        let snapshot = page.snapshot()?;
        let ids = snapshot["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|choice| choice["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 3);
        let targets = &ids[..2];
        let save = &ids[2];
        let (steps, expected): ([_; 2], &[&str]) = if fields {
            (
                [("fill", Some("Ada")), ("fill", Some("Lovelace"))],
                &["begin", "first", "second", "submit", "end"],
            )
        } else {
            (
                [("click", None), ("select", Some("Express"))],
                &["begin", "toggle", "select", "end"],
            )
        };
        assert!(page.capture_batch(targets, save, &steps.map(|(_, value)| value), &|| Ok(()))?);
        let activity = page.batch_activity().unwrap();
        for (index, (operation, value)) in steps.into_iter().enumerate() {
            page.cdp
                .batch_journal
                .as_ref()
                .unwrap()
                .assert_prefix(&expected[..=index]);
            page.act_guarded_with_precondition(
                operation,
                &targets[index],
                value,
                None,
                Some(&ActionPrecondition::Batch { index, activity }),
                &|| Ok(()),
            )?;
            page.snapshot()?;
            assert!(page.verify_batch(index + 1, &|| Ok(()))?);
            assert_eq!(page.batch_activity(), Some(activity));
        }
        if fields {
            page.cdp
                .batch_journal
                .as_ref()
                .unwrap()
                .assert_prefix(&expected[..3]);
            let permit = page.strict_submission(save, false, None, &|| Ok(()))?;
            page.act_guarded_with_precondition("submit", save, None, None, Some(&permit), &|| {
                Ok(())
            })?;
            page.snapshot()?;
        }
        page.cdp
            .batch_journal
            .take()
            .unwrap()
            .assert_prefix(expected);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_fields_emit_ordered_edits_then_separate_submit() -> BrowserResult<()> {
    qualify(true)
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_batches_filters_emit_ordered_changes_without_submission() -> BrowserResult<()> {
    qualify(false)
}
