use super::{Action, native_checkbox_state, proposal};
use crate::browser::{ActionPrecondition, FormActionPrecondition};
use serde_json::{Map, Value};
use std::collections::HashSet;

mod form_completion;
use form_completion::FormCompletion;

#[derive(Clone, Debug)]
struct FillIntent {
    value: String,
    replace_label: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Phase {
    fills: Vec<FillIntent>,
    choices: Vec<String>,
    open: Option<String>,
    search: Option<String>,
    reject_before_fill: bool,
}

impl Phase {
    fn is_choice_only(&self) -> bool {
        !self.choices.is_empty()
            && self.fills.is_empty()
            && self.open.is_none()
            && self.search.is_none()
    }
}

#[derive(Clone, Debug)]
struct TimeIntent {
    after: u16,
    checkbox: String,
    activation: TimeActivation,
}

#[derive(Clone, Debug)]
enum TimeActivation {
    Initial,
    AfterLink { label: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DocumentIdentity {
    world: i64,
    loader: String,
    url: String,
}

struct InitialFields {
    fills: [FillIntent; 2],
    document: Option<DocumentIdentity>,
    controls: Option<[Value; 2]>,
    consumed: [bool; 2],
    finished: bool,
}

struct OrderedChoice {
    intent: Phase,
    document: Option<DocumentIdentity>,
    same_document: bool,
    controls: Option<[Value; 2]>,
    current: Option<[Value; 2]>,
    selected: bool,
    submitted: bool,
    stopped: bool,
}

#[derive(Debug, PartialEq)]
pub(super) struct OrderedSubmitBinding(Value);

#[derive(Clone)]
struct LinkTransition {
    from: DocumentIdentity,
    href: String,
}

struct PendingAction {
    action: Action,
    label: String,
    link: Option<LinkTransition>,
    explicit_open: bool,
}

#[derive(Clone)]
struct SearchSequence {
    phase: usize,
    document: DocumentIdentity,
    controls: Vec<Value>,
    search_target: String,
    completed: bool,
    open_dispatched: Option<String>,
}

struct SequenceAction {
    action: Action,
    search: bool,
    sequence: SearchSequence,
    controls: Vec<Value>,
}

impl SequenceAction {
    fn matches(&self, action: &Action) -> bool {
        self.action.operation == action.operation
            && self.action.target == action.target
            && self.action.value == action.value
    }
}

#[derive(Clone)]
struct ExactChoice {
    target: String,
    value: Option<String>,
    current_matches: bool,
}

#[derive(Eq, Hash, PartialEq)]
enum TimeChoice {
    Slot(u16),
    Checkbox,
}

#[derive(Clone)]
struct ReservedChoice {
    expected: ExactChoice,
    control: Value,
}

#[derive(Clone)]
struct ChoiceReservation {
    phase: usize,
    document: DocumentIdentity,
    choices: Vec<ReservedChoice>,
}

impl ExactChoice {
    fn matches_action(&self, action: &Action) -> bool {
        let operation = if self.value.is_some() {
            "select"
        } else {
            "click"
        };
        !self.current_matches
            && self.target == action.target
            && self.value == action.value
            && action.operation == operation
    }
}

impl ChoiceReservation {
    fn matches_action(&self, action: &Action) -> bool {
        self.choices
            .iter()
            .any(|choice| choice.expected.matches_action(action))
    }

    // None invalidates the proof. A still-bound but unchanged control may
    // reflect a delayed update, so keep waiting without repeating the input.
    fn observed_match(
        &self,
        phase: usize,
        intent: &Phase,
        document: Option<&DocumentIdentity>,
        choices: &[Value],
    ) -> Option<bool> {
        if self.phase != phase || document != Some(&self.document) {
            return None;
        }
        let bound = bind_choices(intent, choices)?;
        let unchanged = bound.len() == self.choices.len()
            && bound.iter().zip(&self.choices).all(|(current, previous)| {
                current.target == previous.expected.target
                    && current.value == previous.expected.value
                    && choices
                        .iter()
                        .find(|choice| choice["id"] == current.target)
                        .is_some_and(|choice| {
                            choice_identity(choice) == choice_identity(&previous.control)
                        })
            });
        unchanged.then(|| bound.iter().all(|choice| choice.current_matches))
    }
}

#[derive(Default)]
pub(super) struct Preparation {
    form_completion: Option<FormCompletion>,
    initial_fields: Option<InitialFields>,
    ordered_choice: Option<OrderedChoice>,
    phases: Vec<Phase>,
    phase: usize,
    consumed: HashSet<(usize, String)>,
    // Phase and clause index survive DOM replacement and allow a later A → B → A.
    attempted_choices: HashSet<(usize, usize)>,
    attempted_times: HashSet<(DocumentIdentity, u64, TimeChoice)>,
    pending: Option<PendingAction>,
    choice_reservation: Option<ChoiceReservation>,
    awaiting_choice: Option<ChoiceReservation>,
    initial_choices: Option<ChoiceReservation>,
    initial_choices_observed: bool,
    sequence_action: Option<SequenceAction>,
    search_sequence: Option<SearchSequence>,
    find_open_completed: bool,
    document: Option<DocumentIdentity>,
    rejected: bool,
    time: Option<TimeIntent>,
    time_active: bool,
    time_consumed: bool,
    previous_time_present: bool,
    time_document: Option<DocumentIdentity>,
    time_condition: Option<FormActionPrecondition>,
    governed: bool,
    rule: &'static str,
    fallback: Option<&'static str>,
    unsupported_time: bool,
}

impl Preparation {
    // Exhaustive on purpose: a new reservation or phase must opt in explicitly.
    pub(super) fn allows_batch(&self) -> bool {
        matches!(self, Self {
            form_completion: None,
            initial_fields: None,
            ordered_choice: None,
            phases,
            phase: 0,
            consumed,
            attempted_choices,
            attempted_times,
            pending: None,
            choice_reservation: None,
            awaiting_choice: None,
            initial_choices: None,
            initial_choices_observed: false,
            sequence_action: None,
            search_sequence: None,
            find_open_completed: false,
            document: None,
            rejected: false,
            time: None,
            time_active: false,
            time_consumed: false,
            previous_time_present: false,
            time_document: None,
            time_condition: None,
            governed: false,
            rule: "" | "model",
            fallback: None,
            unsupported_time: false,
        } if phases.is_empty() && consumed.is_empty() && attempted_choices.is_empty() && attempted_times.is_empty())
    }

    pub(super) fn new(goal: &str, values: &Map<String, Value>) -> Self {
        let body = trusted_body(goal, values);
        let mut result = Self::default();
        let Some(body) = body else {
            return result;
        };
        result.form_completion = FormCompletion::new(body, values);
        if let Some(fills) = parse_initial_rail(body, values) {
            result.initial_fields = Some(InitialFields {
                fills,
                document: None,
                controls: None,
                consumed: [false; 2],
                finished: false,
            });
            return result;
        }
        if let Some(intent) = parse_ordered_choice(body) {
            result.ordered_choice = Some(OrderedChoice {
                intent,
                document: None,
                same_document: false,
                controls: None,
                current: None,
                selected: false,
                submitted: false,
                stopped: false,
            });
            return result;
        }
        let mut pieces = body.split(" then ").flat_map(split_open_edit);
        let first = pieces.next().unwrap_or_default().trim_end_matches(',');
        if let Some(phase) = parse_phase(first, values) {
            result.phases.push(phase);
            for piece in pieces {
                let Some(phase) = parse_phase(piece, values) else {
                    result.phases.clear();
                    break;
                };
                if phase.open.is_some()
                    && phase.fills.is_empty()
                    && phase.choices.is_empty()
                    && let Some(previous) = result.phases.last_mut()
                    && !previous.choices.is_empty()
                    && previous.open.is_none()
                {
                    previous.open = phase.open;
                } else {
                    result.phases.push(phase);
                }
            }
        } else if first.eq_ignore_ascii_case("Reject all optional cookies")
            && let Some(second) = pieces.next()
            && pieces.next().is_none()
            && let Some(mut phase) = parse_phase(second, values)
            && !phase.fills.is_empty()
        {
            phase.reject_before_fill = true;
            result.phases.push(phase);
        }
        result.time = parse_time_intent(body);
        result.unsupported_time = result.time.is_none()
            && body
                .to_ascii_lowercase()
                .contains("choose the earliest slot after ");
        if result
            .phases
            .iter()
            .all(|phase| phase.fills.is_empty() && phase.choices.is_empty())
        {
            result.phases.clear();
        }
        result
    }

    pub(super) fn observe(&mut self, snapshot: &Value, context: Option<(i64, &str)>) {
        if self.phases.is_empty()
            && self.time.is_none()
            && self.initial_fields.is_none()
            && self.ordered_choice.is_none()
            && self.form_completion.is_none()
        {
            return;
        }
        let choices = public_choices(snapshot);
        let url = snapshot["url"].as_str().unwrap_or_default();
        let document = context.map(|(world, loader)| DocumentIdentity {
            world,
            loader: loader.to_owned(),
            url: url.to_owned(),
        });
        if let Some(form) = &mut self.form_completion {
            form.observe(snapshot, document.as_ref());
        }
        if let Some(initial) = &mut self.initial_fields {
            if initial.document.is_none() {
                initial.document = document.clone();
            }
            initial.finished |= document.is_none() || document != initial.document;
            self.document = document;
            return;
        }
        if let Some(ordered) = &mut self.ordered_choice {
            if ordered.document.is_none() {
                ordered.document = document.clone();
            }
            ordered.same_document = document
                .as_ref()
                .zip(ordered.document.as_ref())
                .is_some_and(|(current, original)| {
                    current.world == original.world && current.loader == original.loader
                });
            ordered.stopped |= document.is_none() || document != ordered.document;
            self.document = document;
            return;
        }
        if !self.initial_choices_observed {
            self.initial_choices_observed = true;
            self.initial_choices = self
                .phases
                .first()
                .filter(|phase| phase.is_choice_only())
                .and_then(|phase| bind_choices(phase, choices))
                .filter(|bound| bound.iter().all(|item| item.current_matches))
                .and_then(|bound| reserve_choices(0, document.as_ref(), choices, &bound));
        }
        if let Some(proof) = self.awaiting_choice.take()
            && let Some(phase) = self.phases.get(self.phase)
        {
            match proof.observed_match(self.phase, phase, document.as_ref(), choices) {
                Some(true) => self.phase += 1,
                Some(false) => self.awaiting_choice = Some(proof),
                None => {}
            }
        }
        let pending = self.pending.take();
        let followed_link = pending
            .as_ref()
            .and_then(|pending| pending.link.as_ref())
            .is_some_and(|link| {
                document.as_ref().is_some_and(|current| {
                    current.url == link.href && current.loader != link.from.loader
                })
            });
        if let Some(pending) = &pending {
            let action = &pending.action;
            let label = &pending.label;
            if action.operation == "click" && label.eq_ignore_ascii_case("Reject all") {
                self.rejected = !choices.iter().any(|choice| {
                    choice["label"]
                        .as_str()
                        .is_some_and(|label| label.eq_ignore_ascii_case("Reject all"))
                });
            }
            if let Some(phase) = self.phases.get(self.phase) {
                let opened = phase.open.as_deref().is_some_and(|open| {
                    action.operation == "click" && open.eq_ignore_ascii_case(label) && followed_link
                });
                if opened && pending.explicit_open {
                    self.find_open_completed = true;
                }
                if opened {
                    self.phase += 1;
                }
            }
        }
        if let Some(sequence) = &mut self.search_sequence
            && (document.as_ref() != Some(&sequence.document)
                || !controls_match(&sequence.controls, choices))
        {
            sequence.completed = false;
        }
        let candidate = self
            .time
            .as_ref()
            .and_then(|intent| bind_time(intent, choices));
        // formOwner is only a snapshot-local index. Native identities survive
        // reordering, while a replacement pair must end this preparation.
        if self.time_active
            && (self.time_document != document
                || self
                    .time_condition
                    .as_ref()
                    .zip(candidate.as_ref())
                    .is_none_or(|(previous, current)| {
                        previous.native_form_id != current.native_form_id
                            || previous.select_target != current.select_target
                            || previous.checkbox_target != current.checkbox_target
                    }))
        {
            self.time_active = false;
            self.time_consumed = true;
        }
        let activated = self
            .time
            .as_ref()
            .is_some_and(|intent| match &intent.activation {
                TimeActivation::Initial => true,
                TimeActivation::AfterLink { label } => {
                    followed_link
                        && !self.previous_time_present
                        && pending
                            .as_ref()
                            .is_some_and(|pending| label.eq_ignore_ascii_case(&pending.label))
                }
            });
        if !self.time_consumed
            && candidate.is_some()
            && document.is_some()
            && (activated || self.time_active)
        {
            self.time_active = true;
            self.time_document = document.clone();
        }
        self.previous_time_present = self
            .time
            .as_ref()
            .is_some_and(|intent| time_pair_present(intent, choices));
        self.time_condition = self.time_active.then_some(candidate).flatten();
        self.document = document;
    }

    pub(super) fn select(
        &mut self,
        snapshot: &Value,
        values: &Map<String, Value>,
        available: &mut Vec<Action>,
    ) -> Option<Action> {
        self.rule = "model";
        self.governed = false;
        self.fallback = None;
        self.choice_reservation = None;
        self.sequence_action = None;
        if let Some(form) = &self.form_completion {
            form.constrain(snapshot, available);
        }
        if let Some(initial) = &mut self.initial_fields {
            let selected = initial.select(snapshot, values, available);
            if selected.is_some() {
                self.rule = "supplied_fill";
                self.governed = true;
            }
            return selected;
        }
        if let Some(ordered) = &mut self.ordered_choice {
            let selected = ordered.select(snapshot, available);
            self.governed = ordered.current.is_some();
            if self.governed {
                self.rule = if selected.is_some() {
                    "exact_choice"
                } else {
                    "ordered_submit"
                };
            }
            return selected;
        }
        if self.phases.is_empty() && self.time.is_none() {
            if self.unsupported_time {
                self.fallback = Some("unsupported_time_clause");
            }
            return None;
        }
        let choices = public_choices(snapshot);
        if let Some(initial) = self.initial_choices.take()
            && self.phase == 0
            && initial.observed_match(0, &self.phases[0], self.document.as_ref(), choices)
                == Some(true)
            && let Some(next) = self.phases.get(1).filter(|phase| phase.is_choice_only())
            && let Some(bound) = bind_choices(next, choices)
            && bound.len() == initial.choices.len()
            && bound.iter().all(|item| {
                choices
                    .iter()
                    .filter(|choice| choice["id"] == item.target)
                    .count()
                    == 1
                    && initial
                        .choices
                        .iter()
                        .any(|previous| previous.expected.target == item.target)
            })
            && correction(snapshot, available, &bound).is_some()
        {
            // A matching initial condition needs no input. Subsequent phases
            // still require an acknowledged action on the original binding.
            self.phase = 1;
        }
        let searched = self
            .search_sequence
            .as_ref()
            .is_some_and(|sequence| sequence.phase == self.phase);
        if let Some(phase) = self.phases.get(self.phase) {
            restrict_before_navigation(&self.phases[self.phase..], choices, available);
            if !searched && (!phase.reject_before_fill || self.rejected) {
                for intent in &phase.fills {
                    if let Some((key, target)) = bind_fill(intent, choices, values)
                        && !self.consumed.contains(&(self.phase, key.to_owned()))
                        && let Some(action) = available.iter().find(|action| {
                            action.operation == "fill"
                                && action.target == target["id"]
                                && action.value.as_deref() == Some(intent.value.as_str())
                        })
                        && ordinary(snapshot, action)
                    {
                        self.rule = "supplied_fill";
                        self.governed = true;
                        return Some(action.clone());
                    }
                }
                if !phase.fills.is_empty() {
                    self.fallback = Some("supplied_fill_not_applicable");
                }
            }
            // A partial menu cannot authorize a correction or prove progress,
            // but it must still exclude choices that were already attempted.
            for (index, wanted) in phase.choices.iter().enumerate() {
                if self.attempted_choices.contains(&(self.phase, index)) {
                    available.retain(|action| {
                        !choices.iter().any(|control| {
                            control["id"] == action.target
                                && is_choice_attempt(control, action, wanted)
                        })
                    });
                }
            }
            if let Some(bound) = bind_choices(phase, choices) {
                if !searched {
                    self.choice_reservation =
                        reserve_choices(self.phase, self.document.as_ref(), choices, &bound);
                }
                self.governed = true;
                available.retain(|action| !contradicts(action, &bound));
                if let Some(open) = &phase.open
                    && !bound.iter().all(|item| item.current_matches)
                {
                    available.retain(|action| {
                        !choices.iter().any(|choice| {
                            choice["id"] == action.target
                                && !bound.iter().any(|item| item.target == action.target)
                                && named(choice, open)
                        })
                    });
                }
                if self.choice_reservation.is_some()
                    && let Some(action) = correction(snapshot, available, &bound)
                {
                    self.rule = "exact_choice";
                    return Some(action);
                }
            }
        }
        let sequence_selection = self.select_sequence(snapshot, values, available);
        if searched || sequence_selection.is_some() {
            return sequence_selection;
        }
        // Losing one member of a time pair stops preparation but does not
        // put an attempted selection back into the model's menu.
        if !self.attempted_times.is_empty() {
            available.retain(|action| {
                self.time_attempt(choices, action)
                    .is_none_or(|attempt| !self.attempted_times.contains(&attempt))
            });
        }
        if let Some(condition) = &self.time_condition {
            self.governed = true;
            let bound = vec![
                ExactChoice {
                    target: condition.select_target.clone(),
                    value: Some(condition.expected_value.clone()),
                    current_matches: choices.iter().any(|choice| {
                        choice["id"] == condition.select_target
                            && choice["current"] == condition.expected_value
                    }),
                },
                ExactChoice {
                    target: condition.checkbox_target.clone(),
                    value: None,
                    current_matches: choices.iter().any(|choice| {
                        choice["id"] == condition.checkbox_target
                            && native_checkbox_state(choice) == Some(true)
                    }),
                },
            ];
            available.retain(|action| !contradicts(action, &bound));
            if !bound.iter().all(|item| item.current_matches) {
                available.retain(|action| !self.is_same_form_submit(snapshot, action, condition));
            }
            if let Some(action) = correction(snapshot, available, &bound) {
                self.rule = "earliest_time";
                return Some(action);
            }
        } else if self
            .time
            .as_ref()
            .is_some_and(|intent| time_pair_present(intent, choices))
        {
            self.fallback = Some(if self.time_consumed {
                "time_phase_finished"
            } else {
                "time_predecessor_unproven"
            });
        }
        None
    }

    pub(super) fn ready_ordered_submit(
        &self,
        snapshot: &Value,
        offered: &[Action],
    ) -> Option<OrderedSubmitBinding> {
        let ordered = self.ordered_choice.as_ref()?;
        if ordered.submitted || ordered.stopped || !ordered.same_document {
            return None;
        }
        let document = ordered.document.as_ref()?;
        let controls = ordered.current.as_ref()?;
        let bound = bind_choices(&ordered.intent, public_choices(snapshot))?;
        if bound.len() != 1 || !bound[0].current_matches {
            return None;
        }
        let mut submits = offered.iter().filter(|action| {
            action.operation == "submit"
                && action.target == controls[1]["id"]
                && action.preparation_label.is_none()
                && ordinary(snapshot, action)
        });
        submits.next()?;
        if submits.next().is_some() {
            return None;
        }
        // Snapshot-local formOwner numbers may change; the actual native form,
        // complete effects, exact controls and selected value must stay the same.
        Some(OrderedSubmitBinding(serde_json::json!([
            document.world,
            document.loader,
            document.url,
            controls.each_ref().map(|choice| serde_json::json!([
                choice_identity(choice),
                choice["nativeFormId"],
                choice["effect"],
                choice["current"]
            ]))
        ])))
    }

    pub(super) fn can_continue_after_done(&self, snapshot: &Value, offered: &[Action]) -> bool {
        self.form_completion
            .as_ref()
            .is_some_and(|form| form.can_continue_after_done(snapshot, offered))
    }

    pub(super) fn revalidate_after_done(
        &mut self,
        snapshot: &Value,
        fresh: &Value,
        offered: &[Action],
    ) -> Option<Action> {
        let action = self
            .form_completion
            .as_mut()?
            .revalidate_after_done(snapshot, fresh, offered)?;
        self.governed = true;
        self.rule = "explicit_form_completion";
        Some(action)
    }

    pub(super) fn precondition(
        &self,
        snapshot: &Value,
        action: &Action,
    ) -> Option<ActionPrecondition> {
        if let Some(condition) = self
            .form_completion
            .as_ref()
            .and_then(|form| form.precondition(action))
        {
            return Some(condition);
        }
        if let Some(ordered) = &self.ordered_choice {
            return ordered.precondition(action);
        }
        if let Some(selected) = &self.sequence_action
            && selected.matches(action)
        {
            return Some(ActionPrecondition::Controls(selected.controls.clone()));
        }
        if let Some(reservation) = &self.choice_reservation
            && reservation.phase == self.phase
            && Some(&reservation.document) == self.document.as_ref()
            && reservation.matches_action(action)
        {
            return Some(ActionPrecondition::Controls(
                reservation
                    .choices
                    .iter()
                    .map(|choice| choice.control.clone())
                    .collect(),
            ));
        }
        let condition = self.time_condition.as_ref()?;
        if action.operation == "click" && action.target == condition.checkbox_target {
            let choices = public_choices(snapshot);
            let select = choices
                .iter()
                .find(|c| c["id"] == condition.select_target)?;
            let checkbox = choices
                .iter()
                .find(|c| c["id"] == condition.checkbox_target)?;
            return Some(ActionPrecondition::Controls(vec![
                select.clone(),
                checkbox.clone(),
            ]));
        }
        if action.operation == "select" && action.target == condition.select_target
            || self.is_same_form_submit(snapshot, action, condition)
        {
            Some(ActionPrecondition::Form(condition.clone()))
        } else {
            None
        }
    }

    fn is_same_form_submit(
        &self,
        snapshot: &Value,
        action: &Action,
        condition: &FormActionPrecondition,
    ) -> bool {
        if !matches!(action.operation.as_str(), "submit" | "enter") {
            return false;
        }
        let choices = public_choices(snapshot);
        let select = choices
            .iter()
            .find(|choice| choice["id"] == condition.select_target);
        let submit = choices.iter().find(|choice| choice["id"] == action.target);
        match (select, submit) {
            (Some(select), Some(submit)) => {
                select["formOwner"].is_u64() && select["formOwner"] == submit["formOwner"]
            }
            _ => false,
        }
    }

    fn time_attempt(
        &self,
        choices: &[Value],
        action: &Action,
    ) -> Option<(DocumentIdentity, u64, TimeChoice)> {
        let intent = self.time.as_ref()?;
        let document = self.document.as_ref()?;
        if !matches!(intent.activation, TimeActivation::Initial)
            && self.time_document.as_ref() != Some(document)
        {
            return None;
        }
        let target = choices
            .iter()
            .find(|choice| choice["id"] == action.target)?;
        let form = target["nativeFormId"].as_u64()?;
        let value = intent.dispatched_slot(target, action)?;
        Some((document.clone(), form, value))
    }

    pub(super) fn dispatched(&mut self, snapshot: &Value, action: &Action, completed: bool) {
        if let Some(form) = &mut self.form_completion {
            form.dispatched(snapshot, action);
        }
        if let Some(ordered) = &mut self.ordered_choice {
            ordered.dispatched(action, completed);
            return;
        }
        if let Some(initial) = &mut self.initial_fields {
            initial.dispatched(action, completed);
            return;
        }
        if self.phases.is_empty() && self.time.is_none() {
            return;
        }
        let choices = public_choices(snapshot);
        let selected_sequence = self.sequence_action.take().filter(|selected| {
            selected.matches(action)
                && selected.sequence.phase == self.phase
                && Some(&selected.sequence.document) == self.document.as_ref()
                && controls_match(&selected.controls, choices)
        });
        let explicit_open = selected_sequence
            .as_ref()
            .is_some_and(|selected| !selected.search)
            && completed;
        if let Some(selected) = selected_sequence {
            if selected.search {
                let mut sequence = selected.sequence;
                sequence.completed = completed;
                self.search_sequence = Some(sequence);
            } else if let Some(sequence) = &mut self.search_sequence {
                sequence.completed = false;
                sequence.open_dispatched = Some(action.target.clone());
            }
        }
        // A lost acknowledgement or a reset control cannot prove that the
        // handler did nothing. Only consume an attempt once input has started.
        let target = choices.iter().find(|choice| choice["id"] == action.target);
        if let Some(phase) = self.phases.get(self.phase)
            && matches!(action.operation.as_str(), "click" | "select")
            && let Some(target) = target
        {
            for (index, wanted) in phase.choices.iter().enumerate() {
                if is_choice_attempt(target, action, wanted) {
                    self.attempted_choices.insert((self.phase, index));
                }
            }
        }
        // Only an acknowledged dispatch on a full binding can establish
        // phase progress. Intervening input invalidates it, a wait does not.
        if action.operation != "wait" {
            self.awaiting_choice = self.choice_reservation.take().filter(|reservation| {
                completed
                    && reservation.phase == self.phase
                    && self.phase + 1 < self.phases.len()
                    && self.phases[self.phase].is_choice_only()
                    && reservation.matches_action(action)
                    && ordinary(snapshot, action)
            });
        }
        if let Some(condition) = &self.time_condition
            && self.is_same_form_submit(snapshot, action, condition)
        {
            self.time_consumed = true;
            self.time_active = false;
        } else if let Some(attempt) = self.time_attempt(choices, action) {
            self.attempted_times.insert(attempt);
        }
        if action.operation == "fill"
            && let Some(phase) = self.phases.get(self.phase)
            && !phase.fills.is_empty()
        {
            // The request key, rather than a replaceable DOM node, consumes preparation.
            if let Some(choice) = choices.iter().find(|choice| choice["id"] == action.target) {
                for alias in choice_names(choice) {
                    self.consumed.insert((self.phase, alias.to_owned()));
                }
            }
        }
        let label = target
            .and_then(|choice| choice["label"].as_str())
            .unwrap_or_default();
        self.pending = if completed {
            let link = link_transition(snapshot, action, self.document.as_ref());
            Some(PendingAction {
                action: action.clone(),
                label: label.to_owned(),
                link,
                explicit_open,
            })
        } else {
            None
        };
    }

    pub(super) fn evidence(&self, ordinal: u64, snapshot: u64, action: &Action) -> Option<String> {
        if !self.governed && self.fallback.is_none() {
            return None;
        }
        let identity = crate::sha256_hex(action.target.as_bytes());
        Some(format!(
            "decision:ordinal={ordinal} snapshot={snapshot} phase={} rule={} fallback={} operation={} target={}",
            self.phase,
            self.rule,
            self.fallback.unwrap_or("none"),
            action.operation,
            &identity[..16]
        ))
    }

    pub(super) fn completion_evidence(&self) -> Option<&'static str> {
        self.find_open_completed
            .then_some("preparation_sequence:find_open_verified_v1")
    }

    fn select_sequence(
        &mut self,
        snapshot: &Value,
        values: &Map<String, Value>,
        available: &mut Vec<Action>,
    ) -> Option<Action> {
        let phase = self.phases.get(self.phase)?;
        let search = phase.search.as_deref()?;
        let open = phase.open.as_deref()?;
        let choices = public_choices(snapshot);
        let previous = self
            .search_sequence
            .as_ref()
            .filter(|sequence| sequence.phase == self.phase);
        if let Some(previous) = previous {
            // A dispatched search is never offered again in this phase, including replacement nodes.
            available.retain(|action| {
                action.target != previous.search_target && !named_target(choices, action, search)
            });
            self.governed = true;
        }
        if let Some(target) = previous.and_then(|sequence| sequence.open_dispatched.as_deref()) {
            available
                .retain(|action| action.target != target && !named_target(choices, action, open));
        }
        let controls = ready_search_controls(phase, choices, values);
        if controls.is_none() {
            if let Some(sequence) = &mut self.search_sequence
                && sequence.phase == self.phase
            {
                sequence.completed = false;
            }
            return None;
        }
        let controls = controls?;
        let document = self.document.as_ref()?;
        let (searching, label) = if let Some(previous) = previous {
            if !previous.completed
                || previous.document != *document
                || !controls_match(&previous.controls, choices)
            {
                self.fallback = Some("search_predecessor_unproven");
                return None;
            }
            (false, open)
        } else {
            if choices.iter().any(|choice| named(choice, open)) {
                return None;
            }
            (true, search)
        };
        let matches: Vec<_> = choices
            .iter()
            .filter(|choice| named(choice, label))
            .collect();
        if matches.len() != 1 {
            return None;
        }
        let target = matches[0];
        if target["operation"] != "click"
            || target["disabled"] == true
            || if searching {
                target["tag"] != "BUTTON"
                    && !(target["tag"] == "INPUT" && target["inputType"] == "button")
            } else {
                target["tag"] != "A"
            }
        {
            return None;
        }
        let actions: Vec<_> = available
            .iter()
            .filter(|action| {
                action.target == target["id"]
                    && action.operation == "click"
                    && action.value.is_none()
            })
            .collect();
        if actions.len() != 1 {
            return None;
        }
        let action = actions[0].clone();
        if !searching && link_transition(snapshot, &action, Some(document)).is_none() {
            return None;
        }
        let sequence = previous.cloned().unwrap_or_else(|| SearchSequence {
            phase: self.phase,
            document: document.clone(),
            controls: controls.clone(),
            search_target: action.target.clone(),
            completed: false,
            open_dispatched: None,
        });
        let mut guarded = controls;
        guarded.push(target.clone());
        self.sequence_action = Some(SequenceAction {
            action: action.clone(),
            search: searching,
            sequence,
            controls: guarded,
        });
        self.governed = true;
        self.fallback = None;
        self.rule = if searching {
            "explicit_search"
        } else {
            "explicit_open"
        };
        Some(action)
    }
}

impl InitialFields {
    fn select(
        &mut self,
        snapshot: &Value,
        values: &Map<String, Value>,
        available: &[Action],
    ) -> Option<Action> {
        if self.document.is_none() || self.finished {
            return None;
        }
        let choices = public_choices(snapshot);
        let pair = self
            .fills
            .each_ref()
            .map(|fill| bind_field(fill, choices, values));
        let [Some((from_key, from)), Some((to_key, to))] = pair else {
            self.finished = true;
            return None;
        };
        let pair = [from, to];
        if from_key != "From station"
            || to_key != "To station"
            || !from["formOwner"].is_u64()
            || from["formOwner"] != to["formOwner"]
            || from["id"] == to["id"]
            || pair
                .iter()
                .zip(&self.fills)
                .enumerate()
                .any(|(index, (choice, fill))| {
                    let current = choice["current"].as_str().unwrap_or_default();
                    !current.is_empty() && current != fill.value
                        || self.consumed[index] && current != fill.value
                })
            || self.controls.as_ref().is_some_and(|previous| {
                pair.iter().zip(previous).any(|(current, previous)| {
                    prepared_control_identity(current) != prepared_control_identity(previous)
                })
            })
        {
            self.finished = true;
            return None;
        }
        if self.controls.is_none() {
            self.controls = Some([from.clone(), to.clone()]);
        }
        for (index, fill) in self.fills.iter().enumerate() {
            if pair[index]["current"] == fill.value {
                continue;
            }
            let target = pair[index];
            let matches: Vec<_> = available
                .iter()
                .filter(|action| {
                    action.operation == "fill"
                        && action.target == target["id"]
                        && action.value.as_deref() == Some(fill.value.as_str())
                        && action.preparation_label.is_none()
                })
                .collect();
            if matches.len() == 1 && ordinary(snapshot, matches[0]) {
                return Some(matches[0].clone());
            }
            self.finished = true;
            return None;
        }
        self.finished = true;
        None
    }

