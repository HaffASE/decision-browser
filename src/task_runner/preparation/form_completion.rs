use super::{
    DocumentIdentity, choice_names, controls_match, ordinary, prepared_control_identity,
    public_choices,
};
use crate::browser::ActionPrecondition;
use crate::task_runner::Action;
use serde_json::{Map, Value};

pub(super) struct FormCompletion {
    object: String,
    setting: String,
    values: Map<String, Value>,
    original: Option<(DocumentIdentity, Vec<Value>)>,
    ready: Option<(Action, Vec<Value>)>,
    same_document: bool,
    consumed: bool,
    stopped: bool,
}

struct BoundForm {
    controls: Vec<Value>,
    submit: String,
    ready: bool,
}

impl FormCompletion {
    pub(super) fn new(body: &str, values: &Map<String, Value>) -> Option<Self> {
        let clause = super::strip_verb(body.trim_end_matches('.'), "complete ")?;
        let (object, rest) = clause.split_once(" for ")?;
        let (provided, setting) = rest.split_once(", with ")?;
        let mut requested: Vec<_> = provided.split(", ").collect();
        let supplied: Option<Vec<_>> = values.values().map(Value::as_str).collect();
        let mut supplied = supplied?;
        requested.sort_unstable();
        supplied.sort_unstable();
        let plain = |text: &str| {
            !text.is_empty()
                && text.trim() == text
                && super::positive(text)
                && text
                    .chars()
                    .all(|ch| ch.is_alphabetic() || matches!(ch, ' ' | '-'))
        };
        if !plain(object)
            || !plain(setting)
            || values.is_empty()
            || values.len() > 6
            || requested != supplied
            || supplied.iter().any(|value| value.is_empty())
        {
            return None;
        }
        Some(Self {
            object: object.to_owned(),
            setting: setting.to_owned(),
            values: values.clone(),
            original: None,
            ready: None,
            same_document: false,
            consumed: false,
            stopped: false,
        })
    }

    pub(super) fn observe(&mut self, snapshot: &Value, document: Option<&DocumentIdentity>) {
        self.ready = None;
        self.same_document = self.original.as_ref().is_some_and(|(original, _)| {
            document.is_some_and(|current| {
                current.world == original.world && current.loader == original.loader
            })
        });
        if self.stopped || self.consumed {
            return;
        }
        let Some(document) = document else {
            self.stopped = true;
            return;
        };
        let Some(bound) = self.bind(public_choices(snapshot)) else {
            self.stopped = true;
            return;
        };
        if let Some((original, controls)) = &self.original {
            if document != original
                || controls.len() != bound.controls.len()
                || controls.iter().zip(&bound.controls).any(|(old, current)| {
                    prepared_control_identity(old) != prepared_control_identity(current)
                        || old["nativeFormId"] != current["nativeFormId"]
                })
            {
                self.stopped = true;
                return;
            }
        } else {
            self.original = Some((document.clone(), bound.controls.clone()));
            self.same_document = true;
        }
        if bound.ready {
            self.ready = Some((
                Action {
                    operation: "submit".to_owned(),
                    target: bound.submit,
                    value: None,
                    preparation_label: None,
                    description: String::new(),
                },
                bound.controls,
            ));
        }
    }

    pub(super) fn constrain(&self, snapshot: &Value, available: &mut Vec<Action>) {
        let Some((_, controls)) = &self.original else {
            return;
        };
        if !self.same_document {
            return;
        }
        let allowed_submit = (!self.stopped && !self.consumed)
            .then_some(self.ready.as_ref())
            .flatten()
            .map(|(action, _)| action.target.as_str());
        // A valid default setting is not the requested setting. Keep the model's
        // fill/select opportunities, but do not offer any submission of this
        // bound native form until its complete requested state is observed.
        available.retain(|action| {
            if action.operation == "submit" && allowed_submit == Some(action.target.as_str()) {
                return true;
            }
            if !matches!(action.operation.as_str(), "submit" | "enter") {
                return true;
            }
            let choices = public_choices(snapshot);
            let Some(target) = choices.iter().find(|choice| choice["id"] == action.target) else {
                return true;
            };
            let owner = &target["nativeFormId"];
            !(controls
                .last()
                .is_some_and(|button| button["id"] == action.target)
                || owner == &controls[0]["nativeFormId"]
                || (owner.is_u64()
                    && controls.iter().any(|previous| {
                        choices.iter().any(|current| {
                            current["id"] == previous["id"] && &current["nativeFormId"] == owner
                        })
                    })))
        });
    }