    fn dispatched(&mut self, action: &Action, completed: bool) {
        if self.finished {
            return;
        }
        let index = self.controls.as_ref().and_then(|controls| {
            controls
                .iter()
                .position(|choice| choice["id"] == action.target)
        });
        if let Some(index) = index {
            // Dispatch consumes the request field even when acknowledgement is lost.
            self.consumed[index] = true;
            self.finished = !completed
                || action.operation != "fill"
                || action.value.as_deref() != Some(self.fills[index].value.as_str());
        } else {
            self.finished = true;
        }
    }
}

impl OrderedChoice {
    fn select(&mut self, snapshot: &Value, available: &mut Vec<Action>) -> Option<Action> {
        self.current = None;
        let choices = public_choices(snapshot);
        if self.submitted || self.stopped && self.controls.is_some() {
            self.omit_submissions(choices, available, None);
            return None;
        }
        if self.stopped || self.document.is_none() {
            return None;
        }
        let Some(bound) = bind_choices(&self.intent, choices).filter(|bound| bound.len() == 1)
        else {
            self.stop(choices, available);
            return None;
        };
        let desired = &bound[0];
        let field = choices
            .iter()
            .find(|choice| choice["id"] == desired.target)?;
        let buttons: Vec<_> = choices
            .iter()
            .filter(|choice| named(choice, "Apply order"))
            .collect();
        let Some(button) = (buttons.len() == 1).then(|| buttons[0]) else {
            self.stop(choices, available);
            return None;
        };
        let submits: Vec<_> = available
            .iter()
            .filter(|action| {
                action.operation == "submit"
                    && action.preparation_label.is_none()
                    && action.target == button["id"]
                    && ordinary(snapshot, action)
            })
            .collect();
        if submits.len() != 1 {
            self.stop(choices, available);
            return None;
        }
        let pair = [field, button];
        if field["tag"] != "SELECT"
            || field["multiple"] == true
            || !field["formOwner"].is_u64()
            || field["formOwner"] != button["formOwner"]
            || !field["nativeFormId"].is_u64()
            || field["nativeFormId"] != button["nativeFormId"]
            || choices
                .iter()
                .filter(|choice| {
                    choice["formOwner"] == field["formOwner"]
                        && choice["operation"] == "click"
                        && matches!(choice["tag"].as_str(), Some("INPUT" | "BUTTON"))
                        && matches!(choice["inputType"].as_str(), Some("submit" | "image"))
                })
                .count()
                != 1
            || pair.iter().any(|choice| {
                choice["disabled"] == true
                    || choice["readonly"] == true
                    || choice["editable"] == true
            })
            || field["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|option| option["value"].as_str() == desired.value.as_deref())
                .count()
                != 1
            || self.controls.as_ref().is_some_and(|previous| {
                pair.iter().zip(previous).any(|(current, previous)| {
                    prepared_control_identity(current) != prepared_control_identity(previous)
                        || current["nativeFormId"] != previous["nativeFormId"]
                })
            })
            || self.selected && !desired.current_matches
        {
            self.stop(choices, available);
            return None;
        }
        let current = [field.clone(), button.clone()];
        self.controls.get_or_insert_with(|| current.clone());
        self.current = Some(current);
        available.retain(|action| !contradicts(action, &bound));
        self.omit_submissions(
            choices,
            available,
            desired
                .current_matches
                .then(|| button["id"].as_str())
                .flatten(),
        );
        correction(snapshot, available, &bound)
    }

    fn stop(&mut self, choices: &[Value], available: &mut Vec<Action>) {
        self.stopped = true;
        self.omit_submissions(choices, available, None);
    }

    fn omit_submissions(
        &self,
        choices: &[Value],
        available: &mut Vec<Action>,
        allowed_submit: Option<&str>,
    ) {
        let Some(bound) = &self.controls else {
            return;
        };
        available.retain(|action| {
            if action.operation == "submit" && allowed_submit == Some(action.target.as_str()) {
                return true;
            }
            if self.same_document && bound[1]["id"] == action.target {
                return false;
            }
            if !matches!(action.operation.as_str(), "submit" | "enter") {
                return true;
            }
            let Some(target) = choices.iter().find(|choice| choice["id"] == action.target) else {
                return true;
            };
            let owner = &target["nativeFormId"];
            if self.same_document && owner.is_u64() {
                if owner == &bound[0]["nativeFormId"]
                    || bound.iter().any(|previous| {
                        choices.iter().any(|current| {
                            current["id"] == previous["id"] && &current["nativeFormId"] == owner
                        })
                    })
                {
                    return false;
                }
                if bound.iter().any(|previous| {
                    choices
                        .iter()
                        .any(|current| current["id"] == previous["id"])
                }) {
                    return true;
                }
            }
            !(action.operation == "submit"
                && action.value.is_none()
                && action.preparation_label.is_none()
                && named(target, "Apply order")
                && matches!(target["tag"].as_str(), Some("INPUT" | "BUTTON"))
                && matches!(target["inputType"].as_str(), Some("submit" | "image"))
                && target["effect"]["destination"] == bound[1]["effect"]["destination"])
        });
    }

    fn precondition(&self, action: &Action) -> Option<ActionPrecondition> {
        let controls = self.current.as_ref()?;
        let selecting = action.operation == "select" && controls[0]["id"] == action.target;
        let submitting = action.operation == "submit" && controls[1]["id"] == action.target;
        (selecting || submitting).then(|| ActionPrecondition::Controls(controls.to_vec()))
    }

    fn dispatched(&mut self, action: &Action, completed: bool) {
        let Some(controls) = &self.current else {
            return;
        };
        if action.operation == "select" && controls[0]["id"] == action.target {
            self.selected = true;
            self.stopped |= !completed;
        }
        if action.operation == "submit" && controls[1]["id"] == action.target {
            // A possibly dispatched submit consumes this request even after navigation.
            self.submitted = true;
            self.stopped |= !completed;
        }
    }
}

fn prepared_control_identity(choice: &Value) -> Value {
    let mut effect = choice["effect"].clone();
    // An intended fill or select changes its formState across observations.
    // Each ordinary native dispatch still validates the complete fresh effect.
    if let Some(fields) = effect.as_object_mut() {
        fields.remove("formState");
    }
    serde_json::json!([choice_identity(choice), effect])
}

fn named(choice: &Value, label: &str) -> bool {
    choice["label"]
        .as_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(label))
}

fn named_target(choices: &[Value], action: &Action, label: &str) -> bool {
    choices
        .iter()
        .any(|choice| choice["id"] == action.target && named(choice, label))
}

fn controls_match(expected: &[Value], choices: &[Value]) -> bool {
    expected.iter().all(|previous| {
        let matches: Vec<_> = choices
            .iter()
            .filter(|choice| choice["id"] == previous["id"])
            .collect();
        matches.len() == 1
            && choice_identity(matches[0]) == choice_identity(previous)
            && matches[0]["current"] == previous["current"]
            && matches[0]["disabled"] == previous["disabled"]
            && matches[0]["readonly"] == previous["readonly"]
            && matches[0]["effect"] == previous["effect"]
    })
}

fn ready_search_controls(
    phase: &Phase,
    choices: &[Value],
    values: &Map<String, Value>,
) -> Option<Vec<Value>> {
    if phase.fills.len() != 1 || phase.fills[0].replace_label.is_some() || phase.reject_before_fill
    {
        return None;
    }
    let intent = &phase.fills[0];
    let (_, field) = bind_field(intent, choices, values)?;
    field["id"].as_str()?;
    if field["current"] != intent.value {
        return None;
    }
    let bound = bind_choices(phase, choices)?;
    if !bound.iter().all(|choice| choice.current_matches) {
        return None;
    }
    let mut controls = vec![field.clone()];
    for item in bound {
        let choice = choices.iter().find(|choice| choice["id"] == item.target)?;
        if choice["disabled"] == true || choice["readonly"] == true {
            return None;
        }
        controls.push(choice.clone());
    }
    Some(controls)
}

fn time_pair_present(intent: &TimeIntent, choices: &[Value]) -> bool {
    let checkboxes: Vec<_> = choices
        .iter()
        .filter(|choice| {
            native_checkbox_state(choice).is_some()
                && choice["formOwner"].is_u64()
                && choice["label"]
                    .as_str()
                    .is_some_and(|label| label.eq_ignore_ascii_case(&intent.checkbox))
        })
        .collect();
    checkboxes.len() == 1
        && choices.iter().any(|choice| {
            choice["tag"] == "SELECT"
                && choice["operation"] == "select"
                && choice["formOwner"] == checkboxes[0]["formOwner"]
        })
}

pub(super) fn trusted_body<'a>(goal: &'a str, values: &Map<String, Value>) -> Option<&'a str> {
    let body = if let Some((body, supplied)) = goal.split_once("\n\nProvided field values:") {
        let supplied: Value = serde_json::from_str(supplied.trim()).ok()?;
        if supplied.as_object() != Some(values) {
            return None;
        }
        body
    } else {
        goal
    };
    if body.contains(['"', '\'', '`', '“', '”', '‘', '’'])
        && parse_initial_rail(body.trim(), values).is_none()
    {
        return None;
    }
    Some(body.trim())
}

pub(super) fn positive(clause: &str) -> bool {
    !clause.split(|c: char| !c.is_alphanumeric()).any(|word| {
        matches!(
            word.to_ascii_lowercase().as_str(),
            "not" | "never" | "no" | "or" | "unless" | "if" | "maybe" | "later"
        )
    })
}

fn strip_verb<'a>(input: &'a str, verb: &str) -> Option<&'a str> {
    input
        .get(..verb.len())?
        .eq_ignore_ascii_case(verb)
        .then_some(&input[verb.len()..])
}

fn parse_initial_rail(body: &str, values: &Map<String, Value>) -> Option<[FillIntent; 2]> {
    if values.len() != 2 || !positive(body) {
        return None;
    }
    let rest = strip_verb(body, "save a rail itinerary from ")?;
    let (route, continuation) = rest.split_once('.')?;
    let (from, to) = route.split_once(" to ")?;
    let station = |name: &str| {
        !name.is_empty()
            && name.trim() == name
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-'))
            && !name.contains(" to ")
    };
    if !station(from)
        || !station(to)
        || from == to
        || values.get("From station").and_then(Value::as_str) != Some(from)
        || values.get("To station").and_then(Value::as_str) != Some(to)
    {
        return None;
    }
    if !continuation.is_empty() {
        let rest = strip_verb(
            continuation.strip_prefix(' ')?,
            "pick the earliest direct train after ",
        )?;
        let (after, preferences) = rest.split_once(", choose a ")?;
        parse_minutes(after)?;
        let preferences =
            preferences.strip_suffix(" coach, and use that train's listed platform.")?;
        let (seat, coach) = preferences.split_once(" seat in the ")?;
        if [seat, coach].iter().any(|label| {
            label.is_empty() || !label.chars().all(|c| c.is_alphanumeric() || c == '-')
        }) {
            return None;
        }
    }
    Some([from, to].map(|value| FillIntent {
        value: value.to_owned(),
        replace_label: None,
    }))
}

fn parse_ordered_choice(body: &str) -> Option<Phase> {
    let text = body.trim_end_matches('.');
    let rest = strip_verb(text, "select ")?;
    let (label, suffix) = rest.split_once(", apply the order")?;
    let plain = |value: &str| {
        !value.is_empty()
            && value.trim() == value
            && positive(value)
            && value
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-'))
            && !value.contains(" and ")
    };
    if !plain(label)
        || !suffix.is_empty()
            && !suffix
                .strip_prefix(", and verify that the status says ")
                .is_some_and(plain)
    {
        return None;
    }
    Some(Phase {
        choices: vec![label.to_owned()],
        ..Phase::default()
    })
}

// A leading open followed directly by a requested edit has the same
// sequencing requirement as an explicit "then".
fn split_open_edit(text: &str) -> impl Iterator<Item = &str> {
    let text = text.trim();
    let parts = strip_verb(text, "open ").and_then(|_| {
        [" and ", ", "]
            .into_iter()
            .filter_map(|separator| text.split_once(separator))
            .find(|(open, edit)| {
                open.len() > "open ".len()
                    && [
                        "replace ", "search ", "choose ", "select ", "enable ", "turn on ",
                    ]
                    .iter()
                    .any(|verb| strip_verb(edit, verb).is_some())
            })
    });
    let (first, next) = parts.map_or((text, None), |(open, edit)| (open, Some(edit)));
    std::iter::once(first).chain(next)
}

fn parse_phase(text: &str, values: &Map<String, Value>) -> Option<Phase> {
    let text = text.trim().trim_end_matches(['.', ',']);
    let mut phase = Phase::default();
    // Only combine field clauses on the same page. An open clause must
    // stand alone in its own phase, with the link transition observed
    // before any later phase. Unsupported combinations stay with the model.
    if let Some((search, choose)) = text.split_once(", choose ") {
        phase = parse_fields(search, values)?;
        phase.choices = parse_exact(&format!("choose {choose}"))?;
        return Some(phase);
    }
    if let Some(open) = strip_verb(text, "open ").filter(|open| positive(open)) {
        phase.open = Some(open.to_owned());
        return Some(phase);
    }
    if let Some(choices) = parse_exact(text) {
        phase.choices = choices;
        return Some(phase);
    }
    if let Some((start, continuation)) = text.split_once(" and ")
        && (strip_verb(continuation, "open ").is_some()
            || strip_verb(continuation, "verify ").is_some())
    {
        // Only a search can have a trailing instruction in this grammar.
        if strip_verb(start, "replace ").is_some() {
            return None;
        }
        return parse_fields(start, values);
    }
    parse_fields(text, values)
}

fn parse_fields(text: &str, values: &Map<String, Value>) -> Option<Phase> {
    for (separator, verb) in [(" and search ", "search "), (" and replace ", "replace ")] {
        if let Some((first, second)) = text.split_once(separator) {
            let mut phase = parse_fields(first, values)?;
            let second = parse_fields(&format!("{verb}{second}"), values)?;
            phase.fills.extend(second.fills);
            return Some(phase);
        }
    }
    let mut phase = Phase::default();
    if let Some(replace) = strip_verb(text, "replace ")
        && let Some((field, value)) = replace.split_once(" with ")
        && positive(text)
        && !field.is_empty()
        && values
            .values()
            .any(|v| v.as_str() == Some(value) && !value.is_empty())
    {
        phase.fills.push(FillIntent {
            value: value.to_owned(),
            replace_label: Some(field.to_owned()),
        });
        return Some(phase);
    }
    if !positive(text) {
        return None;
    }
    let value = strip_verb(text, "search for ")
        .or_else(|| strip_verb(text, "search from "))
        .or_else(|| strip_verb(text, "find ").and_then(|rest| rest.strip_suffix(" stays")))?;
    if value.is_empty() || !values.values().any(|v| v.as_str() == Some(value)) {
        return None;
    }
    phase.fills.push(FillIntent {
        value: value.to_owned(),
        replace_label: None,
    });
    if strip_verb(text, "find ").is_some() {
        // Derive the visible action label from the supplied-value clause itself.
        phase.search = Some(format!(
            "{}{}",
            text[..5].trim_end(),
            &text[5 + value.len()..]
        ));
    }
    Some(phase)
}

fn parse_exact(text: &str) -> Option<Vec<String>> {
    if !positive(text) {
        return None;
    }
    let rest = strip_verb(text, "choose ")
        .or_else(|| strip_verb(text, "select "))
        .or_else(|| strip_verb(text, "enable "))
        .or_else(|| strip_verb(text, "turn on "))?;
    let choices: Vec<_> = rest.split(" and ").map(str::trim).collect();
    if choices.is_empty() || choices.len() > 4 || choices.iter().any(|choice| choice.is_empty()) {
        return None;
    }
    Some(choices.into_iter().map(str::to_owned).collect())
}

fn parse_time_intent(body: &str) -> Option<TimeIntent> {
    if !positive(body) {
        return None;
    }
    // Consume the complete supported sequence. Skipping an earlier sentence or
    // extracting only its last action could discard a constraint on the slot.
    let mut sentences = body.trim_end_matches('.').split('.').map(str::trim);
    let first = sentences.next()?;
    let (activation, sentence) = if strip_verb(first, "choose the earliest slot after ").is_some() {
        (TimeActivation::Initial, first)
    } else {
        let previous = if let Some(visit) = strip_verb(first, "plan a ") {
            let (subject, period) = visit.split_once(" visit in ")?;
            // A calendar period can introduce an itinerary. Arbitrary trailing
            // text may constrain the time of day and must not be skipped.
            const PERIODS: &[&str] = &[
                "spring",
                "summer",
                "autumn",
                "fall",
                "winter",
                "january",
                "february",
                "march",
                "april",
                "may",
                "june",
                "july",
                "august",
                "september",
                "october",
                "november",
                "december",
            ];
            if !time_name(subject) || !PERIODS.contains(&period.to_ascii_lowercase().as_str()) {
                return None;
            }
            sentences.next()?
        } else {
            first
        };
        let label = predecessor_label(previous)?;
        (TimeActivation::AfterLink { label }, sentences.next()?)
    };
    let rest = strip_verb(sentence, "choose the earliest slot after ")?;
    let (after, checkbox) = rest.split_once(" with ")?;
    let after = if after.eq_ignore_ascii_case("noon") {
        12 * 60
    } else {
        parse_minutes(after)?
    };
    if !time_name(checkbox) {
        return None;
    }
    if let Some(next) = sentences.next()
        && (!independent_itinerary_completion(next) || sentences.next().is_some())
    {
        return None;
    }
    Some(TimeIntent {
        after,
        checkbox: checkbox.to_owned(),
        activation,
    })
}

fn time_name(value: &str) -> bool {
    const MODIFIERS: &[&str] = &[
        "and",
        "then",
        "exclude",
        "excluding",
        "except",
        "avoid",
        "only",
        "skip",
        "after",
        "before",
        "between",
        "from",
        "until",
        "since",
        "past",
        "earlier",
        "later",
        "at",
        "morning",
        "noon",
        "afternoon",
        "evening",
        "night",
        "midnight",
        "am",
        "pm",
    ];
    !value.is_empty()
        && value.trim() == value
        && value
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-'))
        && !value
            .split([' ', '-'])
            .any(|word| MODIFIERS.contains(&word.to_ascii_lowercase().as_str()))
}

fn independent_itinerary_completion(sentence: &str) -> bool {
    let Some(rest) = strip_verb(sentence, "name the route ") else {
        return false;
    };
    let Some((name, rest)) = rest.split_once(", use the ") else {
        return false;
    };
    let Some((template, rest)) = rest.split_once(" template, set owner ") else {
        return false;
    };
    let Some(owner) = rest.strip_suffix(" and save the plan") else {
        return false;
    };
    [name, template, owner].iter().all(|value| time_name(value))
}

fn predecessor_label(previous: &str) -> Option<String> {
    let label = if let Some(label) = strip_verb(previous, "open ") {
        label
    } else {
        let rest = strip_verb(previous, "start with ")?;
        let (start, next) = rest.split_once(", then ")?;
        let source = if let Some((source, enabled)) = start.split_once(", turn on ") {
            if !enabled.split(" and ").all(time_name) {
                return None;
            }
            source
        } else {
            start
        };
        if !time_name(source) {
            return None;
        }
        let linked = strip_verb(next, "follow its linked ")?;
        let (relation, destination) = linked.split_once(" to ")?;
        if !time_name(relation) {
            return None;
        }
        destination.strip_prefix("the ").unwrap_or(destination)
    };
    time_name(label).then(|| label.to_owned())
}

fn link_transition(
    snapshot: &Value,
    action: &Action,
    from: Option<&DocumentIdentity>,
) -> Option<LinkTransition> {
    if action.operation != "click" || !ordinary(snapshot, action) {
        return None;
    }
    let choices = public_choices(snapshot);
    let target = choices
        .iter()
        .find(|choice| choice["id"] == action.target && choice["tag"] == "A")?;
    let label = target["label"].as_str()?;
    if choices
        .iter()
        .filter(|choice| {
            choice["tag"] == "A"
                && choice["label"]
                    .as_str()
                    .is_some_and(|other| other.eq_ignore_ascii_case(label))
        })
        .count()
        != 1
    {
        return None;
    }
    Some(LinkTransition {
        from: from?.clone(),
        href: target["effect"]["href"].as_str()?.to_owned(),
    })
}

fn parse_minutes(label: &str) -> Option<u16> {
    let (hour, minute) = label.split_once(':')?;
    if hour.is_empty() || hour.len() > 2 || minute.len() != 2 {
        return None;
    }
    let hour = hour.parse::<u16>().ok().filter(|hour| *hour < 24)?;
    let minute = minute.parse::<u16>().ok().filter(|minute| *minute < 60)?;
    Some(hour * 60 + minute)
}