    pub(super) fn can_continue_after_done(&self, snapshot: &Value, offered: &[Action]) -> bool {
        self.continuation(snapshot, offered).is_some()
    }

    pub(super) fn revalidate_after_done(
        &mut self,
        original_snapshot: &Value,
        fresh_snapshot: &Value,
        offered: &[Action],
    ) -> Option<Action> {
        let unchanged = self
            .bind(public_choices(original_snapshot))
            .filter(|original| original.ready)
            .is_some_and(|original| {
                self.ready.as_ref().is_some_and(|(action, controls)| {
                    original.submit == action.target
                        && original.controls.len() == controls.len()
                        && controls_match(&original.controls, controls)
                })
            });
        if !unchanged {
            // No user action occurred during the provider call. Changes to the
            // complete form effect, including hidden successful controls, must
            // stop this rule rather than becoming a new submission baseline.
            self.stopped = true;
            self.ready = None;
            return None;
        }
        self.continue_after_done(fresh_snapshot, offered)
    }

    pub(super) fn continue_after_done(
        &mut self,
        snapshot: &Value,
        offered: &[Action],
    ) -> Option<Action> {
        let action = self.continuation(snapshot, offered)?;
        // This continuation is consumed before input, including a later stale
        // identity or lost acknowledgement. It never retries a submission.
        self.consumed = true;
        Some(action)
    }

    fn continuation(&self, snapshot: &Value, offered: &[Action]) -> Option<Action> {
        if self.stopped || self.consumed {
            return None;
        }
        let (expected, _) = self.ready.as_ref()?;
        let candidates: Vec<_> = offered
            .iter()
            .filter(|action| {
                action.operation == "submit"
                    && action.target == expected.target
                    && action.value.is_none()
                    && action.preparation_label.is_none()
                    && ordinary(snapshot, action)
            })
            .collect();
        (candidates.len() == 1).then(|| candidates[0].clone())
    }

    pub(super) fn precondition(&self, action: &Action) -> Option<ActionPrecondition> {
        let (expected, controls) = self.ready.as_ref()?;
        (action.operation == "submit" && action.target == expected.target)
            .then(|| ActionPrecondition::Controls(controls.clone()))
    }

    pub(super) fn dispatched(&mut self, snapshot: &Value, action: &Action) {
        if !matches!(action.operation.as_str(), "submit" | "enter") {
            return;
        }
        let Some((_, controls)) = &self.original else {
            return;
        };
        if public_choices(snapshot).iter().any(|choice| {
            choice["id"] == action.target && choice["nativeFormId"] == controls[0]["nativeFormId"]
        }) {
            self.consumed = true;
        }
    }