fn public_choices(snapshot: &Value) -> &[Value] {
    snapshot["choices"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn choice_names(choice: &Value) -> Vec<&str> {
    let mut names = Vec::new();
    if let Some(label) = choice["label"].as_str() {
        names.push(label);
    }
    names.extend(
        choice["aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    names
}

fn choice_identity(choice: &Value) -> Value {
    // Native owner numbers are local to one snapshot and are deliberately excluded.
    serde_json::json!([
        choice["id"],
        choice["label"],
        choice["tag"],
        choice["inputType"],
        choice["operation"],
        choice["role"],
        choice["editable"],
        choice["aliases"],
        choice["multiple"],
        choice["options"],
    ])
}

fn reserve_choices(
    phase: usize,
    document: Option<&DocumentIdentity>,
    choices: &[Value],
    bound: &[ExactChoice],
) -> Option<ChoiceReservation> {
    let reserved: Option<Vec<_>> = bound
        .iter()
        .map(|expected| {
            let choice = choices
                .iter()
                .find(|choice| choice["id"] == expected.target)?;
            Some(ReservedChoice {
                expected: expected.clone(),
                control: choice.clone(),
            })
        })
        .collect();
    Some(ChoiceReservation {
        phase,
        document: document?.clone(),
        choices: reserved?,
    })
}

fn bind_fill<'a>(
    intent: &FillIntent,
    choices: &'a [Value],
    values: &'a Map<String, Value>,
) -> Option<(&'a str, &'a Value)> {
    let (key, choice) = bind_field(intent, choices, values)?;
    let current = choice["current"].as_str()?;
    let replaces = intent.replace_label.is_some();
    if !current.is_empty() && !replaces || current == intent.value {
        return None;
    }
    Some((key, choice))
}

fn bind_field<'a>(
    intent: &FillIntent,
    choices: &'a [Value],
    values: &'a Map<String, Value>,
) -> Option<(&'a str, &'a Value)> {
    let mut candidates = Vec::new();
    for choice in choices {
        if choice["operation"] != "fill"
            || !matches!(choice["tag"].as_str(), Some("INPUT" | "TEXTAREA"))
            || matches!(
                choice["inputType"].as_str(),
                Some("hidden" | "password" | "file")
            )
            || choice["editable"] == true
            || choice["disabled"] == true
            || choice["readonly"] == true
            || choice["current"].as_str().is_none()
        {
            continue;
        }
        let names = choice_names(choice);
        if intent
            .replace_label
            .as_deref()
            .is_some_and(|name| !names.contains(&name))
        {
            continue;
        }
        let matched: Vec<_> = values
            .iter()
            .filter(|(key, _)| names.contains(&key.as_str()))
            .collect();
        if matched.is_empty()
            || !matched
                .iter()
                .any(|(_, value)| value.as_str() == Some(intent.value.as_str()))
        {
            continue;
        }
        if matched
            .iter()
            .any(|(_, value)| value.as_str() != Some(intent.value.as_str()))
        {
            return None;
        }
        candidates.push((matched[0].0.as_str(), choice));
    }
    if candidates.len() != 1 {
        return None;
    }
    candidates.pop()
}

// Menu restrictions also apply to radio buttons and model-only controls.
// They do not require the stronger binding needed for an automatic edit.
fn requests_choice(control: &Value, action: &Action, wanted: &str) -> bool {
    match action.operation.as_str() {
        "click" if control["tag"] != "A" => choice_names(control)
            .iter()
            .any(|name| name.eq_ignore_ascii_case(wanted)),
        "select" => control["options"].as_array().is_some_and(|options| {
            options.iter().any(|option| {
                option["value"].as_str() == action.value.as_deref() && named(option, wanted)
            })
        }),
        _ => false,
    }
}

// A same-named button may only disclose the actual setting. Only a control
// representing a selection can consume the requested change.
fn is_choice_attempt(control: &Value, action: &Action, wanted: &str) -> bool {
    let selectable = control["tag"] == "SELECT"
        || control["tag"] == "INPUT"
            && matches!(control["inputType"].as_str(), Some("checkbox" | "radio"))
        || matches!(
            control["role"].as_str(),
            Some("checkbox" | "radio" | "switch" | "option" | "tab")
        );
    selectable && requests_choice(control, action, wanted)
}

fn restrict_before_navigation(phases: &[Phase], controls: &[Value], available: &mut Vec<Action>) {
    let Some(boundary) = phases.iter().position(|phase| phase.open.is_some()) else {
        return;
    };
    let (here, later) = phases.split_at(boundary + 1);
    if later.is_empty() {
        return;
    }
    available.retain(|action| {
        let requested = |phase: &Phase| match action.operation.as_str() {
            "fill" => phase.fills.iter().any(|intent| {
                action.value.as_ref() == Some(&intent.value) || action.value.is_none()
            }),
            "click" | "select" => controls.iter().any(|control| {
                control["id"] == action.target
                    && phase
                        .choices
                        .iter()
                        .any(|wanted| requests_choice(control, action, wanted))
            }),
            _ => false,
        };
        !later.iter().any(requested) || here.iter().any(requested)
    });
}

fn bind_choices(phase: &Phase, choices: &[Value]) -> Option<Vec<ExactChoice>> {
    if phase.choices.is_empty() {
        return None;
    }
    let mut bound = Vec::new();
    for wanted in &phase.choices {
        let mut matches = Vec::new();
        for choice in choices {
            if choice["tag"] == "SELECT"
                && choice["operation"] == "select"
                && choice["multiple"] != true
            {
                for option in choice["options"].as_array().into_iter().flatten() {
                    if option["label"]
                        .as_str()
                        .is_some_and(|label| label.eq_ignore_ascii_case(wanted))
                        && option["disabled"] != true
                        && let Some(value) =
                            option["value"].as_str().filter(|value| !value.is_empty())
                    {
                        if choice["options"]
                            .as_array()?
                            .iter()
                            .filter(|option| option["value"] == value)
                            .count()
                            != 1
                        {
                            return None;
                        }
                        matches.push(ExactChoice {
                            target: choice["id"].as_str()?.to_owned(),
                            value: Some(value.to_owned()),
                            current_matches: choice["current"] == value,
                        });
                    }
                }
            } else if choice["label"]
                .as_str()
                .is_some_and(|label| label.eq_ignore_ascii_case(wanted))
                && let Some(checked) = native_checkbox_state(choice)
            {
                matches.push(ExactChoice {
                    target: choice["id"].as_str()?.to_owned(),
                    value: None,
                    current_matches: checked,
                });
            }
        }
        if matches.len() != 1 {
            return None;
        }
        let matched = matches.pop()?;
        if bound
            .iter()
            .any(|previous: &ExactChoice| previous.target == matched.target)
        {
            return None;
        }
        bound.push(matched);
    }
    Some(bound)
}

impl TimeIntent {
    // A model can act on one control before its companion becomes visible.
    // Record the logical choice without using a partial pair to authorize input.
    fn dispatched_slot(&self, target: &Value, action: &Action) -> Option<TimeChoice> {
        match action.operation.as_str() {
            "click"
                if native_checkbox_state(target) == Some(false)
                    && target["label"]
                        .as_str()?
                        .eq_ignore_ascii_case(&self.checkbox) =>
            {
                Some(TimeChoice::Checkbox)
            }
            "select" if target["tag"] == "SELECT" => {
                let value = action.value.as_deref()?;
                let option = target["options"]
                    .as_array()?
                    .iter()
                    .find(|option| option["value"] == value)?;
                let minutes = parse_minutes(option["label"].as_str()?)?;
                (minutes > self.after).then_some(TimeChoice::Slot(minutes))
            }
            _ => None,
        }
    }
}

fn bind_time(intent: &TimeIntent, choices: &[Value]) -> Option<FormActionPrecondition> {
    let checkboxes: Vec<_> = choices
        .iter()
        .filter(|choice| {
            native_checkbox_state(choice).is_some()
                && choice["label"]
                    .as_str()
                    .is_some_and(|label| label.eq_ignore_ascii_case(&intent.checkbox))
                && choice["formOwner"].is_u64()
                && choice["nativeFormId"].is_u64()
        })
        .collect();
    if checkboxes.len() != 1 {
        return None;
    }
    let checkbox = checkboxes[0];
    let selects: Vec<_> = choices
        .iter()
        .filter(|choice| {
            choice["tag"] == "SELECT"
                && choice["operation"] == "select"
                && choice["multiple"] != true
                && choice["formOwner"] == checkbox["formOwner"]
                && choice["nativeFormId"] == checkbox["nativeFormId"]
        })
        .collect();
    let mut candidates = Vec::new();
    let mut time_select_count = 0;
    for select in selects {
        let options = select["options"].as_array()?;
        let mut times = Vec::new();
        let mut invalid = false;
        for option in options {
            let value = option["value"].as_str()?;
            if value.is_empty() || option["disabled"] == true {
                continue;
            }
            let Some(time) = option["label"].as_str().and_then(parse_minutes) else {
                invalid = true;
                break;
            };
            if time > intent.after {
                times.push((time, value));
            }
        }
        if invalid {
            continue;
        }
        time_select_count += 1;
        if time_select_count > 1 {
            return None;
        }
        if times.is_empty() {
            continue;
        }
        times.sort_unstable();
        if times.len() > 1 && times[0].0 == times[1].0 {
            return None;
        }
        candidates.push((select, times[0].1));
    }
    if candidates.len() != 1 {
        return None;
    }
    let (select, value) = candidates[0];
    if select["options"]
        .as_array()?
        .iter()
        .filter(|option| option["value"] == value)
        .count()
        != 1
    {
        return None;
    }
    Some(FormActionPrecondition {
        native_form_id: select["nativeFormId"].as_u64()?,
        select_target: select["id"].as_str()?.to_owned(),
        options: select["options"].clone(),
        expected_value: value.to_owned(),
        checkbox_target: checkbox["id"].as_str()?.to_owned(),
    })
}

pub(super) fn ordinary(snapshot: &Value, action: &Action) -> bool {
    proposal(snapshot, action).is_ok_and(|scope| scope["classification"] == "ordinary")
}

fn contradicts(action: &Action, bound: &[ExactChoice]) -> bool {
    bound.iter().any(|desired| {
        desired.target == action.target
            && match action.operation.as_str() {
                "select" => action.value != desired.value,
                "click" if desired.value.is_none() => desired.current_matches,
                _ => false,
            }
    })
}

fn correction(snapshot: &Value, actions: &[Action], bound: &[ExactChoice]) -> Option<Action> {
    for desired in bound.iter().filter(|desired| !desired.current_matches) {
        if let Some(action) = actions.iter().find(|action| desired.matches_action(action))
            && ordinary(snapshot, action)
        {
            return Some(action.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_runner::actions;
    use serde_json::json;

    fn page(choices: Value) -> Value {
        json!({"url":"https://example.test/task", "text":"Visible task", "choices":choices})
    }

    fn input(id: &str, label: &str, current: &str) -> Value {
        json!({"id":id,"label":label,"tag":"INPUT","inputType":"text",
            "operation":"fill","current":current,"effect":{"destination":[]}})
    }

    fn select(id: &str, label: &str, current: &str, labels: &[&str]) -> Value {
        json!({"id":id,"label":label,"tag":"SELECT","operation":"select",
            "current":current,"formOwner":1,"nativeFormId":1,"effect":{"destination":[]},
            "options":labels.iter().map(|label|json!({"label":label,"value":label,"disabled":false})).collect::<Vec<_>>()})
    }

    fn checkbox(id: &str, label: &str, checked: bool) -> Value {
        json!({"id":id,"label":label,"tag":"INPUT","inputType":"checkbox",
            "operation":"click","current":checked.to_string(),"formOwner":1,"nativeFormId":1,
            "effect":{"destination":[]}})
    }

    fn button(id: &str, label: &str) -> Value {
        json!({"id":id,"label":label,"tag":"BUTTON","inputType":"button",
            "operation":"click","effect":{"destination":null}})
    }

    fn choose(
        preparation: &mut Preparation,
        snapshot: &Value,
        values: &Value,
    ) -> (Option<Action>, Vec<Action>) {
        preparation.observe(snapshot, Some((1, snapshot["url"].as_str().unwrap())));
        let mut menu = actions(snapshot, values, true).unwrap();
        let selected = preparation.select(snapshot, values.as_object().unwrap(), &mut menu);
        (selected, menu)
    }

    fn new(goal: &str, values: &Value) -> Preparation {
        Preparation::new(goal, values.as_object().unwrap())
    }

    #[test]
    fn t15_u01_unique_fill() {
        for alias in [false, true] {
            let values = json!({"Search query":"finite groups"});
            let mut field = input("query", "Search query", "");
            if alias {
                field["label"] = json!("Query");
                field["aliases"] = json!(["Search query"]);
            }
            let snapshot = page(json!([field, button("search", "Search")]));
            let mut prep = new("Search for finite groups and open the result.", &values);
            let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(selected.operation, "fill");
            assert_eq!(selected.target, "query");
            assert_eq!(selected.value.as_deref(), Some("finite groups"));
            assert_eq!(
                proposal(&snapshot, &selected).unwrap()["classification"],
                "ordinary"
            );
        }
        let values = json!({"Name":"Grace"});
        let snapshot = page(json!([
            input("name", "Name", "Ada"),
            input("other", "Other", "")
        ]));
        let selected = choose(
            &mut new("Replace Name with Grace.", &values),
            &snapshot,
            &values,
        )
        .0
        .unwrap();
        assert_eq!(selected.target, "name");
    }

    #[test]
    fn t15_u02_ambiguous_binding() {
        let values = json!({"Query":"rings"});
        for current in ["", "rings"] {
            let snapshot = page(json!([
                input("a", "Query", ""),
                input("b", "Query", current)
            ]));
            assert!(
                choose(&mut new("Search for rings.", &values), &snapshot, &values)
                    .0
                    .is_none()
            );
        }
        let mut field = input("a", "Query", "");
        field["aliases"] = json!(["Other"]);
        let values = json!({"Query":"rings","Other":"fields"});
        assert!(
            choose(
                &mut new("Search for rings.", &values),
                &page(json!([field])),
                &values
            )
            .0
            .is_none()
        );
    }

    #[test]
    fn t15_u03_equal_alias_values() {
        let mut field = input("query", "Query", "");
        field["aliases"] = json!(["q"]);
        let values = json!({"Query":"rings","q":"rings"});
        let snapshot = page(json!([field]));
        let mut prep = new("Search for rings.", &values);
        let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &selected, true);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
    }

    #[test]
    fn t15_u04_ineligible_target() {
        let values = json!({"Query":"rings"});
        for (field, value) in [
            ("tag", json!("DIV")),
            ("editable", json!(true)),
            ("disabled", json!(true)),
            ("readonly", json!(true)),
            ("inputType", json!("hidden")),
            ("inputType", json!("password")),
            ("inputType", json!("file")),
        ] {
            let mut target = input("q", "Query", "");
            target[field] = value;
            assert!(
                choose(
                    &mut new("Search for rings.", &values),
                    &page(json!([target])),
                    &values
                )
                .0
                .is_none()
            );
        }
        assert!(
            choose(
                &mut new("Search for rings.", &values),
                &page(json!([])),
                &values
            )
            .0
            .is_none()
        );
    }

    #[test]
    fn t15_u05_optional_future_negative() {
        let values = json!({"Query":"rings"});
        let snapshot = page(json!([input("q", "Query", ""), button("s", "Search")]));
        for goal in [
            "Inspect the page.",
            "Do not search for rings.",
            "Search for rings or fields.",
            "Search for rings later.",
            "Read the page, then search for rings.",
            "Quote \"Search for rings\".",
            "Leave Query blank.",
        ] {
            assert!(
                choose(&mut new(goal, &values), &snapshot, &values)
                    .0
                    .is_none(),
                "{goal}"
            );
        }
        let snapshot = page(json!([input("q", "Query", "groups")]));
        assert!(
            choose(&mut new("Search for rings.", &values), &snapshot, &values)
                .0
                .is_none()
        );
    }

    #[test]
    fn t15_u06_one_fill_per_snapshot() {
        let values = json!({"Subject":"rings","Origin":"London"});
        let mut snapshot = page(json!([
            input("q", "Subject", ""),
            input("from", "Origin", "")
        ]));
        let mut prep = new("Search for rings and search from London.", &values);
        let first = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(first.target, "q");
        prep.dispatched(&snapshot, &first, true);
        snapshot["choices"][0]["current"] = json!("rings");
        let second = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(second.target, "from");
    }

    #[test]
    fn t15_u07_exact_constraints() {
        let values = json!({"Destination":"Lisbon"});
        let mut snapshot = page(json!([
            input("dest", "Destination", ""),
            select("cat", "Category", "Standard", &["Standard", "Design"]),
            checkbox("cancel", "Free cancellation", false),
            button("search", "Find stays"),
        ]));
        let mut prep = new(
            "Find Lisbon stays, choose Design and Free cancellation, then open Casa Flora.",
            &values,
        );
        let fill = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &fill, true);
        snapshot["choices"][0]["current"] = json!("Lisbon");
        let category = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(category.value.as_deref(), Some("Design"));
        prep.dispatched(&snapshot, &category, true);
        snapshot["choices"][1]["current"] = json!("Design");
        let cancellation = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(cancellation.target, "cancel");
        prep.dispatched(&snapshot, &cancellation, true);
        snapshot["choices"][2]["current"] = json!("true");
        let (selected, menu) = choose(&mut prep, &snapshot, &values);
        let selected = selected.unwrap();
        assert_eq!(selected.target, "search");
        assert_eq!(prep.rule, "explicit_search");
        assert!(
            matches!(prep.precondition(&snapshot, &selected), Some(ActionPrecondition::Controls(controls)) if controls.len() == 4)
        );
        assert!(
            !menu
                .iter()
                .any(|a| a.target == "cat" || a.target == "cancel")
        );
        assert!(menu.iter().any(|a| a.target == "search"));
    }

    #[test]
    fn t15_u08_phase_transition_aba() {
        let values = json!({});
        let mut snapshot = page(json!([select("mode", "Mode", "", &["A", "B"])]));
        let mut prep = new("Select A, then select B, then select A.", &values);
        for wanted in ["A", "B", "A"] {
            let action = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(action.value.as_deref(), Some(wanted));
            prep.dispatched(&snapshot, &action, true);
            snapshot["choices"][0]["current"] = json!(wanted);
        }
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
    }

    #[test]
    fn t15_u08_initial_choice_allows_the_next_phase() {
        let values = json!({});
        let mut snapshot = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        let mut prep = new("Select A, then select B, then select A.", &values);
        for (phase, wanted) in [(1, "B"), (2, "A")] {
            let action = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(action.value.as_deref(), Some(wanted));
            assert_eq!(prep.phase, phase);
            assert!(prep.pending.is_none());
            prep.dispatched(&snapshot, &action, true);
            snapshot["choices"][0]["current"] = json!(wanted);
        }
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
    }

    #[test]
    fn t15_u08_initial_choice_requires_its_first_live_binding() {
        let values = json!({});
        let goal = "Select A, then select B, then select A.";
        let initial = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        for (context, field, value) in [
            (
                Some((2, "https://example.test/task")),
                "label",
                json!("Mode"),
            ),
            (Some((1, "replacement-loader")), "label", json!("Mode")),
            (None, "label", json!("Mode")),
            (
                Some((1, "https://example.test/task")),
                "id",
                json!("other-node"),
            ),
            (
                Some((1, "https://example.test/task")),
                "label",
                json!("Other field"),
            ),
            (
                Some((1, "https://example.test/task")),
                "options",
                json!([
                    {"label":"A","value":"A","disabled":false},
                    {"label":"B","value":"B","disabled":false},
                    {"label":"C","value":"C","disabled":false}
                ]),
            ),
        ] {
            let mut prep = new(goal, &values);
            prep.observe(&initial, Some((1, "https://example.test/task")));
            let mut replaced = initial.clone();
            replaced["choices"][0][field] = value;
            prep.observe(&replaced, context);
            let mut menu = actions(&replaced, &values, true).unwrap();
            assert!(
                prep.select(&replaced, values.as_object().unwrap(), &mut menu)
                    .is_none()
            );
            assert_eq!(prep.phase, 0, "{context:?}/{field}");
        }

        let mut prep = new(goal, &values);
        let empty = page(json!([select("mode", "Mode", "", &["A", "B"])]));
        prep.observe(&empty, Some((1, "https://example.test/task")));
        assert!(choose(&mut prep, &initial, &values).0.is_none());
        assert_eq!(prep.phase, 0);

        let mut ambiguous = initial.clone();
        ambiguous["choices"].as_array_mut().unwrap().push(select(
            "other",
            "Other",
            "A",
            &["A", "B"],
        ));
        let mut prep = new(goal, &values);
        assert!(choose(&mut prep, &ambiguous, &values).0.is_none());
        assert_eq!(prep.phase, 0);
    }

    #[test]
    fn t15_u08_initial_choice_does_not_complete_later_conditions() {
        let values = json!({});
        let initial = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        for goal in ["Select A.", "Select A, then select A, then select B."] {
            let mut prep = new(goal, &values);
            let (selected, menu) = choose(&mut prep, &initial, &values);
            assert!(selected.is_none());
            assert_eq!(prep.phase, 0);
            assert!(!menu.iter().any(|action| action.target == "mode"));
        }

        let goal = "Select A, then select B, then select A.";
        for completed in [false, true] {
            let mut prep = new(goal, &values);
            let action = choose(&mut prep, &initial, &values).0.unwrap();
            prep.dispatched(&initial, &action, completed);
            let mut next = initial.clone();
            next["choices"][0]["current"] = json!("B");
            if completed {
                prep.observe(&next, Some((1, "replacement-loader")));
            } else {
                prep.observe(&next, Some((1, "https://example.test/task")));
            }
            let mut menu = actions(&next, &values, true).unwrap();
            assert!(
                prep.select(&next, values.as_object().unwrap(), &mut menu)
                    .is_none()
            );
            assert_eq!(prep.phase, 1);
        }
    }

    #[test]
    fn db1_missing_navigation_target_never_prepares_an_edit() {
        let values = json!({"Name":"Grace", "Query":"rings"});
        let snapshot = page(json!([
            input("name", "Name", "Alice"),
            input("query", "Query", ""),
            checkbox("email", "Email", false),
        ]));
        for goal in [
            "Open Bob and replace Name with Grace.",
            "Open Bob, choose Email.",
            "Open Bob and search for rings.",
            "Open Bob then replace Name with Grace.",
        ] {
            let mut prep = new(goal, &values);
            let (selected, menu) = choose(&mut prep, &snapshot, &values);
            assert!(selected.is_none(), "{goal}");
            let blocked = if goal.contains("Email") {
                "email"
            } else if goal.contains("rings") {
                "query"
            } else {
                "name"
            };
            assert!(
                !menu.iter().any(|action| action.target == blocked),
                "{goal}"
            );
        }
    }

    #[test]
    fn db1_navigation_guards_later_phases_and_model_only_controls() {
        let mut radio = checkbox("email", "Email", false);
        radio["inputType"] = json!("radio");
        let snapshot = page(json!([
            radio, input("name", "Name", ""), checkbox("alerts", "Alerts", true),
            {"id":"bob","tag":"A","label":"Bob","operation":"click",
             "effect":{"href":"https://example.test/bob","destination":null}}
        ]));
        for (goal, values, blocked) in [
            ("Open Bob, choose Email.", json!({}), "email"),
            (
                "Open Bob then select Weekly then replace Name with Grace.",
                json!({"Name":"Grace"}),
                "name",
            ),
            (
                "Enable Alerts then open Bob then replace Name with Grace.",
                json!({"Name":"Grace"}),
                "name",
            ),
            (
                "Open Bob and replace Name with Grace.",
                json!({"Alias":"Grace"}),
                "name",
            ),
        ] {
            let (selected, menu) = choose(&mut new(goal, &values), &snapshot, &values);
            assert!(selected.is_none(), "{goal}");
            assert!(menu.iter().any(|action| action.target == "bob"));
            assert!(
                !menu.iter().any(|action| action.target == blocked),
                "{goal}"
            );
        }
    }

    #[test]
    fn db2_opening_settings_does_not_consume_the_same_named_checkbox() {
        let values = json!({});
        let mut prep = new("Enable Alerts.", &values);
        let initial = page(json!([button("show", "Alerts")]));
        let (selected, menu) = choose(&mut prep, &initial, &values);
        assert!(selected.is_none());
        let show = menu.iter().find(|action| action.target == "show").unwrap();
        prep.dispatched(&initial, show, true);
        let expanded = page(json!([
            button("show", "Alerts"),
            checkbox("setting", "Alerts", false)
        ]));
        let check = choose(&mut prep, &expanded, &values).0.unwrap();
        assert_eq!(check.target, "setting");
        prep.dispatched(&expanded, &check, true);
        let (next, menu) = choose(&mut prep, &expanded, &values);
        assert!(next.is_none());
        assert!(!menu.iter().any(|action| action.target == "setting"));
        assert!(menu.iter().any(|action| action.target == "show"));
    }

    #[test]
    fn db2_consuming_a_choice_does_not_hide_a_same_named_link() {
        let values = json!({});
        let mut prep = new("Choose Alerts then open Alerts.", &values);
        let mut snapshot = page(json!([
            checkbox("setting", "Alerts", false),
            {"id":"link","tag":"A","label":"Alerts","operation":"click",
             "effect":{"href":"https://example.test/alerts","destination":null}}
        ]));
        let first = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &first, true);
        snapshot["choices"][0]["current"] = json!("true");
        let (_, menu) = choose(&mut prep, &snapshot, &values);
        assert!(menu.iter().any(|action| action.target == "link"));
    }

    #[test]
    fn db2_attempted_choice_stays_hidden_if_another_control_disappears() {
        let values = json!({});
        let mut prep = new("Select Weekly and Email.", &values);
        let delivery = select("delivery", "Delivery", "Daily", &["Daily", "Weekly"]);
        let initial = page(json!([delivery, checkbox("email", "Email", false)]));
        let first = choose(&mut prep, &initial, &values).0.unwrap();
        assert_eq!(first.target, "delivery");
        prep.dispatched(&initial, &first, true);
        let partial = page(json!([delivery]));
        let (selected, menu) = choose(&mut prep, &partial, &values);
        assert!(selected.is_none());
        assert!(!menu.iter().any(|action| action.target == "delivery"));
    }

    #[test]
    fn db2_model_choice_before_the_other_control_appears_is_not_repeated() {
        let values = json!({});
        let alerts = checkbox("alerts", "Alerts", false);
        let email = checkbox("email", "Email", false);
        for completed in [false, true] {
            let mut prep = new("Enable Alerts and Email.", &values);
            let initial = page(json!([alerts]));
            let (selected, menu) = choose(&mut prep, &initial, &values);
            assert!(selected.is_none());
            let first = menu
                .iter()
                .find(|action| action.target == "alerts")
                .unwrap();
            prep.dispatched(&initial, first, completed);
            let changed = page(json!([alerts, email]));
            let (next, menu) = choose(&mut prep, &changed, &values);
            assert_eq!(next.unwrap().target, "email");
            assert!(!menu.iter().any(|action| action.target == "alerts"));
        }
    }

    #[test]
    fn db2_late_confirmation_allows_only_the_next_explicit_phase() {
        let values = json!({});
        let goal = "Select A, then select B, then select A.";
        let initial = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        let confirmed = page(json!([select("mode", "Mode", "B", &["A", "B"])]));
        for changed_binding in [false, true] {
            let mut prep = new(goal, &values);
            let first = choose(&mut prep, &initial, &values).0.unwrap();
            assert_eq!(first.value.as_deref(), Some("B"));
            prep.dispatched(&initial, &first, true);
            let (selected, menu) = choose(&mut prep, &initial, &values);
            assert!(selected.is_none());
            assert!(!menu.iter().any(|action| action.target == "mode"));
            let wait = menu
                .iter()
                .find(|action| action.operation == "wait")
                .unwrap();
            prep.dispatched(&initial, wait, true);
            if changed_binding {
                let replacement = page(json!([select("other", "Mode", "B", &["A", "B"])]));
                assert!(choose(&mut prep, &replacement, &values).0.is_none());
                assert!(choose(&mut prep, &confirmed, &values).0.is_none());
                assert_eq!(prep.phase, 1);
            } else {
                let next = choose(&mut prep, &confirmed, &values).0.unwrap();
                assert_eq!(prep.phase, 2);
                assert_eq!(next.value.as_deref(), Some("A"));
                prep.dispatched(&confirmed, &next, true);
                assert!(choose(&mut prep, &initial, &values).0.is_none());
            }
        }
    }

    #[test]
    fn db2_delayed_confirmation_does_not_reopen_the_choice() {
        let values = json!({});
        let mut prep = new("Enable Alerts.", &values);
        let pending = page(json!([checkbox("setting", "Alerts", false)]));
        let confirmed = page(json!([checkbox("setting", "Alerts", true)]));
        let first = choose(&mut prep, &pending, &values).0.unwrap();
        prep.dispatched(&pending, &first, true);
        for snapshot in [&pending, &confirmed, &pending] {
            let (next, menu) = choose(&mut prep, snapshot, &values);
            assert!(next.is_none());
            assert!(!menu.iter().any(|action| action.target == "setting"));
        }
    }

    #[test]
    fn db2_same_time_with_a_new_option_value_is_not_a_new_request() {
        let values = json!({});
        let mut prep = new(TIME_GOAL, &values);
        let mut snapshot = time_page(&["12:30", "13:00"]);
        snapshot["choices"][1]["current"] = json!("true");
        let first = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &first, true);
        snapshot["choices"][0]["options"][0]["value"] = json!("new-id");
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
    }

    #[test]
    fn db2_choice_consumption_survives_replaced_controls() {
        let values = json!({});
        let mut prep = new("Enable Alerts.", &values);
        let before = page(json!([checkbox("original", "Alerts", false)]));
        let selected = choose(&mut prep, &before, &values).0.unwrap();
        prep.dispatched(&before, &selected, true);
        let replacement = page(json!([checkbox("replacement", "Alerts", false)]));
        assert!(choose(&mut prep, &replacement, &values).0.is_none());
    }

    fn assert_choice_rollback_is_not_repeated(choice: Value, goal: &str, completed: bool) {
        let values = json!({});
        let snapshot = page(json!([choice, input("note", "Note", "")]));
        let mut prep = new(goal, &values);
        let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(selected.target, "setting");
        prep.dispatched(&snapshot, &selected, completed);

        // A handler may send a request and then restore the previous state.
        // An uncertain acknowledgement likewise does not prove that no input occurred.
        for observation in 0..2 {
            let (selected, menu) = choose(&mut prep, &snapshot, &values);
            assert!(
                selected.is_none(),
                "repeated automatic correction after dispatch: completed={completed}, observation={observation}"
            );
            assert!(menu.iter().any(|action| action.target == "note"));
        }
    }

    #[test]
    fn db2_acknowledged_checkbox_rollback_is_not_repeated() {
        assert_choice_rollback_is_not_repeated(
            checkbox("setting", "Alerts", false),
            "Enable Alerts.",
            true,
        );
    }

    #[test]
    fn db2_uncertain_checkbox_rollback_is_not_repeated() {
        assert_choice_rollback_is_not_repeated(
            checkbox("setting", "Alerts", false),
            "Enable Alerts.",
            false,
        );
    }

    #[test]
    fn db2_acknowledged_select_rollback_is_not_repeated() {
        assert_choice_rollback_is_not_repeated(
            select("setting", "Delivery", "Daily", &["Daily", "Weekly"]),
            "Select Weekly.",
            true,
        );
    }

    #[test]
    fn db2_uncertain_select_rollback_is_not_repeated() {
        assert_choice_rollback_is_not_repeated(
            select("setting", "Delivery", "Daily", &["Daily", "Weekly"]),
            "Select Weekly.",
            false,
        );
    }

    #[test]
    fn db2_dispatched_choice_does_not_consume_other_requested_choices() {
        let values = json!({});
        for completed in [false, true] {
            let snapshot = page(json!([
                checkbox("alerts", "Alerts", false),
                checkbox("email", "Email", false)
            ]));
            let mut prep = new("Enable Alerts and Email.", &values);
            let first = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(first.target, "alerts");
            prep.dispatched(&snapshot, &first, completed);
            let next = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(next.target, "email", "completed={completed}");
            prep.dispatched(&snapshot, &next, completed);
            assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        }
    }

    #[test]
    fn db2_time_attempts_are_local_to_their_native_form() {
        let values = json!({});
        let mut prep = new(TIME_GOAL, &values);
        let mut other = select("other", "Other time", "", &["12:30"]);
        other["nativeFormId"] = json!(2);
        let partial = page(json!([other]));
        let (_, menu) = choose(&mut prep, &partial, &values);
        let first = menu.iter().find(|action| action.target == "other").unwrap();
        prep.dispatched(&partial, first, true);
        let full = time_page(&["12:30"]);
        let selected = choose(&mut prep, &full, &values).0.unwrap();
        assert_eq!(selected.target, "time");
    }

    #[test]
    fn db2_time_attempt_stays_hidden_when_companion_disappears() {
        let values = json!({});
        let mut prep = new(TIME_GOAL, &values);
        let full = time_page(&["12:30", "13:00"]);
        let selected = choose(&mut prep, &full, &values).0.unwrap();
        prep.dispatched(&full, &selected, true);
        let partial = page(json!([full["choices"][0]]));
        let (next, menu) = choose(&mut prep, &partial, &values);
        assert!(next.is_none());
        assert!(
            !menu
                .iter()
                .any(|action| action.value.as_deref() == Some("12:30"))
        );
        assert!(
            menu.iter()
                .any(|action| action.value.as_deref() == Some("13:00"))
        );
    }

    #[test]
    fn db2_time_choice_before_the_pair_is_visible_is_not_repeated() {
        let values = json!({});
        for (index, target) in [(0, "time"), (1, "access")] {
            let mut prep = new(TIME_GOAL, &values);
            let mut full = time_page(&["12:30"]);
            let partial = page(json!([full["choices"][index]]));
            let (selected, menu) = choose(&mut prep, &partial, &values);
            assert!(selected.is_none());
            let first = menu.iter().find(|action| action.target == target).unwrap();
            prep.dispatched(&partial, first, true);
            let (_, menu) = choose(&mut prep, &partial, &values);
            assert!(!menu.iter().any(|action| action.target == target));
            if index == 0 {
                full["choices"][1]["current"] = json!("true");
            } else {
                full["choices"][0]["current"] = json!("12:30");
            }
            let (next, menu) = choose(&mut prep, &full, &values);
            assert!(next.is_none(), "repeated {target} after pair appeared");
            assert!(!menu.iter().any(|action| action.target == target));
        }
    }

    #[test]
    fn db2_earliest_time_select_rollback_is_not_repeated() {
        let values = json!({});
        for completed in [false, true] {
            let mut snapshot = time_page(&["12:00", "12:30", "13:00"]);
            snapshot["choices"][1]["current"] = json!("true");
            let mut prep = new(TIME_GOAL, &values);
            let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(selected.target, "time");
            assert_eq!(selected.value.as_deref(), Some("12:30"));
            prep.dispatched(&snapshot, &selected, completed);
            assert!(
                choose(&mut prep, &snapshot, &values).0.is_none(),
                "time selection repeated after dispatch: completed={completed}"
            );
        }
    }

    #[test]
    fn db2_earliest_time_checkbox_rollback_is_not_repeated() {
        let values = json!({});
        for completed in [false, true] {
            let mut snapshot = time_page(&["12:00", "12:30", "13:00"]);
            snapshot["choices"][0]["current"] = json!("12:30");
            let mut prep = new(TIME_GOAL, &values);
            let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(selected.target, "access");
            prep.dispatched(&snapshot, &selected, completed);
            assert!(
                choose(&mut prep, &snapshot, &values).0.is_none(),
                "time checkbox repeated after dispatch: completed={completed}"
            );
        }
    }

    #[test]
    fn t15_u09_unproven_current() {
        let values = json!({});
        let snapshot = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        let (selected, menu) = choose(
            &mut new("Inspect the choices.", &values),
            &snapshot,
            &values,
        );
        assert!(selected.is_none());
        assert!(
            menu.iter()
                .any(|a| a.target == "mode" && a.value.as_deref() == Some("B"))
        );
        let mut noop = new("Open Products", &values);
        let (selected, menu) = choose(&mut noop, &snapshot, &values);
        assert!(selected.is_none());
        noop.dispatched(&snapshot, &menu[0], true);
        assert!(noop.pending.is_none());
        assert!(noop.document.is_none());
    }

    fn time_page(labels: &[&str]) -> Value {
        page(json!([
            select("time","Entry slot","",labels),checkbox("access","Step-free access",false),
            {"id":"save","label":"Save","tag":"BUTTON","inputType":"submit","operation":"click",
             "formOwner":1,"effect":{"destination":["https://example.test/task","post",""]}}
        ]))
    }

    const TIME_GOAL: &str = "Choose the earliest slot after noon with Step-free access.";

    #[test]
    fn time_unsupported_prefixes_preserve_the_full_menu_after_link() {
        let values = json!({});
        let museum = "Plan a Bristol museum visit in Spring. Start with Tidal Maps, turn on English captions and Audio guide, then follow its linked wing to the Fresco Study. Choose the earliest slot after noon with Step-free access. Name the route Harbour Walk, use the Two stops template, set owner Mira Lane and save the plan.";
        let mut goals = vec![
            format!("Exclude 12:30. Open Hall. {TIME_GOAL}"),
            format!("Exclude 12:30, then open Hall. {TIME_GOAL}"),
            format!("Inspect the page. Open Hall. {TIME_GOAL}"),
            format!("Open Side Hall. Open Hall. {TIME_GOAL}"),
            format!(
                "Start with a map, exclude 12:30, then follow its linked wing to the Hall. {TIME_GOAL}"
            ),
            format!(
                "Start with a map, then exclude 12:30, then follow its linked wing to the Hall. {TIME_GOAL}"
            ),
            format!("Plan a gallery visit in Spring. Exclude 12:30. Open Hall. {TIME_GOAL}"),
            format!("Plan a gallery visit in June after 2pm. Open Hall. {TIME_GOAL}"),
            format!("Plan a gallery visit in the afternoon. Open Hall. {TIME_GOAL}"),
            format!("Plan a morning museum visit in June. Open Hall. {TIME_GOAL}"),
            format!(
                "Start with a map after 2pm, then follow its linked wing to the Hall. {TIME_GOAL}"
            ),
            format!("Exclude 12:30. {TIME_GOAL}"),
            format!("Exclude 12:30. {museum}"),
        ];
        goals.push(format!("Inspect the page. {museum}"));
        let snapshot = time_page(&["12:00", "12:30", "13:00"]);
        let menu_keys = |menu: &[Action]| {
            menu.iter()
                .map(|action| {
                    (
                        action.operation.clone(),
                        action.target.clone(),
                        action.value.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let original = menu_keys(&actions(&snapshot, &values, true).unwrap());
        let mut failures = Vec::new();
        for goal in goals {
            let label = if goal.contains("Fresco Study") {
                "Fresco Study"
            } else {
                "Hall"
            };
            let mut prior = page(json!([{
                "id":"next","label":label,"tag":"A","operation":"click",
                "effect":{"href":"https://example.test/task","destination":null}
            }]));
            prior["url"] = json!("https://example.test/prior");
            let mut prep = new(&goal, &values);
            let (_, menu) = choose(&mut prep, &prior, &values);
            let link = menu.iter().find(|action| action.target == "next").unwrap();
            prep.dispatched(&prior, link, true);
            let (selected, menu) = choose(&mut prep, &snapshot, &values);
            let narrowed = menu_keys(&menu) != original;
            if selected.is_some() || narrowed || prep.governed || parse_time_intent(&goal).is_some()
            {
                failures.push(goal);
            }
        }
        assert!(
            failures.is_empty(),
            "unsupported prefixes activated/narrowed: {failures:?}"
        );
    }

    #[test]
    fn time_supported_prefixes_consume_the_whole_goal_without_fixture_names() {
        for (prefix, expected) in [
            ("", None),
            ("Open Hall. ", Some("Hall")),
            ("Plan a gallery visit in June. Open Hall. ", Some("Hall")),
            (
                "Start with City Map, then follow its linked passage to the Gallery. ",
                Some("Gallery"),
            ),
            (
                "Start with First Stop, turn on Captions and Audio guide, then follow its linked corridor to Second Stop. ",
                Some("Second Stop"),
            ),
            (
                "Plan a harbour gallery visit in Autumn. Start with City Map, then follow its linked passage to the Gallery. ",
                Some("Gallery"),
            ),
        ] {
            let intent = parse_time_intent(&format!("{prefix}{TIME_GOAL}")).unwrap();
            match (intent.activation, expected) {
                (TimeActivation::Initial, None) => {}
                (TimeActivation::AfterLink { label }, Some(expected)) => {
                    assert_eq!(label, expected)
                }
                _ => panic!("unexpected activation for {prefix}"),
            }
        }
    }

    #[test]
    fn exact_choice_rejects_shared_native_values_including_disabled_options() {
        let values = json!({});
        for disabled in [false, true] {
            for current in ["", "shared"] {
                let mut snapshot = page(json!([select(
                    "category",
                    "Category",
                    current,
                    &["Standard", "Design"]
                )]));
                for option in snapshot["choices"][0]["options"].as_array_mut().unwrap() {
                    option["value"] = json!("shared");
                }
                snapshot["choices"][0]["options"][0]["disabled"] = json!(disabled);
                let mut prep = new("Choose Design.", &values);
                assert!(bind_choices(&prep.phases[0], public_choices(&snapshot)).is_none());
                assert!(choose(&mut prep, &snapshot, &values).0.is_none());
                assert!(!prep.governed);
            }

            let values = json!({"Destination":"Valencia"});
            let mut snapshot = ready_find_page();
            for option in snapshot["choices"][1]["options"].as_array_mut().unwrap() {
                option["value"] = json!("shared");
            }
            snapshot["choices"][1]["options"][0]["disabled"] = json!(disabled);
            snapshot["choices"][1]["current"] = json!("shared");
            let mut prep = new(FIND_GOAL, &values);
            assert!(
                ready_search_controls(
                    &prep.phases[0],
                    public_choices(&snapshot),
                    values.as_object().unwrap()
                )
                .is_none()
            );
            assert!(choose(&mut prep, &snapshot, &values).0.is_none());
            assert_ne!(prep.rule, "explicit_search");

            let mut snapshot = ordering_page("shared");
            for option in snapshot["choices"][0]["options"].as_array_mut().unwrap() {
                option["value"] = json!("shared");
            }
            snapshot["choices"][0]["options"][0]["disabled"] = json!(disabled);
            let mut prep = new(ORDERING_GOAL, &json!({}));
            let (selected, menu) = choose(&mut prep, &snapshot, &json!({}));
            assert!(selected.is_none());
            assert!(prep.ready_ordered_submit(&snapshot, &menu).is_none());
        }
    }

    #[test]
    fn time_choice_rejects_shared_native_values_including_disabled_options() {
        let values = json!({});
        for disabled in [false, true] {
            for current in ["", "shared"] {
                let mut snapshot = time_page(&["11:30", "12:30", "13:00"]);
                for index in [0, 1] {
                    snapshot["choices"][0]["options"][index]["value"] = json!("shared");
                }
                snapshot["choices"][0]["options"][0]["disabled"] = json!(disabled);
                snapshot["choices"][0]["current"] = json!(current);
                let mut prep = new(TIME_GOAL, &values);
                assert!(
                    bind_time(prep.time.as_ref().unwrap(), public_choices(&snapshot)).is_none()
                );
                let original_len = actions(&snapshot, &values, true).unwrap().len();
                let (selected, menu) = choose(&mut prep, &snapshot, &values);
                assert!(selected.is_none());
                assert!(!prep.governed);
                assert_eq!(menu.len(), original_len);
            }
        }
    }

    #[test]
    fn unsupported_visit_period_does_not_override_the_slot_constraint() {
        let values = json!({});
        let snapshot = time_page(&["12:30", "14:30"]);
        let goal = format!("Plan a museum visit in June after 2pm. {TIME_GOAL}");
        let mut prep = new(&goal, &values);
        let (selected, menu) = choose(&mut prep, &snapshot, &values);
        assert!(selected.is_none() && !prep.governed);
        for value in ["12:30", "14:30"] {
            assert!(menu.iter().any(|a| a.value.as_deref() == Some(value)));
        }
    }

    #[test]
    fn time_constraints_outside_the_supported_clause_preserve_the_model_menu() {
        let values = json!({});
        let snapshot = time_page(&["12:00", "12:30", "13:00"]);
        let menu_keys = |menu: &[Action]| {
            menu.iter()
                .map(|action| {
                    (
                        action.operation.clone(),
                        action.target.clone(),
                        action.value.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let original = menu_keys(&actions(&snapshot, &values, true).unwrap());
        for extra in [
            "Do not choose 12:30.",
            "Never select 12:30.",
            "Exclude 12:30.",
            "Only use slots after 13:00.",
            "Choose 13:00 instead.",
            "Use the afternoon session.",
        ] {
            let goal = format!("{TIME_GOAL} {extra}");
            assert!(parse_time_intent(&goal).is_none(), "{goal}");
            let mut prep = new(&goal, &values);
            let (selected, menu) = choose(&mut prep, &snapshot, &values);
            assert!(selected.is_none(), "{goal}");
            assert!(!prep.governed, "{goal}");
            assert_eq!(menu_keys(&menu), original, "{goal}");
        }
    }

    #[test]
    fn time_rule_preserves_the_supported_multistep_itinerary() {
        let values = json!({});
        let goal = "Plan a Bristol museum visit in Spring. Start with Tidal Maps, turn on English captions and Audio guide, then follow its linked wing to the Fresco Study. Choose the earliest slot after noon with Step-free access. Name the route Harbour Walk, use the Two stops template, set owner Mira Lane and save the plan.";
        let mut prep = new(goal, &values);
        assert!(matches!(prep.time.as_ref().unwrap().activation,
            TimeActivation::AfterLink { ref label } if label == "Fresco Study"));
        let mut prior = page(json!([{
            "id":"wing","label":"Fresco Study","tag":"A","operation":"click",
            "effect":{"href":"https://example.test/task","destination":null}
        }]));
        prior["url"] = json!("https://example.test/map");
        let (_, menu) = choose(&mut prep, &prior, &values);
        prep.dispatched(&prior, &menu[0], true);
        let snapshot = time_page(&["12:30", "13:00"]);
        let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(prep.rule, "earliest_time");
        assert_eq!(selected.value.as_deref(), Some("12:30"));
        for extra in ["Do not choose 12:30.", "Exclude 12:30."] {
            assert!(parse_time_intent(&format!("{goal} {extra}")).is_none());
        }
        assert!(
            parse_time_intent(&goal.replace(
                "Mira Lane and save the plan",
                "Mira Lane and choose the afternoon session and save the plan"
            ))
            .is_none()
        );
    }

    #[test]
    fn time_rule_stops_on_url_change_with_the_same_world_and_loader() {
        let values = json!({});
        let mut snapshot = time_page(&["12:30", "13:00"]);
        let mut prep = new(TIME_GOAL, &values);
        let first = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &first, true);
        let loader = snapshot["url"].as_str().unwrap().to_owned();
        snapshot["url"] = json!(format!("{loader}#changed"));
        prep.observe(&snapshot, Some((1, &loader)));
        let mut menu = actions(&snapshot, &values, true).unwrap();
        assert!(
            prep.select(&snapshot, values.as_object().unwrap(), &mut menu)
                .is_none()
        );
        assert!(prep.time_consumed);
    }

    #[test]
    fn time_rule_stops_after_replacing_either_control_or_its_native_form() {
        let values = json!({});
        let initial = time_page(&["12:30", "13:00"]);
        for replacement in 0..5 {
            let mut prep = new(TIME_GOAL, &values);
            let first = choose(&mut prep, &initial, &values).0.unwrap();
            prep.dispatched(&initial, &first, true);
            let mut changed = time_page(&["13:15", "14:00"]);
            match replacement {
                0 => changed["choices"][0]["id"] = json!("new-time"),
                1 => changed["choices"][1]["id"] = json!("new-access"),
                2 => {
                    for choice in changed["choices"].as_array_mut().unwrap() {
                        choice["nativeFormId"] = json!(2);
                    }
                }
                3 => changed["choices"][0]["nativeFormId"] = json!(2),
                _ => changed["choices"][1]["nativeFormId"] = Value::Null,
            }
            let original_menu = actions(&changed, &values, true).unwrap().len();
            let (selected, menu) = choose(&mut prep, &changed, &values);
            assert!(selected.is_none(), "replacement {replacement}");
            assert_eq!(menu.len(), original_menu);
            assert!(prep.time_consumed);
            assert!(!prep.time_active);
            assert!(prep.time_condition.is_none());
            assert!(choose(&mut prep, &initial, &values).0.is_none());
        }
    }

    #[test]
    fn time_rule_allows_state_and_options_updates_on_the_original_native_pair() {
        let values = json!({});
        let mut prep = new(TIME_GOAL, &values);
        let initial = time_page(&["12:30", "13:00"]);
        let first = choose(&mut prep, &initial, &values).0.unwrap();
        prep.dispatched(&initial, &first, true);
        let mut changed = time_page(&["13:15", "14:00"]);
        for choice in changed["choices"].as_array_mut().unwrap() {
            choice["formOwner"] = json!(9);
        }
        let selected = choose(&mut prep, &changed, &values).0.unwrap();
        assert_eq!(selected.value.as_deref(), Some("13:15"));
        prep.dispatched(&changed, &selected, true);
        changed["choices"][0]["current"] = json!("13:15");
        let checkbox = choose(&mut prep, &changed, &values).0.unwrap();
        assert_eq!(checkbox.target, "access");
        assert!(matches!(prep.precondition(&changed, &checkbox),
            Some(ActionPrecondition::Controls(controls))
            if controls == changed["choices"].as_array().unwrap()[..2]));
        prep.dispatched(&changed, &checkbox, true);
        changed["choices"][1]["current"] = json!("true");
        assert!(choose(&mut prep, &changed, &values).0.is_none());
        assert!(prep.time_active);
        assert!(!prep.time_consumed);
    }

    #[test]
    fn exact_choice_dispatch_retains_reserved_option_labels_and_all_controls() {
        let values = json!({});
        let mut snapshot = page(json!([
            select("delivery", "Delivery", "Economy", &["Economy", "Express"]),
            checkbox("access", "Step-free access", false)
        ]));
        snapshot["choices"][0]["options"][1]["value"] = json!("fast");
        let mut prep = new("Choose Express and Step-free access.", &values);
        let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(selected.value.as_deref(), Some("fast"));
        assert_eq!(prep.rule, "exact_choice");
        assert_eq!(
            proposal(&snapshot, &selected).unwrap()["classification"],
            "ordinary"
        );
        let ActionPrecondition::Controls(controls) =
            prep.precondition(&snapshot, &selected).unwrap()
        else {
            panic!("exact choice must carry a live Controls precondition");
        };
        assert_eq!(controls, snapshot["choices"].as_array().unwrap().clone());
        let mut renamed = snapshot.clone();
        renamed["choices"][0]["options"][1]["label"] = json!("Overnight");
        assert!(!controls_match(&controls, public_choices(&renamed)));
        let ActionPrecondition::Controls(still_reserved) =
            prep.precondition(&renamed, &selected).unwrap()
        else {
            panic!("must preserve the reservation rather than rebind changed labels");
        };
        assert_eq!(still_reserved, controls);
        prep.dispatched(&snapshot, &selected, true);
        snapshot["choices"][0]["current"] = json!("fast");
        let checkbox = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(checkbox.target, "access");
        assert!(matches!(prep.precondition(&snapshot, &checkbox),
            Some(ActionPrecondition::Controls(controls)) if controls.len() == 2));
    }

    #[test]
    fn t15_u10_strict_noon() {
        let values = json!({});
        let snapshot = time_page(&["11:45", "12:00", "12:30", "13:00"]);
        let action = choose(&mut new(TIME_GOAL, &values), &snapshot, &values)
            .0
            .unwrap();
        assert_eq!(action.value.as_deref(), Some("12:30"));
    }

    #[test]
    fn t15_u11_changed_minimum() {
        let values = json!({});
        let mut snapshot = time_page(&["14:00", "13:15", "11:00"]);
        snapshot["choices"][0]["options"][1]["value"] = json!("slot-two");
        let action = choose(&mut new(TIME_GOAL, &values), &snapshot, &values)
            .0
            .unwrap();
        assert_eq!(action.value.as_deref(), Some("slot-two"));
        let action = choose(
            &mut new(
                "Choose the earliest slot after 13:15 with Step-free access.",
                &values,
            ),
            &snapshot,
            &values,
        )
        .0
        .unwrap();
        assert_eq!(action.value.as_deref(), Some("14:00"));
    }

    #[test]
    fn t15_u12_time_fallbacks() {
        let values = json!({});
        for labels in [
            vec!["11:45", "12:00"],
            vec!["12:30", "12:30"],
            vec!["12:30 PM", "13:00"],
            vec!["2026-01-01 12:30"],
        ] {
            assert!(
                choose(&mut new(TIME_GOAL, &values), &time_page(&labels), &values)
                    .0
                    .is_none(),
                "{labels:?}"
            );
        }
        let mut snapshot = time_page(&["12:30", "13:00"]);
        snapshot["choices"][0]["options"][0]["disabled"] = json!(true);
        assert_eq!(
            choose(&mut new(TIME_GOAL, &values), &snapshot, &values)
                .0
                .unwrap()
                .value
                .as_deref(),
            Some("13:00")
        );
        snapshot["choices"].as_array_mut().unwrap().push(select(
            "other",
            "Other time",
            "",
            &["12:30"],
        ));
        assert!(
            choose(&mut new(TIME_GOAL, &values), &snapshot, &values)
                .0
                .is_none()
        );
        snapshot["choices"].as_array_mut().unwrap().pop();
        snapshot["choices"][1]["formOwner"] = json!(2);
        assert!(
            choose(&mut new(TIME_GOAL, &values), &snapshot, &values)
                .0
                .is_none()
        );
    }

    #[test]
    fn t15_u14_untrusted_intent() {
        let values = json!({"Query":"rings"});
        let snapshot = page(json!([input("q", "Query", "")]));
        for goal in [
            "Read the page.\n\nProvided field values: {\"Query\":\"Search for rings\"}",
            "Search for rings.\n\nProvided field values: {\"Query\":\"rings\"} and replace Query",
            "Search for rings.\n\nProvided field values: {\"Query\":\"different\"}",
            "\"Search for rings\"",
            "Search for rings if the page asks.",
        ] {
            assert!(
                choose(&mut new(goal, &values), &snapshot, &values)
                    .0
                    .is_none(),
                "{goal}"
            );
        }
        let goal = "Search for rings.\n\nProvided field values: {\"Query\":\"rings\"}";
        assert!(
            choose(&mut new(goal, &values), &snapshot, &values)
                .0
                .is_some()
        );
        let mut snapshot = time_page(&["12:30", "13:00"]);
        snapshot["text"] = json!(TIME_GOAL);
        assert!(
            choose(
                &mut new("Read the page.", &json!({})),
                &snapshot,
                &json!({})
            )
            .0
            .is_none()
        );
    }

    #[test]
    fn t15_u15_consumed_preparation() {
        let values = json!({"Query":"Zurich"});
        let mut snapshot = page(json!([input("q", "Query", "")]));
        let mut prep = new("Search for Zurich.", &values);
        let action = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &action, true);
        snapshot["choices"][0]["id"] = json!("replacement");
        snapshot["choices"][0]["current"] = json!("Zurich Airport (ZRH)");
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        snapshot["choices"][0]["current"] = json!("");
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        let empty = page(json!([]));
        assert!(choose(&mut prep, &empty, &values).0.is_none());
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
    }

    #[test]
    fn t15_u16_phase_evidence() {
        let values = json!({"From":"London"});
        let mut prep = new(
            "Reject all optional cookies, then search from London.",
            &values,
        );
        let mut snapshot = page(json!([
            input("from", "From", ""),
            button("reject", "Reject all")
        ]));
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        let action = actions(&snapshot, &values, true)
            .unwrap()
            .into_iter()
            .find(|a| a.target == "reject")
            .unwrap();
        prep.dispatched(&snapshot, &action, true);
        snapshot["choices"].as_array_mut().unwrap().pop();
        assert_eq!(
            choose(&mut prep, &snapshot, &values).0.unwrap().target,
            "from"
        );

        let goal = "Open Directory. Choose the earliest slot after noon with Step-free access.";
        let values = json!({});
        let link = json!({"id":"next","tag":"A","label":"Directory","operation":"click",
            "effect":{"href":"https://example.test/task","destination":null}});
        let mut prior = page(json!([link, button("other", "Continue")]));
        prior["url"] = json!("https://example.test/directory");
        let snapshot = time_page(&["12:30", "13:00"]);

        let mut prep = new(goal, &values);
        let (_, menu) = choose(&mut prep, &prior, &values);
        let action = menu.iter().find(|action| action.target == "next").unwrap();
        prep.dispatched(&prior, action, true);
        assert_eq!(
            choose(&mut prep, &snapshot, &values)
                .0
                .unwrap()
                .value
                .as_deref(),
            Some("12:30")
        );
        let mut ready = snapshot.clone();
        ready["choices"][0]["current"] = json!("12:30");
        ready["choices"][1]["current"] = json!("true");
        let (_, menu) = choose(&mut prep, &ready, &values);
        let submit = menu.iter().find(|action| action.target == "save").unwrap();
        prep.dispatched(&ready, submit, true);
        let mut unrelated = ready.clone();
        unrelated["url"] = json!("https://example.test/unrelated");
        unrelated["choices"][0]["current"] = json!("");
        assert!(choose(&mut prep, &unrelated, &values).0.is_none());

        for completed in [false, true] {
            let mut prep = new(goal, &values);
            let (_, menu) = choose(&mut prep, &prior, &values);
            let action = menu.iter().find(|action| action.target == "other").unwrap();
            prep.dispatched(&prior, action, completed);
            assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        }
        let mut early = snapshot.clone();
        early["choices"]
            .as_array_mut()
            .unwrap()
            .push(prior["choices"][0].clone());
        early["url"] = prior["url"].clone();
        let mut prep = new(goal, &values);
        let (_, menu) = choose(&mut prep, &early, &values);
        let action = menu.iter().find(|action| action.target == "next").unwrap();
        prep.dispatched(&early, action, true);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());

        let mut prep = new(goal, &values);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        let mut renumbered = snapshot.clone();
        for choice in renumbered["choices"].as_array_mut().unwrap() {
            choice["formOwner"] = json!(9);
        }
        assert!(choose(&mut prep, &renumbered, &values).0.is_none());
        assert!(choose(&mut prep, &page(json!([])), &values).0.is_none());
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());

        let mut ambiguous = prior.clone();
        let mut second = ambiguous["choices"][0].clone();
        second["id"] = json!("second-link");
        ambiguous["choices"].as_array_mut().unwrap().push(second);
        let mut prep = new(goal, &values);
        let (_, menu) = choose(&mut prep, &ambiguous, &values);
        let action = menu.iter().find(|action| action.target == "next").unwrap();
        prep.dispatched(&ambiguous, action, true);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());

        let mut prep = new(
            "Inspect the page. Choose the earliest slot after noon with Step-free access.",
            &values,
        );
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        assert_eq!(prep.fallback, Some("unsupported_time_clause"));
        let supported = new(
            "Start with a map, then follow its linked wing to the Fresco Study. Choose the earliest slot after noon with Step-free access.",
            &values,
        );
        assert!(
            matches!(supported.time.unwrap().activation, TimeActivation::AfterLink {label} if label == "Fresco Study")
        );
    }

    #[test]
    fn t15_u19_phase_choice_requires_original_binding() {
        let values = json!({});
        let goal = "Choose A then choose B.";
        let link = json!({"id":"e1","tag":"A","label":"Continue","operation":"click",
            "effect":{"href":"https://example.test/next","destination":null}});
        let prior = page(json!([link]));
        let mut prep = new(goal, &values);
        let (_, menu) = choose(&mut prep, &prior, &values);
        let action = menu.iter().find(|action| action.target == "e1").unwrap();
        prep.dispatched(&prior, action, true);
        let mut next = page(json!([select("e1", "Mode", "A", &["A", "B"])]));
        next["url"] = json!("https://example.test/next");
        assert!(choose(&mut prep, &next, &values).0.is_none());
        assert_eq!(prep.phase, 0);

        let prior = page(json!([select("mode", "Mode", "", &["A", "B"])]));
        for context in [(2, "https://example.test/task"), (1, "replacement-loader")] {
            let mut prep = new(goal, &values);
            let action = choose(&mut prep, &prior, &values).0.unwrap();
            prep.dispatched(&prior, &action, true);
            let ready = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
            prep.observe(&ready, Some(context));
            let mut menu = actions(&ready, &values, true).unwrap();
            assert!(
                prep.select(&ready, values.as_object().unwrap(), &mut menu)
                    .is_none()
            );
            assert_eq!(prep.phase, 0);
        }
        for (field, replacement) in [("id", "replacement-node"), ("label", "Different field")] {
            let mut prep = new(goal, &values);
            let action = choose(&mut prep, &prior, &values).0.unwrap();
            prep.dispatched(&prior, &action, true);
            let mut ready = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
            ready["choices"][0][field] = json!(replacement);
            assert!(choose(&mut prep, &ready, &values).0.is_none());
            assert_eq!(prep.phase, 0);
        }
        for (operation, value) in [("click", None), ("select", Some("B"))] {
            let mut prep = new(goal, &values);
            choose(&mut prep, &prior, &values);
            let action = Action {
                operation: operation.to_owned(),
                target: "mode".to_owned(),
                value: value.map(str::to_owned),
                description: "test control".to_owned(),
                preparation_label: None,
            };
            prep.dispatched(&prior, &action, true);
            let next = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
            assert!(choose(&mut prep, &next, &values).0.is_none());
            assert_eq!(prep.phase, 0);
        }

        let mut prep = new(goal, &values);
        let mut ambiguous = prior.clone();
        ambiguous["choices"].as_array_mut().unwrap().push(select(
            "other",
            "Other",
            "",
            &["A", "B"],
        ));
        let action = choose(&mut prep, &ambiguous, &values)
            .1
            .into_iter()
            .find(|action| action.target == "mode" && action.value.as_deref() == Some("A"))
            .unwrap();
        prep.dispatched(&ambiguous, &action, true);
        let ready = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        assert!(choose(&mut prep, &ready, &values).0.is_none());
        assert_eq!(prep.phase, 0);

        let mut prep = new(goal, &values);
        let action = choose(&mut prep, &prior, &values).0.unwrap();
        prep.dispatched(&prior, &action, true);
        let ready = page(json!([select("mode", "Mode", "A", &["A", "B"])]));
        assert_eq!(
            choose(&mut prep, &ready, &values)
                .0
                .unwrap()
                .value
                .as_deref(),
            Some("B")
        );
        assert_eq!(prep.phase, 1);

        let mut prep = new("Choose Access then choose B.", &values);
        let mut snapshot = page(json!([
            checkbox("access", "Access", false),
            select("mode", "Mode", "", &["A", "B"])
        ]));
        let action = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(action.operation, "click");
        prep.dispatched(&snapshot, &action, true);
        snapshot["choices"][0]["current"] = json!("true");
        assert_eq!(
            choose(&mut prep, &snapshot, &values)
                .0
                .unwrap()
                .value
                .as_deref(),
            Some("B")
        );
        assert_eq!(prep.phase, 1);
    }

    #[test]
    fn t15_u17_bounded_stale_and_unknown() {
        let values = json!({"Query":"rings"});
        let snapshot = page(json!([input("q", "Query", "")]));
        let mut prep = new("Search for rings.", &values);
        let action = choose(&mut prep, &snapshot, &values).0.unwrap();
        let evidence = prep.evidence(7, 3, &action).unwrap();
        assert!(evidence.contains("ordinal=7"));
        assert!(evidence.contains("operation=fill"));
        assert!(!evidence.contains("rings"));
        assert!(!evidence.contains("Query"));
        for operation in ["click", "select"] {
            let mut typed = action.clone();
            typed.operation = operation.to_owned();
            typed.value = Some("private-value-canary".to_owned());
            typed.description = "private-description-canary".to_owned();
            typed.target = "private-target-canary".to_owned();
            let typed_evidence = prep.evidence(8, 3, &typed).unwrap();
            assert!(typed_evidence.contains(&format!("operation={operation}")));
            assert!(!typed_evidence.contains("canary"));
        }
        prep.dispatched(&snapshot, &action, true);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        assert!(
            new("Inspect the page.", &values)
                .evidence(7, 3, &action)
                .is_none()
        );
    }

    const FIND_GOAL: &str =
        "Find Valencia stays, choose Boutique and Flexible cancellation, then open Garden House.";

    fn ready_find_page() -> Value {
        page(json!([
            input("destination", "Destination", "Valencia"),
            select(
                "category",
                "Category",
                "Boutique",
                &["Standard", "Boutique"]
            ),
            checkbox("cancel", "Flexible cancellation", true),
            button("search", "Find stays")
        ]))
    }

    fn reveal_property(snapshot: &mut Value) {
        snapshot["choices"].as_array_mut().unwrap().push(json!({
            "id":"property", "tag":"A", "label":"Garden House", "operation":"click",
            "effect":{"href":"https://example.test/garden", "destination":null}
        }));
    }

    #[test]
    fn t15_u20_find_open_requires_actual_search_and_transition() {
        let values = json!({"Destination":"Valencia"});
        let mut snapshot = ready_find_page();
        let mut prep = new(FIND_GOAL, &values);
        let search = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(search.target, "search");
        assert_eq!(prep.rule, "explicit_search");
        assert_eq!(
            proposal(&snapshot, &search).unwrap()["classification"],
            "unresolved"
        );
        prep.dispatched(&snapshot, &search, true);
        for _ in 0..2 {
            let unfiltered = actions(&snapshot, &values, true).unwrap();
            assert!(
                unfiltered.iter().any(|action| action.target == "category"
                    && action.value.as_deref() == Some("Standard"))
            );
            assert!(
                unfiltered
                    .iter()
                    .any(|action| action.target == "cancel" && action.operation == "click")
            );
            let (selected, menu) = choose(&mut prep, &snapshot, &values);
            assert!(selected.is_none());
            assert!(
                !menu.iter().any(|action| matches!(
                    action.target.as_str(),
                    "search" | "category" | "cancel"
                ))
            );
        }
        reveal_property(&mut snapshot);
        let open = choose(&mut prep, &snapshot, &values).0.unwrap();
        assert_eq!(open.target, "property");
        assert_eq!(prep.rule, "explicit_open");
        assert_eq!(
            proposal(&snapshot, &open).unwrap()["classification"],
            "ordinary"
        );
        assert!(
            matches!(prep.precondition(&snapshot, &open), Some(ActionPrecondition::Controls(controls)) if controls.len() == 4)
        );
        assert!(prep.completion_evidence().is_none());
        prep.dispatched(&snapshot, &open, true);
        let mut destination = page(json!([]));
        destination["url"] = json!("https://example.test/garden");
        choose(&mut prep, &destination, &values);
        assert_eq!(
            prep.completion_evidence(),
            Some("preparation_sequence:find_open_verified_v1")
        );

        for completed in [false, true] {
            let mut prep = new(FIND_GOAL, &values);
            let snapshot = ready_find_page();
            let search = choose(&mut prep, &snapshot, &values).0.unwrap();
            let mut wrong = search.clone();
            wrong.target = "other".to_owned();
            prep.dispatched(&snapshot, &wrong, completed);
            let mut results = snapshot;
            reveal_property(&mut results);
            assert!(choose(&mut prep, &results, &values).0.is_none());
            assert!(prep.search_sequence.is_none());
            assert!(prep.completion_evidence().is_none());
        }
    }

    #[test]
    fn t15_u21_find_open_rejects_ambiguous_early_and_missing_targets() {
        let values = json!({"Destination":"Valencia"});
        for variant in 0..5 {
            let mut snapshot = ready_find_page();
            match variant {
                0 => reveal_property(&mut snapshot),
                1 => {
                    let mut duplicate = snapshot["choices"][3].clone();
                    duplicate["id"] = json!("duplicate");
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                2 => {
                    let mut duplicate = snapshot["choices"][0].clone();
                    duplicate["id"] = json!("duplicate");
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                3 => snapshot["choices"][3]["tag"] = json!("DIV"),
                _ => {
                    snapshot["choices"].as_array_mut().unwrap().pop();
                }
            }
            assert!(
                choose(&mut new(FIND_GOAL, &values), &snapshot, &values)
                    .0
                    .is_none(),
                "{variant}"
            );
        }
        let mut snapshot = ready_find_page();
        let mut prep = new(FIND_GOAL, &values);
        let search = choose(&mut prep, &snapshot, &values).0.unwrap();
        prep.dispatched(&snapshot, &search, true);
        reveal_property(&mut snapshot);
        let mut duplicate = snapshot["choices"][4].clone();
        duplicate["id"] = json!("duplicate");
        snapshot["choices"].as_array_mut().unwrap().push(duplicate);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
        snapshot["choices"].as_array_mut().unwrap().pop();
        snapshot["choices"][4]["effect"]["href"] = Value::Null;
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());

        // A supplied value may occur inside the verb as well as in its argument.
        let values = json!({"Destination":"ind"});
        let mut snapshot = ready_find_page();
        snapshot["choices"][0]["current"] = json!("ind");
        let mut prep = new(
            "Find ind stays, choose Boutique and Flexible cancellation, then open Garden House.",
            &values,
        );
        assert_eq!(
            choose(&mut prep, &snapshot, &values).0.unwrap().target,
            "search"
        );
    }

    #[test]
    fn t15_u22_find_open_never_replays_after_unknown_or_freshness_loss() {
        let values = json!({"Destination":"Valencia"});
        for variant in 0..5 {
            let original = ready_find_page();
            let mut prep = new(FIND_GOAL, &values);
            let search = choose(&mut prep, &original, &values).0.unwrap();
            prep.dispatched(&original, &search, variant != 0);
            let mut changed = original.clone();
            match variant {
                1 => changed["choices"][1]["options"][0]["label"] = json!("Changed"),
                2 => changed["url"] = json!("https://example.test/replacement"),
                3 => changed["choices"][0]["current"] = json!("Another destination"),
                4 => {
                    let mut duplicate = changed["choices"][0].clone();
                    duplicate["id"] = json!("duplicate");
                    changed["choices"].as_array_mut().unwrap().push(duplicate);
                }
                _ => {}
            }
            changed["choices"][3]["id"] = json!("search-replacement");
            let (selected, menu) = choose(&mut prep, &changed, &values);
            assert!(selected.is_none(), "{variant}");
            assert!(
                !menu
                    .iter()
                    .any(|action| action.target == "search-replacement")
            );
            let mut restored = original;
            reveal_property(&mut restored);
            assert!(
                choose(&mut prep, &restored, &values).0.is_none(),
                "{variant}"
            );
            assert!(prep.completion_evidence().is_none());
        }
    }

    #[test]
    fn t15_u23_find_open_does_not_repeat_open_without_navigation() {
        let values = json!({"Destination":"Valencia"});
        for completed in [false, true] {
            let mut snapshot = ready_find_page();
            let mut prep = new(FIND_GOAL, &values);
            let search = choose(&mut prep, &snapshot, &values).0.unwrap();
            // Before-input stale rejection does not consume either reserved action.
            assert_eq!(
                choose(&mut prep, &snapshot, &values).0.unwrap().target,
                "search"
            );
            prep.dispatched(&snapshot, &search, true);
            reveal_property(&mut snapshot);
            let open = choose(&mut prep, &snapshot, &values).0.unwrap();
            assert_eq!(
                choose(&mut prep, &snapshot, &values).0.unwrap().target,
                "property"
            );
            prep.dispatched(&snapshot, &open, completed);
            for replacement in [false, true] {
                let mut unchanged = snapshot.clone();
                if replacement {
                    unchanged["choices"][3]["id"] = json!("search-replacement");
                    unchanged["choices"][4]["id"] = json!("property-replacement");
                } else {
                    unchanged["choices"][3]["label"] = json!("Renamed search");
                    unchanged["choices"][4]["label"] = json!("Renamed property");
                }
                let (selected, menu) = choose(&mut prep, &unchanged, &values);
                assert!(selected.is_none());
                assert!(!menu.iter().any(|action| matches!(
                    action.target.as_str(),
                    "search" | "search-replacement" | "property" | "property-replacement"
                )));
                assert!(prep.completion_evidence().is_none());
            }
        }
    }

    const RAIL_GOAL: &str = "Save a rail itinerary from Bath to Bristol. Pick the earliest direct train after 09:00, choose a Window seat in the Quiet coach, and use that train's listed platform.";

    fn rail_page(from: &str, to: &str) -> Value {
        let mut snapshot = page(json!([
            input("from", "From station", from),
            input("to", "To station", to),
            {"id":"find", "label":"Find trains", "tag":"BUTTON", "inputType":"submit",
             "operation":"click", "formOwner":1,
             "validatingSubmit":true,
             "effect":{"destination":["https://example.test/task","get",""]}}
        ]));
        for field in snapshot["choices"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .take(2)
        {
            field["formOwner"] = json!(1);
            field["missingRequiredValue"] = json!(field["current"] == "");
            field["nativeInvalid"] = json!(field["current"] == "");
            field["effect"] = json!({
                "destination":["https://example.test/task","get",""],
                "signals":["Journey search"],
                "formState":[["INPUT","text","from",false,from,false,null],
                             ["INPUT","text","to",false,to,false,null]]
            });
        }
        snapshot
    }

    #[test]
    fn t15_u24_rail_initial_pair_precedes_model_without_submitting() {
        let values = json!({"From station":"Bath","To station":"Bristol"});
        for (from, to, targets) in [
            ("", "", vec!["from", "to"]),
            ("Bath", "", vec!["to"]),
            ("", "Bristol", vec!["from"]),
            ("Bath", "Bristol", vec![]),
        ] {
            let mut prep = new(RAIL_GOAL, &values);
            let mut snapshot = rail_page(from, to);
            for target in targets {
                let menu = actions(&snapshot, &values, true).unwrap();
                let fills: Vec<_> = menu
                    .iter()
                    .filter(|action| action.operation == "fill" && action.target == target)
                    .collect();
                assert_eq!(fills.len(), 2);
                assert_eq!(
                    fills
                        .iter()
                        .filter(|action| action.preparation_label.is_none())
                        .count(),
                    1
                );
                let selected = choose(&mut prep, &snapshot, &values).0.unwrap();
                assert_eq!(selected.target, target);
                assert_eq!(selected.operation, "fill");
                assert!(selected.preparation_label.is_none());
                assert_eq!(prep.rule, "supplied_fill");
                assert_eq!(
                    proposal(&snapshot, &selected).unwrap()["classification"],
                    "ordinary"
                );
                assert!(prep.precondition(&snapshot, &selected).is_none());
                // A stale rejection before input does not consume preparation.
                assert_eq!(
                    choose(&mut prep, &snapshot, &values).0.unwrap().target,
                    target
                );
                prep.dispatched(&snapshot, &selected, true);
                let previous = snapshot;
                snapshot = rail_page(
                    if target == "from" {
                        "Bath"
                    } else {
                        previous["choices"][0]["current"].as_str().unwrap()
                    },
                    if target == "to" {
                        "Bristol"
                    } else {
                        previous["choices"][1]["current"].as_str().unwrap()
                    },
                );
                // Native owner numbers are local to the current observation.
                for choice in snapshot["choices"].as_array_mut().unwrap() {
                    choice["formOwner"] = json!(17);
                }
            }
            let (selected, menu) = choose(&mut prep, &snapshot, &values);
            assert!(selected.is_none());
            assert_eq!(prep.rule, "model");
            assert!(
                menu.iter()
                    .any(|action| action.target == "find" && action.operation == "submit")
            );
            assert!(!menu.iter().any(|action| action.operation == "fill"));
            assert!(prep.completion_evidence().is_none());
        }
    }

    #[test]
    fn t15_u25_rail_trust_requires_exact_positive_initial_route() {
        let values = json!({"From station":"Bath","To station":"Bristol"});
        let snapshot = rail_page("", "");
        for goal in [
            RAIL_GOAL.to_owned(),
            "Save a rail itinerary from Bath to Bristol.".to_owned(),
            format!("{RAIL_GOAL}\n\nProvided field values: {values}"),
        ] {
            assert!(
                choose(&mut new(&goal, &values), &snapshot, &values)
                    .0
                    .is_some(),
                "{goal}"
            );
        }
        for goal in [
            RAIL_GOAL.replace("Bath to Bristol", "Bristol to Bath"),
            RAIL_GOAL.replace("Save a rail", "Do not save a rail"),
            RAIL_GOAL.replace("Save a rail", "Later save a rail"),
            RAIL_GOAL.replace("Window seat", "Window or Aisle seat"),
            RAIL_GOAL.replace("Window seat", "Window and Aisle seat"),
            RAIL_GOAL.replace("Window seat", "\"Window\" seat"),
            RAIL_GOAL.replace("Quiet coach", "‘Quiet’ coach"),
            RAIL_GOAL.replace("09:00", "25:00"),
            RAIL_GOAL.replace("that train's listed platform", "the train's platform"),
            format!("\"{RAIL_GOAL}\""),
            format!("Read the page, then {RAIL_GOAL}"),
            format!("{RAIL_GOAL} Then save a second itinerary."),
            format!(
                "{RAIL_GOAL}\n\nProvided field values: {{\"From station\":\"Bristol\",\"To station\":\"Bath\"}}"
            ),
        ] {
            assert!(
                choose(&mut new(&goal, &values), &snapshot, &values)
                    .0
                    .is_none(),
                "{goal}"
            );
        }
        for invalid in [
            json!({"Origin":"Bath","To station":"Bristol"}),
            json!({"From station":"Bristol","To station":"Bath"}),
            json!({"From station":"Bath","To station":"Bath"}),
            json!({"From station":"Bath","To station":"Bristol","Other":"Bath"}),
        ] {
            assert!(
                choose(&mut new(RAIL_GOAL, &invalid), &snapshot, &invalid)
                    .0
                    .is_none()
            );
        }
        // The narrow possessive exception cannot authorize another preparation rule.
        let values = json!({"Query":"rings"});
        assert!(
            choose(
                &mut new(
                    "Search for rings and verify that train's platform.",
                    &values
                ),
                &page(json!([input("q", "Query", "")])),
                &values
            )
            .0
            .is_none()
        );
    }

    #[test]
    fn t15_u26_rail_requires_both_unique_compatible_fields_on_one_form() {
        let values = json!({"From station":"Bath","To station":"Bristol"});
        let original = rail_page("", "");
        for variant in 0..13 {
            let mut snapshot = original.clone();
            match variant {
                0 => snapshot["choices"][1]["formOwner"] = json!(2),
                1 => snapshot["choices"][0]["formOwner"] = Value::Null,
                2 => snapshot["choices"][0]["current"] = json!("Leeds"),
                3 => snapshot["choices"][1]["current"] = json!("Hull"),
                4 => {
                    snapshot["choices"].as_array_mut().unwrap().remove(1);
                }
                5 => {
                    let mut duplicate = snapshot["choices"][0].clone();
                    duplicate["id"] = json!("duplicate");
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                6 => snapshot["choices"][0]["aliases"] = json!(["To station"]),
                7 => snapshot["choices"][0]["disabled"] = json!(true),
                8 => snapshot["choices"][1]["readonly"] = json!(true),
                9 => snapshot["choices"][0]["editable"] = json!(true),
                10 => snapshot["choices"][1]["inputType"] = json!("password"),
                11 => {
                    snapshot["choices"][0]["effect"]["destination"] =
                        json!(["https://other.test/task", "get", ""])
                }
                _ => snapshot["choices"][0]["effect"]["sensitiveForm"] = json!(true),
            }
            let mut prep = new(RAIL_GOAL, &values);
            assert!(
                choose(&mut prep, &snapshot, &values).0.is_none(),
                "{variant}"
            );
            assert!(
                choose(&mut prep, &original, &values).0.is_none(),
                "{variant}"
            );
        }
        let mut aliased = original.clone();
        aliased["choices"][0]["label"] = json!("Departure");
        aliased["choices"][0]["aliases"] = json!(["From station"]);
        assert_eq!(
            choose(&mut new(RAIL_GOAL, &values), &aliased, &values)
                .0
                .unwrap()
                .target,
            "from"
        );
        let mut prep = new(RAIL_GOAL, &values);
        let swapped = json!({"From station":"Bristol","To station":"Bath"});
        assert!(choose(&mut prep, &original, &swapped).0.is_none());
    }

    #[test]
    fn t15_u27_rail_stops_after_dispatch_unknown_or_lost_binding() {
        let values = json!({"From station":"Bath","To station":"Bristol"});
        for variant in 0..9 {
            let original = rail_page("", "");
            let mut prep = new(RAIL_GOAL, &values);
            let first = choose(&mut prep, &original, &values).0.unwrap();
            prep.dispatched(&original, &first, variant != 0);
            let mut changed = rail_page("Bath", "");
            match variant {
                1 => changed["choices"][0]["current"] = json!(""),
                2 => changed["choices"][1]["id"] = json!("replacement"),
                3 => {
                    changed["choices"][1]["effect"]["destination"] =
                        json!(["https://example.test/other", "get", ""])
                }
                4 => changed["choices"][1]["aliases"] = json!(["new-alias"]),
                5 => changed["choices"][1]["formOwner"] = json!(2),
                6 => changed["url"] = json!("https://example.test/next"),
                _ => {}
            }
            if variant >= 7 {
                prep.observe(
                    &changed,
                    Some((if variant == 7 { 2 } else { 1 }, "new-loader")),
                );
                let mut menu = actions(&changed, &values, true).unwrap();
                assert!(
                    prep.select(&changed, values.as_object().unwrap(), &mut menu)
                        .is_none()
                );
            } else {
                assert!(
                    choose(&mut prep, &changed, &values).0.is_none(),
                    "{variant}"
                );
            }
            assert!(
                choose(&mut prep, &original, &values).0.is_none(),
                "{variant}"
            );
            assert_eq!(
                prep.initial_fields.as_ref().unwrap().consumed,
                [true, false]
            );
        }
        let snapshot = rail_page("", "");
        let mut prep = new(RAIL_GOAL, &values);
        prep.observe(&snapshot, None);
        assert!(choose(&mut prep, &snapshot, &values).0.is_none());
    }

    fn ordering_page(current: &str) -> Value {
        let mut field = select("order", "Sort order", current, &["Ascending", "Descending"]);
        field["effect"] = json!({
            "destination":["https://example.test/task","post",""],
            "formState":[current]
        });
        field["nativeFormId"] = json!(3);
        let mut submit = button("apply", "Apply order");
        submit["inputType"] = json!("submit");
        submit["formOwner"] = json!(1);
        submit["nativeFormId"] = json!(3);
        submit["effect"] = field["effect"].clone();
        page(json!([field, submit]))
    }

    const ORDERING_GOAL: &str =
        "Select Descending, apply the order, and verify that the status says Ordered descending.";

    #[test]
    fn ordered_unable_binding_is_ready_exact_and_unsubmitted() {
        let values = json!({});
        let mut prep = new(ORDERING_GOAL, &values);
        let initial = ordering_page("Ascending");
        let (selection, menu) = choose(&mut prep, &initial, &values);
        assert!(prep.ready_ordered_submit(&initial, &menu).is_none());
        prep.dispatched(&initial, &selection.unwrap(), true);
        let ready = ordering_page("Descending");
        let (_, menu) = choose(&mut prep, &ready, &values);
        let binding = prep.ready_ordered_submit(&ready, &menu).unwrap();
        let mut fresh = ready.clone();
        for choice in fresh["choices"].as_array_mut().unwrap() {
            choice["formOwner"] = json!(17);
        }
        let (_, menu) = choose(&mut prep, &fresh, &values);
        assert_eq!(prep.ready_ordered_submit(&fresh, &menu), Some(binding));
        assert!(prep.ready_ordered_submit(&fresh, &[]).is_none());
        let submit = menu
            .iter()
            .find(|action| action.operation == "submit")
            .unwrap();
        prep.dispatched(&fresh, submit, false);
        let (_, menu) = choose(&mut prep, &fresh, &values);
        assert!(prep.ready_ordered_submit(&fresh, &menu).is_none());
    }

    #[test]
    fn ordered_unable_binding_detects_changed_controls_and_effects() {
        let values = json!({});
        for variant in 0..8 {
            let mut prep = new(ORDERING_GOAL, &values);
            let ready = ordering_page("Descending");
            let (_, menu) = choose(&mut prep, &ready, &values);
            let binding = prep.ready_ordered_submit(&ready, &menu).unwrap();
            let mut changed = ready.clone();
            match variant {
                0 => changed["choices"][0]["current"] = json!("Ascending"),
                1 => changed["choices"][1]["label"] = json!("Apply changed ordering"),
                2 => changed["choices"][1]["disabled"] = json!(true),
                3 => changed["choices"][0]["options"][1]["disabled"] = json!(true),
                4 => {
                    let mut duplicate = changed["choices"][1].clone();
                    duplicate["id"] = json!("other-apply");
                    changed["choices"].as_array_mut().unwrap().push(duplicate);
                }
                5 => changed["url"] = json!("https://example.test/other"),
                6 => {
                    for choice in changed["choices"].as_array_mut().unwrap() {
                        choice["effect"]["formState"] =
                            json!(["Descending", "changed-hidden-field"]);
                    }
                }
                _ => changed["choices"][1]["nativeFormId"] = json!(4),
            }
            let (_, menu) = choose(&mut prep, &changed, &values);
            assert_ne!(
                prep.ready_ordered_submit(&changed, &menu),
                Some(binding),
                "{variant}"
            );
        }
        for goal in [
            "Apply the order.",
            "Do not select Descending, apply the order.",
        ] {
            let mut prep = new(goal, &values);
            let ready = ordering_page("Descending");
            let (_, menu) = choose(&mut prep, &ready, &values);
            assert!(prep.ready_ordered_submit(&ready, &menu).is_none());
        }
    }

    #[test]
    fn t15_u28_ordered_selection_precedes_one_model_submit() {
        let values = json!({});
        for already_selected in [false, true] {
            let mut prep = new(ORDERING_GOAL, &values);
            let initial = ordering_page(if already_selected {
                "Descending"
            } else {
                "Ascending"
            });
            let (selected, menu) = choose(&mut prep, &initial, &values);
            if !already_selected {
                let selected = selected.unwrap();
                assert_eq!(selected.operation, "select");
                assert_eq!(selected.value.as_deref(), Some("Descending"));
                assert_eq!(prep.rule, "exact_choice");
                assert!(
                    matches!(prep.precondition(&initial, &selected), Some(ActionPrecondition::Controls(controls)) if controls.len() == 2)
                );
                assert!(!menu.iter().any(|action| action.target == "apply"));
                prep.dispatched(&initial, &selected, true);
            } else {
                assert!(selected.is_none());
            }
            let mut prepared = ordering_page("Descending");
            for choice in prepared["choices"].as_array_mut().unwrap() {
                choice["formOwner"] = json!(17);
            }
            let (selected, menu) = choose(&mut prep, &prepared, &values);
            assert!(selected.is_none());
            assert!(!menu.iter().any(|action| action.operation == "select"));
            let submit = menu.iter().find(|action| action.target == "apply").unwrap();
            assert_eq!(submit.operation, "submit");
            assert_eq!(
                proposal(&prepared, submit).unwrap()["classification"],
                "ordinary"
            );
            assert!(
                matches!(prep.precondition(&prepared, submit), Some(ActionPrecondition::Controls(controls)) if controls.len() == 2)
            );
            prep.dispatched(&prepared, submit, true);
            // Same-URL navigation with fresh control IDs cannot repeat the logical submit.
            let mut replacement = ordering_page("Descending");
            replacement["choices"][1]["id"] = json!("replacement");
            prep.observe(&replacement, Some((2, "new-loader")));
            let mut menu = actions(&replacement, &values, true).unwrap();
            assert!(
                prep.select(&replacement, values.as_object().unwrap(), &mut menu)
                    .is_none()
            );
            assert!(!menu.iter().any(|action| action.target == "replacement"));
        }
    }

    #[test]
    fn t15_u29_ordering_requires_a_positive_unambiguous_native_pair() {
        let values = json!({});
        assert!(
            new("Select Ascending, apply the order.", &values)
                .ordered_choice
                .is_some()
        );
        for invalid in [
            ORDERING_GOAL.replace("Select ", "Do not select "),
            ORDERING_GOAL.replace("Descending,", "Descending or Ascending,"),
            ORDERING_GOAL.replace("Descending,", "Descending and Ascending,"),
            ORDERING_GOAL.replace("Descending,", "\"Descending\","),
            ORDERING_GOAL.replace("apply the order", "apply the order twice"),
            ORDERING_GOAL.replace(
                "status says Ordered descending",
                "status says done and submit again",
            ),
            format!("Read the page, then {ORDERING_GOAL}"),
        ] {
            assert!(new(&invalid, &values).ordered_choice.is_none(), "{invalid}");
        }
        for variant in 0..15 {
            let mut snapshot = ordering_page("Ascending");
            match variant {
                0 => snapshot["choices"][0]["disabled"] = json!(true),
                1 => snapshot["choices"][0]["multiple"] = json!(true),
                2 => snapshot["choices"][0]["formOwner"] = Value::Null,
                3 => snapshot["choices"][1]["formOwner"] = json!(2),
                4 => snapshot["choices"][1]["inputType"] = json!("button"),
                5 => snapshot["choices"][1]["effect"]["destination"] = Value::Null,
                6 => snapshot["choices"][0]["options"][1]["disabled"] = json!(true),
                7 | 8 => {
                    let mut duplicate =
                        snapshot["choices"][if variant == 7 { 0 } else { 1 }].clone();
                    duplicate["id"] = json!("duplicate");
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                9 => {
                    snapshot["choices"][0]["options"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"value":"Descending","label":"Other","disabled":true}));
                }
                10 => snapshot["choices"][0]["effect"]["sensitiveForm"] = json!(true),
                11 => {
                    let mut duplicate = button("opaque", "Apply order");
                    duplicate["formOwner"] = json!(1);
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                12 => {
                    let mut duplicate = snapshot["choices"][1].clone();
                    duplicate["id"] = json!("other-submit");
                    duplicate["label"] = json!("Apply and send");
                    snapshot["choices"].as_array_mut().unwrap().push(duplicate);
                }
                13 => snapshot["choices"][0]["nativeFormId"] = Value::Null,
                _ => snapshot["choices"][1]["nativeFormId"] = json!(4),
            }
            assert!(
                choose(&mut new(ORDERING_GOAL, &values), &snapshot, &values)
                    .0
                    .is_none(),
                "{variant}"
            );
        }
    }

    #[test]
    fn t15_u30_ordering_stops_after_unknown_or_binding_loss() {
        let values = json!({});
        for variant in 0..9 {
            let initial = ordering_page("Ascending");
            let mut prep = new(ORDERING_GOAL, &values);
            let selected = choose(&mut prep, &initial, &values).0.unwrap();
            prep.dispatched(&initial, &selected, variant != 0);
            let mut next = ordering_page("Descending");
            match variant {
                1 => next["choices"][0]["current"] = json!("Ascending"),
                2 => next["choices"][0]["id"] = json!("replacement"),
                3 => next["choices"][0]["options"][1]["label"] = json!("Other"),
                4 => next["choices"][1]["formOwner"] = json!(2),
                5 => next["url"] = json!("https://example.test/other"),
                7 => {
                    // Retained nodes were moved to an equivalent replacement native form.
                    for choice in next["choices"].as_array_mut().unwrap() {
                        choice["nativeFormId"] = json!(4);
                    }
                }
                8 => next["choices"][1]["label"] = json!("Apply changed ordering"),
                _ => {}
            }
            if variant == 6 {
                prep.observe(&next, Some((2, "changed-loader")));
            }
            let (selected, menu) = choose(&mut prep, &next, &values);
            assert!(selected.is_none(), "{variant}");
            assert!(
                !menu.iter().any(|action| action.target == "apply"),
                "{variant}"
            );
            assert!(
                choose(&mut prep, &initial, &values).0.is_none(),
                "{variant}"
            );
        }
        let snapshot = ordering_page("Descending");
        let mut prep = new(ORDERING_GOAL, &values);
        let (_, menu) = choose(&mut prep, &snapshot, &values);
        let submit = menu.iter().find(|action| action.target == "apply").unwrap();
        prep.dispatched(&snapshot, submit, false);
        assert!(
            !choose(&mut prep, &snapshot, &values)
                .1
                .iter()
                .any(|action| action.target == "apply")
        );
    }

    #[test]
    fn t15_u31_ordering_suppresses_renamed_and_competing_submissions() {
        let values = json!({});
        for completed in [None, Some(false), Some(true)] {
            let snapshot = ordering_page("Descending");
            let mut prep = new(ORDERING_GOAL, &values);
            let (_, menu) = choose(&mut prep, &snapshot, &values);
            let submit = menu.iter().find(|action| action.target == "apply").unwrap();
            if let Some(completed) = completed {
                prep.dispatched(&snapshot, submit, completed);
            }
            let mut changed = ordering_page("Descending");
            changed["choices"][1]["label"] = json!("Apply changed ordering");
            changed["url"] = json!("https://example.test/task?view=updated");
            let mut entering = input("entering", "Filter", "retained filter");
            entering["formOwner"] = json!(1);
            entering["nativeFormId"] = json!(3);
            entering["effect"] = changed["choices"][0]["effect"].clone();
            changed["choices"].as_array_mut().unwrap().push(entering);
            prep.observe(&changed, Some((1, "https://example.test/task")));
            let mut menu = actions(&changed, &values, true).unwrap();
            assert!(
                menu.iter()
                    .any(|action| action.target == "entering" && action.operation == "enter")
            );
            assert!(
                prep.select(&changed, values.as_object().unwrap(), &mut menu)
                    .is_none()
            );
            let ordered = prep.ordered_choice.as_ref().unwrap();
            assert!(ordered.stopped);
            assert!(ordered.same_document);
            assert!(!menu.iter().any(|action| action.target == "apply"));
            assert!(
                !menu
                    .iter()
                    .any(|action| action.target == "entering" && action.operation == "enter")
            );
        }
        let initial = ordering_page("Ascending");
        let mut prep = new(ORDERING_GOAL, &values);
        let selected = choose(&mut prep, &initial, &values).0.unwrap();
        prep.dispatched(&initial, &selected, true);
        let mut changed = ordering_page("Descending");
        changed["choices"][1]["label"] = json!("Apply changed ordering");
        let mut competitor = changed["choices"][1].clone();
        competitor["id"] = json!("competing-submit");
        competitor["label"] = json!("Apply updated ordering");
        let mut entering = input("entering", "Filter", "retained filter");
        entering["formOwner"] = json!(1);
        entering["nativeFormId"] = json!(3);
        entering["effect"] = changed["choices"][0]["effect"].clone();
        let mut unrelated = competitor.clone();
        unrelated["id"] = json!("unrelated");
        unrelated["formOwner"] = json!(2);
        unrelated["nativeFormId"] = json!(4);
        let mut same_caption = unrelated.clone();
        same_caption["id"] = json!("unrelated-same-caption");
        same_caption["label"] = json!("Apply order");
        let custom = button("custom-apply", "Apply order");
        changed["choices"].as_array_mut().unwrap().extend([
            competitor,
            entering,
            unrelated,
            same_caption,
            custom,
        ]);
        assert!(
            actions(&changed, &values, true)
                .unwrap()
                .iter()
                .any(|action| { action.target == "entering" && action.operation == "enter" })
        );
        let (selected, menu) = choose(&mut prep, &changed, &values);
        assert!(selected.is_none());
        assert!(!menu.iter().any(|action| action.target == "apply"
            || action.target == "competing-submit"
            || action.target == "entering" && action.operation == "enter"));
        assert!(
            menu.iter()
                .any(|action| action.target == "unrelated" && action.operation == "submit")
        );
        assert!(
            menu.iter()
                .any(|action| action.target == "unrelated-same-caption")
        );
        assert!(menu.iter().any(|action| action.target == "custom-apply"));

        // Document-local target numbers must not suppress an unrelated target after navigation.
        changed["choices"][1]["nativeFormId"] = json!(8);
        changed["choices"][5]["effect"]["destination"] =
            json!(["https://example.test/other", "post", ""]);
        let mut rendered = ordering_page("Descending")["choices"][1].clone();
        rendered["id"] = json!("rendered-apply");
        rendered["nativeFormId"] = json!(9);
        changed["choices"].as_array_mut().unwrap().push(rendered);
        prep.observe(&changed, Some((2, "new-loader")));
        let mut menu = actions(&changed, &values, true).unwrap();
        assert!(
            prep.select(&changed, values.as_object().unwrap(), &mut menu)
                .is_none()
        );
        assert!(menu.iter().any(|action| action.target == "apply"));
        assert!(!menu.iter().any(|action| action.target == "rendered-apply"));
        assert!(
            menu.iter()
                .any(|action| action.target == "unrelated-same-caption")
        );
        assert!(menu.iter().any(|action| action.target == "custom-apply"));
    }
}