    fn bind(&self, choices: &[Value]) -> Option<BoundForm> {
        let mut controls = Vec::new();
        let mut ready = true;
        for (label, desired) in &self.values {
            let fields: Vec<_> = choices
                .iter()
                .filter(|choice| {
                    choice["operation"] == "fill"
                        && matches!(choice["tag"].as_str(), Some("INPUT" | "TEXTAREA"))
                        && choice["inputType"] != "hidden"
                        && choice_names(choice).contains(&label.as_str())
                })
                .collect();
            if fields.len() != 1 {
                return None;
            }
            let field = fields[0];
            let current = field["current"].as_str()?;
            if !current.is_empty() && field["current"] != *desired {
                return None;
            }
            ready &= field["current"] == *desired && field["nativeInvalid"] != true;
            controls.push(field.clone());
        }
        let mut selected = Vec::new();
        for choice in choices.iter().filter(|choice| {
            choice["tag"] == "SELECT"
                && choice["operation"] == "select"
                && choice["multiple"] != true
        }) {
            for option in choice["options"].as_array()? {
                let description = format!(
                    "{} {}",
                    option["label"].as_str()?,
                    choice["label"].as_str()?
                );
                if description.eq_ignore_ascii_case(&self.setting) && option["disabled"] != true {
                    selected.push((choice, option));
                }
            }
        }
        if selected.len() != 1 {
            return None;
        }
        let (select, option) = selected[0];
        // A selected value proves option identity only when every option,
        // including disabled options, has a distinct value for this choice.
        let value = option["value"].as_str().filter(|value| !value.is_empty())?;
        if select["options"]
            .as_array()?
            .iter()
            .filter(|candidate| candidate["value"].as_str() == Some(value))
            .count()
            != 1
        {
            return None;
        }
        ready &= select["current"] == option["value"] && select["nativeInvalid"] != true;
        controls.push(select.clone());
        let buttons: Vec<_> = choices
            .iter()
            .filter(|choice| {
                choice["operation"] == "click"
                    && matches!(choice["tag"].as_str(), Some("BUTTON" | "INPUT"))
                    && choice["inputType"] == "submit"
                    && self.names_requested_object(choice["label"].as_str().unwrap_or_default())
            })
            .collect();
        if buttons.len() != 1 {
            return None;
        }
        let button = buttons[0];
        ready &= button["nativeInvalid"] != true;
        controls.push(button.clone());
        let owner = button["formOwner"].as_u64()?;
        let native = button["nativeFormId"].as_u64()?;
        if controls.iter().any(|choice| {
            choice["formOwner"].as_u64() != Some(owner)
                || choice["nativeFormId"].as_u64() != Some(native)
                || choice["disabled"] == true
                || choice["readonly"] == true
                || choice["editable"] == true
        }) || controls
            .iter()
            .map(|choice| choice["id"].as_str())
            .collect::<std::collections::HashSet<_>>()
            .len()
            != controls.len()
            || choices
                .iter()
                .filter(|choice| choice["formOwner"].as_u64() == Some(owner))
                .count()
                != controls.len()
        {
            return None;
        }
        Some(BoundForm {
            controls,
            submit: button["id"].as_str()?.to_owned(),
            ready,
        })
    }

    fn names_requested_object(&self, label: &str) -> bool {
        let Some((verb, object)) = label.split_once(' ') else {
            return false;
        };
        let object = object.to_lowercase();
        let requested = self.object.to_lowercase();
        let normalize = |text: &str| {
            ["the local ", "the "]
                .iter()
                .find_map(|prefix| text.strip_prefix(prefix))
                .unwrap_or(text)
                .to_owned()
        };
        ["confirm", "complete", "save"]
            .iter()
            .any(|candidate| verb.eq_ignore_ascii_case(candidate))
            && !object.is_empty()
            && (object == requested || normalize(&object) == normalize(&requested))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_runner::actions;
    use serde_json::json;

    const GOAL: &str =
        "Complete the local registration for Lin, lin@example.test, with Priority service.";

    fn values() -> Value {
        json!({"Person":"Lin","Mailbox":"lin@example.test"})
    }

    fn document(world: i64) -> DocumentIdentity {
        DocumentIdentity {
            world,
            loader: "loader".into(),
            url: "https://example.test/task".into(),
        }
    }

    fn form(ready: bool) -> Value {
        let current = if ready { "Priority" } else { "Standard" };
        let mut choices = json!([
            {"id":"person","label":"Person","tag":"INPUT","inputType":"text",
             "operation":"fill","current":if ready {"Lin"} else {""}},
            {"id":"mailbox","label":"Mailbox","tag":"INPUT","inputType":"email",
             "operation":"fill","current":if ready {"lin@example.test"} else {""}},
            {"id":"service","label":"Service","tag":"SELECT","operation":"select",
             "current":current,"options":[{"label":"Standard","value":"Standard"},
                {"label":"Priority","value":"Priority"}]},
            {"id":"confirm","label":"Confirm registration","tag":"BUTTON","inputType":"submit",
             "operation":"click"}
        ]);
        for choice in choices.as_array_mut().unwrap() {
            choice["formOwner"] = json!(1);
            choice["nativeFormId"] = json!(71);
            choice["effect"] = json!({"destination":["https://example.test/task","post",""],
                "formState":[current]});
        }
        json!({"url":"https://example.test/task","choices":choices})
    }

    fn completion() -> FormCompletion {
        FormCompletion::new(GOAL, values().as_object().unwrap()).unwrap()
    }

    fn menu(snapshot: &Value) -> Vec<Action> {
        actions(snapshot, &values(), true).unwrap()
    }

    #[test]
    fn t15_form_completion_requires_complete_positive_explicit_request() {
        for goal in [
            "Complete the local registration for Lin, with Priority service.",
            "Complete the local registration for Lin, lin@example.test, with Priority service if ready.",
            "Do not complete the local registration for Lin, lin@example.test, with Priority service.",
        ] {
            assert!(
                FormCompletion::new(goal, values().as_object().unwrap()).is_none(),
                "{goal}"
            );
        }
        let mut completion = completion();
        let snapshot = form(true);
        completion.observe(&snapshot, Some(&document(1)));
        assert!(completion.can_continue_after_done(&snapshot, &menu(&snapshot)));
        assert!(completion.can_continue_after_done(&snapshot, &menu(&snapshot)));
        let selected = completion
            .continue_after_done(&snapshot, &menu(&snapshot))
            .unwrap();
        assert_eq!(selected.target, "confirm");
        assert!(!completion.can_continue_after_done(&snapshot, &menu(&snapshot)));
        assert!(matches!(completion.precondition(&selected),
            Some(ActionPrecondition::Controls(controls)) if controls.len() == 4));
        assert!(
            completion
                .continue_after_done(&snapshot, &menu(&snapshot))
                .is_none()
        );
    }

    #[test]
    fn t15_form_completion_matches_exact_value_multiplicities() {
        let duplicates = json!({"Person":"Lin","Alias":"Lin"});
        let request = |provided: &str| {
            format!("Complete the local registration for {provided}, with Priority service.")
        };
        for provided in ["Lin, Other", "Lin, lin", "Lin,  Lin", "Lin"] {
            assert!(
                FormCompletion::new(&request(provided), duplicates.as_object().unwrap()).is_none(),
                "{provided}"
            );
        }
        assert!(
            FormCompletion::new(&request("Lin, Lin"), duplicates.as_object().unwrap()).is_some()
        );
        assert!(
            FormCompletion::new(
                &request("lin@example.test, Lin"),
                values().as_object().unwrap()
            )
            .is_some()
        );
    }

    #[test]
    fn t15_form_completion_waits_for_exact_requested_state_and_preserves_model_actions() {
        let mut completion = completion();
        let initial = form(false);
        completion.observe(&initial, Some(&document(1)));
        let mut offered = menu(&initial);
        completion.constrain(&initial, &mut offered);
        assert!(offered.iter().any(|action| action.operation == "fill"));
        assert!(offered.iter().any(|action| action.operation == "select"));
        assert!(
            !offered
                .iter()
                .any(|action| matches!(action.operation.as_str(), "submit" | "enter"))
        );
        assert!(completion.continue_after_done(&initial, &offered).is_none());

        let mut wrong_setting = form(true);
        wrong_setting["choices"][2]["current"] = json!("Standard");
        completion.observe(&wrong_setting, Some(&document(1)));
        let mut offered = menu(&wrong_setting);
        assert!(offered.iter().any(|action| action.operation == "submit"));
        completion.constrain(&wrong_setting, &mut offered);
        assert!(
            !offered
                .iter()
                .any(|action| matches!(action.operation.as_str(), "submit" | "enter"))
        );
        let ready = form(true);
        completion.observe(&ready, Some(&document(1)));
        assert!(
            completion
                .continue_after_done(&ready, &menu(&ready))
                .is_some()
        );
    }

    #[test]
    fn t15_form_completion_refuses_ambiguous_or_unrelated_controls_without_claiming_fallback() {
        for variant in 0..10 {
            let mut snapshot = form(true);
            match variant {
                0 => snapshot["choices"][0]["current"] = json!("Other"),
                1 => snapshot["choices"][0]["nativeInvalid"] = json!(true),
                2 => snapshot["choices"][2]["multiple"] = json!(true),
                3 => snapshot["choices"][2]["options"][1]["disabled"] = json!(true),
                4 => snapshot["choices"][3]["label"] = json!("Confirm billing"),
                5 => snapshot["choices"][3]["nativeFormId"] = json!(72),
                6 => snapshot["choices"][1]["formOwner"] = json!(2),
                7 => snapshot["choices"][1]["readonly"] = json!(true),
                8 => {
                    let duplicate = snapshot["choices"][0].clone();
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                _ => {
                    let mut duplicate = snapshot["choices"][3].clone();
                    duplicate["id"] = json!("second-submit");
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
            }
            let mut completion = completion();
            completion.observe(&snapshot, Some(&document(1)));
            assert!(
                completion
                    .continue_after_done(&snapshot, &menu(&snapshot))
                    .is_none(),
                "{variant}"
            );
            if completion.original.is_none() {
                let mut offered = menu(&snapshot);
                let count = offered.len();
                completion.constrain(&snapshot, &mut offered);
                assert_eq!(offered.len(), count, "unbound fallback {variant}");
            }
        }
    }

    #[test]
    fn t15_form_completion_stale_scope_preserves_other_forms_and_documents() {
        for variant in 0..5 {
            let mut completion = completion();
            let original = form(false);
            completion.observe(&original, Some(&document(1)));
            let mut changed = form(true);
            match variant {
                0 => changed["choices"][0]["label"] = json!("Renamed person"),
                1 => changed["choices"][2]["options"][1]["label"] = json!("Different"),
                2 => changed["choices"][3]["id"] = json!("replacement-submit"),
                3 => {
                    for choice in changed["choices"].as_array_mut().unwrap() {
                        choice["nativeFormId"] = json!(73);
                    }
                }
                _ => changed["choices"][0]["current"] = json!("Other"),
            }
            let mut unrelated = changed["choices"][3].clone();
            unrelated["id"] = json!("unrelated-submit");
            unrelated["nativeFormId"] = json!(99);
            unrelated["formOwner"] = json!(3);
            changed["choices"].as_array_mut().unwrap().push(unrelated);
            completion.observe(&changed, Some(&document(1)));
            assert!(completion.stopped, "{variant}");
            let mut offered = menu(&changed);
            completion.constrain(&changed, &mut offered);
            assert!(
                offered
                    .iter()
                    .any(|action| action.target == "unrelated-submit"),
                "{variant}"
            );
            assert!(
                !offered
                    .iter()
                    .any(|action| action.operation == "submit"
                        && action.target != "unrelated-submit"),
                "{variant}"
            );
            assert!(
                !offered.iter().any(|action| action.operation == "enter"),
                "{variant}"
            );
            assert!(completion.continue_after_done(&changed, &offered).is_none());

            completion.observe(&original, Some(&document(2)));
            let mut offered = menu(&original);
            let count = offered.len();
            completion.constrain(&original, &mut offered);
            assert_eq!(offered.len(), count, "new document {variant}");
        }
    }

    #[test]
    fn t15_form_completion_requires_matching_submit_object_and_ordinary_proposal() {
        for (goal, label, signals) in [
            (GOAL, "Confirm unrelated item", json!([])),
            (
                "Complete another registration for Lin, lin@example.test, with Priority service.",
                "Confirm registration",
                json!([]),
            ),
            (
                "Complete the backup account for Lin, lin@example.test, with Priority service.",
                "Save account",
                json!([]),
            ),
            (GOAL, "Confirm registration", json!(["purchase"])),
        ] {
            let mut completion = FormCompletion::new(goal, values().as_object().unwrap()).unwrap();
            let mut snapshot = form(true);
            snapshot["choices"][3]["label"] = json!(label);
            snapshot["choices"][3]["effect"]["signals"] = signals;
            completion.observe(&snapshot, Some(&document(1)));
            assert!(
                completion
                    .continue_after_done(&snapshot, &menu(&snapshot))
                    .is_none(),
                "{label}"
            );
        }
    }

    #[test]
    fn t15_form_completion_revalidates_complete_ready_effect_after_done() {
        for changed in [None, Some(0), Some(2), Some(3)] {
            let mut completion = completion();
            let original = form(true);
            completion.observe(&original, Some(&document(1)));
            assert!(completion.can_continue_after_done(&original, &menu(&original)));
            let mut fresh = original.clone();
            if let Some(index) = changed {
                fresh["choices"][index]["effect"]["formState"] =
                    json!(["Priority", "newsletter=yes"]);
            }
            completion.observe(&fresh, Some(&document(1)));
            // Ordinary identity tracking allows formState to evolve while
            // filling; DONE must additionally compare the pre-provider state.
            assert!(completion.ready.is_some());
            let selected = completion.revalidate_after_done(&original, &fresh, &menu(&original));
            assert_eq!(selected.is_some(), changed.is_none());
            if changed.is_some() {
                assert!(completion.stopped);
                completion.observe(&fresh, Some(&document(1)));
                assert!(!completion.can_continue_after_done(&fresh, &menu(&fresh)));
                let mut offered = menu(&fresh);
                completion.constrain(&fresh, &mut offered);
                assert!(
                    !offered
                        .iter()
                        .any(|action| matches!(action.operation.as_str(), "submit" | "enter"))
                );
            }
        }
    }

    #[test]
    fn t15_form_completion_requires_unique_nonempty_option_value() {
        for (value, duplicate_disabled) in [("shared", false), ("shared", true), ("", false)] {
            let mut snapshot = form(true);
            snapshot["choices"][2]["current"] = json!(value);
            snapshot["choices"][2]["options"][1]["value"] = json!(value);
            if !value.is_empty() {
                snapshot["choices"][2]["options"][0]["value"] = json!(value);
                snapshot["choices"][2]["options"][0]["disabled"] = json!(duplicate_disabled);
            }
            let mut completion = completion();
            completion.observe(&snapshot, Some(&document(1)));
            assert!(
                completion
                    .continue_after_done(&snapshot, &menu(&snapshot))
                    .is_none()
            );
        }
    }

    #[test]
    fn t15_form_completion_consumed_form_stays_suppressed_after_push_state() {
        for ordinary_submit in [false, true] {
            let mut completion = completion();
            let snapshot = form(true);
            completion.observe(&snapshot, Some(&document(1)));
            if ordinary_submit {
                let action = menu(&snapshot)
                    .into_iter()
                    .find(|action| action.operation == "submit")
                    .unwrap();
                completion.dispatched(&snapshot, &action);
            } else {
                assert!(
                    completion
                        .continue_after_done(&snapshot, &menu(&snapshot))
                        .is_some()
                );
            }
            let mut changed = snapshot.clone();
            changed["url"] = json!("https://example.test/pending");
            let mut context = document(1);
            context.url = changed["url"].as_str().unwrap().to_owned();
            completion.observe(&changed, Some(&context));
            let mut offered = menu(&changed);
            completion.constrain(&changed, &mut offered);
            assert!(
                !offered
                    .iter()
                    .any(|action| matches!(action.operation.as_str(), "submit" | "enter"))
            );
            assert!(completion.continue_after_done(&changed, &offered).is_none());
            for new_document in [
                document(2),
                DocumentIdentity {
                    loader: "new-loader".into(),
                    ..context
                },
            ] {
                completion.observe(&changed, Some(&new_document));
                let mut offered = menu(&changed);
                let count = offered.len();
                completion.constrain(&changed, &mut offered);
                assert_eq!(offered.len(), count);
            }
        }
    }

    #[test]
    fn t15_form_completion_matches_articles_consistently() {
        for object in ["the registration", "the local registration", "registration"] {
            for (label, expected) in [
                ("Complete the registration", true),
                ("Complete the local registration", true),
                ("Complete registration", true),
                ("Complete the account", false),
                ("Complete another registration", false),
            ] {
                let goal =
                    format!("Complete {object} for Lin, lin@example.test, with Priority service.");
                let mut completion =
                    FormCompletion::new(&goal, values().as_object().unwrap()).unwrap();
                let mut snapshot = form(true);
                snapshot["choices"][3]["label"] = json!(label);
                completion.observe(&snapshot, Some(&document(1)));
                assert_eq!(
                    completion
                        .continue_after_done(&snapshot, &menu(&snapshot))
                        .is_some(),
                    expected,
                    "{object}: {label}"
                );
            }
        }
        let mut snapshot = form(true);
        snapshot["choices"][3]["label"] = json!("Complete the registration");
        let mut duplicate = snapshot["choices"][3].clone();
        duplicate["id"] = json!("duplicate");
        duplicate["label"] = json!("Complete registration");
        snapshot["choices"].as_array_mut().unwrap().push(duplicate);
        let mut completion = completion();
        completion.observe(&snapshot, Some(&document(1)));
        assert!(
            completion
                .continue_after_done(&snapshot, &menu(&snapshot))
                .is_none()
        );
    }

    #[test]
    fn t15_form_completion_normal_submit_consumes_single_opportunity() {
        let mut completion = completion();
        let snapshot = form(true);
        completion.observe(&snapshot, Some(&document(1)));
        let selected = menu(&snapshot)
            .into_iter()
            .find(|action| action.operation == "submit")
            .unwrap();
        completion.dispatched(&snapshot, &selected);
        assert!(
            completion
                .continue_after_done(&snapshot, &menu(&snapshot))
                .is_none()
        );
        let mut offered = menu(&snapshot);
        completion.constrain(&snapshot, &mut offered);
        assert!(
            !offered
                .iter()
                .any(|action| matches!(action.operation.as_str(), "submit" | "enter"))
        );
    }
}
