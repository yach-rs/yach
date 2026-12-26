//! Answer state and validation for restricted-form question cards.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use corv::{
    AnswerElicitationInput, DiscussElicitationAnswer, DiscussElicitationClassification, DiscussRestrictedFormField,
    DiscussRestrictedFormFieldType as FieldType, DiscussRestrictedFormSchema, DiscussSessionId, DiscussStreamEvent,
    ElicitationRequestId,
};
use hermes::Call;
use serde_json::{Map, Number, Value};
use slint::ComponentHandle;

use crate::common::{Nested, cached};
use crate::shell::{Interaction, chat, with_chat};
use crate::{ChatFieldKind as Kind, MobileApp};

const MAX_INPUT: usize = 16_384;
const MAX_FIELDS: usize = 64;
const MAX_CARDS: usize = 32;

thread_local! {
    static ANSWERS: RefCell<HashMap<(DiscussSessionId, String), Answers>> = RefCell::new(HashMap::new());
}

/// One card's answers so far, and the boxes ticked on its current multi-choice step.
struct Answers {
    schema: DiscussRestrictedFormSchema,
    answers: Vec<Option<(String, Value)>>,
    step: usize,
    edited: Instant,
    selection: BTreeSet<String>,
}

/// One pending restricted-form question of the open conversation.
pub(crate) struct Card<'a> {
    pub(crate) session: DiscussSessionId,
    pub(crate) id: &'a str,
    pub(crate) schema: &'a DiscussRestrictedFormSchema,
}

impl<'a> Card<'a> {
    /// The card `id` among the conversation's pending requests, when its form can be collected.
    pub(crate) fn find(session: DiscussSessionId, pending: &'a [Arc<DiscussStreamEvent>], id: &'a str) -> Option<Self> {
        let schema = pending
            .iter()
            .find(|event| request_id(event).as_deref() == Some(id))
            .and_then(|event| form(event))
            .filter(|schema| !schema.fields.is_empty() && schema.fields.len() <= MAX_FIELDS)?;
        Some(Self { session, id, schema })
    }

    fn step(&self) -> usize {
        ANSWERS.with(|answers| {
            answers
                .borrow()
                .get(&(self.session, self.id.to_owned()))
                .filter(|entry| entry.schema == *self.schema)
                .map_or(0, |entry| entry.step)
        })
    }
}

struct Question<'a> {
    field: &'a DiscussRestrictedFormField,
    other: Option<&'a DiscussRestrictedFormField>,
}

/// A provider's `<choice>_custom` text field is an alternative answer, not another question.
fn questions(schema: &DiscussRestrictedFormSchema) -> Vec<Question<'_>> {
    let fields = &schema.fields;
    let paired = |choice: &DiscussRestrictedFormField, text: &DiscussRestrictedFormField| {
        !choice.options.is_empty()
            && text.field_type == FieldType::String
            && text.options.is_empty()
            && text.name.strip_suffix("_custom") == Some(choice.name.as_str())
    };
    fields
        .iter()
        .filter(|field| !fields.iter().any(|choice| paired(choice, field)))
        .map(|field| Question {
            field,
            other: fields.iter().find(|text| paired(field, text)),
        })
        .collect()
}

/// Whether every field is one the card can faithfully collect: no patterns or duplicates.
fn supported(schema: &DiscussRestrictedFormSchema) -> bool {
    let named = |name: &str| schema.fields.iter().find(|field| field.name == name);
    schema.required.iter().all(|name| named(name).is_some())
        && schema.fields.iter().enumerate().all(|(index, field)| {
            field.pattern.is_none()
                && !field.min.zip(field.max).is_some_and(|(min, max)| min > max)
                && !schema.fields[..index]
                    .iter()
                    .any(|earlier| earlier.name == field.name)
                && !field.options.iter().enumerate().any(|(i, value)| {
                    field.options[..i]
                        .iter()
                        .any(|earlier| earlier.value == value.value)
                })
        })
}

/// A live pending list only settles requests from its own conversation.
pub(crate) fn retain_pending(session: DiscussSessionId, pending: &[Arc<DiscussStreamEvent>]) {
    ANSWERS.with(|answers| {
        answers.borrow_mut().retain(|(owner, id), entry| {
            *owner != session
                || pending
                    .iter()
                    .any(|event| request_id(event).as_ref() == Some(id) && form(event) == Some(&entry.schema))
        });
    });
}

/// Keep the step, accepted fields and current selection together across chat switches.
fn with_answers<T>(
    session: DiscussSessionId,
    id: &str,
    step: usize,
    schema: &DiscussRestrictedFormSchema,
    edit: impl FnOnce(&mut Answers) -> Option<T>,
) -> Option<T> {
    let key = (session, id.to_owned());
    ANSWERS.with(|answers| {
        let mut answers = answers.borrow_mut();
        if answers
            .get(&key)
            .is_some_and(|entry| entry.schema != *schema)
        {
            answers.remove(&key);
        }
        if !answers.contains_key(&key)
            && answers.len() >= MAX_CARDS
            && let Some(oldest) = answers
                .iter()
                .min_by_key(|(_, entry)| entry.edited)
                .map(|(key, _)| key.clone())
        {
            answers.remove(&oldest);
        }
        let entry = answers.entry(key).or_insert_with(|| Answers {
            schema: schema.clone(),
            answers: vec![None; schema.fields.len()],
            step,
            edited: Instant::now(),
            selection: BTreeSet::new(),
        });
        entry.edited = Instant::now();
        edit(entry)
    })
}

/// Records the current step's answer and advances the card.
/// Returns the whole answer once the last step is valid; an invalid value changes nothing.
pub(crate) fn answer(card: &mut Card<'_>, kind: Kind, value: &str) -> Option<AnswerElicitationInput> {
    let schema = card.schema;
    if !supported(schema) {
        return None;
    }
    let step = card.step();
    let questions = questions(schema);
    let question = questions.get(step)?;
    let field = if kind == Kind::Text {
        question.other.unwrap_or(question.field)
    } else {
        question.field
    };
    let elicitation_request_id = card.id.parse().map(ElicitationRequestId).ok()?;
    let content = with_answers(card.session, card.id, step, schema, |entry| {
        let selected = if kind == Kind::MultiChoice {
            field
                .options
                .iter()
                .filter(|option| entry.selection.contains(&option.value))
                .map(|option| option.value.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            value.to_owned()
        };
        entry.answers[step] = Some((field.name.clone(), field_value(field, kind, &selected)?));
        if step + 1 < questions.len() {
            entry.selection.clear();
            entry.step += 1;
            return None;
        }
        entry.answers[..questions.len()]
            .iter()
            .cloned()
            .collect::<Option<Map<_, _>>>()
    })?;
    Some(AnswerElicitationInput {
        discuss_session_id: card.session,
        elicitation_request_id,
        answer: DiscussElicitationAnswer::Accept {
            content: Value::Object(content),
        },
    })
}

/// Ticks or clears one offered option on the current multi-choice step.
pub(crate) fn toggle(card: &Card<'_>, option: &str, checked: bool) {
    let step = card.step();
    let questions = questions(card.schema);
    if option.is_empty()
        && !checked
        && questions
            .get(step)
            .is_some_and(|question| question.other.is_some())
    {
        with_answers(card.session, card.id, step, card.schema, |entry| {
            entry.selection.clear();
            Some(())
        });
        return;
    }
    let Some(Question { field, .. }) = questions.get(step) else {
        return;
    };
    if field.field_type != FieldType::Array
        || option.len() > MAX_INPUT
        || !field.options.iter().any(|offered| offered.value == option)
    {
        return;
    }
    with_answers::<()>(card.session, card.id, step, card.schema, |entry| {
        if checked {
            let size: usize = entry.selection.iter().map(|value| value.len() + 1).sum();
            if size.saturating_add(option.len() + 1) <= MAX_INPUT {
                entry.selection.insert(option.to_owned());
            }
        } else {
            entry.selection.remove(option);
        }
        None
    });
}

/// Returns the card to its previous step, clearing the ticked boxes of the step it leaves.
pub(crate) fn back(card: &mut Card<'_>) {
    let key = (card.session, card.id.to_owned());
    ANSWERS.with(|answers| {
        if let Some(entry) = answers.borrow_mut().get_mut(&key) {
            entry.selection.clear();
            entry.step = entry.step.saturating_sub(1);
            if let Some((_, Value::Array(values))) = &entry.answers[entry.step] {
                entry
                    .selection
                    .extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
    });
}

/// Checks one control's input against its field: offered options, integer or number, and bounds.
fn field_value(field: &DiscussRestrictedFormField, kind: Kind, input: &str) -> Option<Value> {
    if input.len() > MAX_INPUT {
        return None;
    }
    let in_range = |value: f64| field.min.is_none_or(|min| value >= min) && field.max.is_none_or(|max| value <= max);
    let offered = |value: &str| field.options.iter().any(|option| option.value == value);
    match (field.field_type, kind) {
        (FieldType::String, Kind::Text) if field.options.is_empty() && !input.is_empty() => {
            in_range(input.chars().count() as f64).then(|| Value::String(input.to_owned()))
        }
        (FieldType::String, Kind::SingleChoice) if offered(input) => {
            in_range(input.chars().count() as f64).then(|| Value::String(input.to_owned()))
        }
        (FieldType::Array, Kind::MultiChoice) if !field.options.is_empty() => {
            let values: Vec<&str> = if input.is_empty() {
                Vec::new()
            } else {
                input.split('\n').collect()
            };
            if values.iter().any(|value| !offered(value))
                || values
                    .iter()
                    .enumerate()
                    .any(|(index, value)| values[..index].contains(value))
                || !in_range(values.len() as f64)
            {
                return None;
            }
            Some(Value::Array(
                field
                    .options
                    .iter()
                    .filter(|option| values.contains(&option.value.as_str()))
                    .map(|option| Value::String(option.value.clone()))
                    .collect(),
            ))
        }
        (FieldType::Boolean, Kind::Boolean)
            if field.options.is_empty() && field.min.is_none() && field.max.is_none() =>
        {
            match input {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            }
        }
        (FieldType::Number | FieldType::Integer, Kind::Number) if field.options.is_empty() => {
            let number: Number = input.parse().ok()?;
            let numeric = number.as_f64()?;
            if !in_range(numeric)
                || (field.field_type == FieldType::Integer
                    && number.as_i64().is_none()
                    && number.as_u64().is_none()
                    && numeric.fract() != 0.0)
            {
                return None;
            }
            Some(Value::Number(number))
        }
        _ => None,
    }
}

impl Interaction {
    /// Runs `edit` on the pending question card `id` of the open conversation.
    fn question<R>(&self, app: &MobileApp, id: &str, edit: impl FnOnce(&mut self::Card<'_>) -> R) -> Option<R> {
        let bridge = self.client()?.bridge()?;
        let session = chat(|open| open.session)?;
        let pending = bridge
            .read_session(session, |held| held.pending.clone())
            .ok()??;
        with_chat(app, |_| {
            let mut card = self::Card::find(session, &pending, id)?;
            Some(edit(&mut card))
        })?
    }

    pub(crate) fn bind_questions(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_question_answer(move |id, kind, value| {
            let Some(app) = weak.upgrade() else { return };
            let answer = this.question(&app, id.as_str(), |card| self::answer(card, kind, value.as_str()));
            if let Some(Some(input)) = answer {
                this.call(&weak, false, |_| Some(Call::AnswerElicitation(input.into())));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_question_toggle(move |id, option, checked| {
            if let Some(app) = weak.upgrade() {
                this.question(&app, id.as_str(), |card| self::toggle(card, option.as_str(), checked));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_question_back(move |id| {
            if let Some(app) = weak.upgrade() {
                this.question(&app, id.as_str(), self::back);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_question_decline(move |id| {
            let Some(input) = this.decline_question(id.as_str()) else {
                return;
            };
            this.call(&weak, false, |_| Some(Call::AnswerElicitation(input.into())));
        });
    }

    fn decline_question(&self, id: &str) -> Option<AnswerElicitationInput> {
        let bridge = self.client()?.bridge()?;
        let session = chat(|open| open.session)?;
        let request_id = ElicitationRequestId(id.parse().ok()?);
        let pending = bridge
            .read_session(session, |held| {
                held.pending.iter().any(|event| {
                    matches!(event.as_ref(),
                DiscussStreamEvent::ElicitationRequested { elicitation_request_id, .. }
                    if *elicitation_request_id == request_id)
                })
            })
            .ok()??;
        pending.then_some(AnswerElicitationInput {
            discuss_session_id: session,
            elicitation_request_id: request_id,
            answer: DiscussElicitationAnswer::Decline,
        })
    }
}

/// The schema of a restricted-form question, when the request is one.
fn form(event: &DiscussStreamEvent) -> Option<&corv::DiscussRestrictedFormSchema> {
    match event {
        DiscussStreamEvent::ElicitationRequested { payload, .. } => match &payload.classification {
            DiscussElicitationClassification::RestrictedForm { schema } => Some(schema),
            _ => None,
        },
        _ => None,
    }
}

/// The identity of a pending permission or question request.
pub(crate) fn request_id(event: &DiscussStreamEvent) -> Option<String> {
    match event {
        DiscussStreamEvent::PermissionRequested {
            permission_request_id, ..
        } => Some(permission_request_id.to_string()),
        DiscussStreamEvent::ElicitationRequested {
            elicitation_request_id, ..
        } => Some(elicitation_request_id.to_string()),
        _ => None,
    }
}

/// One pending permission or question card, showing the question's current step.
pub(crate) fn decision(
    options: &Nested<crate::ChatChoice>,
    event: &DiscussStreamEvent,
    session: DiscussSessionId,
    connected: bool,
) -> Option<crate::ChatDecision> {
    let id = request_id(event)?;
    let step = form(event).map_or(0, |schema| {
        Card {
            session,
            id: &id,
            schema,
        }
        .step()
    });
    let mut view = crate::ChatDecision {
        id: id.clone().into(),
        step_index: i32::try_from(step).unwrap_or(i32::MAX),
        can_answer: connected,
        ..Default::default()
    };
    let (choices, steps) = match event {
        DiscussStreamEvent::PermissionRequested { payload, .. } => {
            view.permission = true;
            view.title = payload
                .tool_call
                .fields
                .title
                .clone()
                .unwrap_or_default()
                .into();
            let choices = payload
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| crate::ChatChoice {
                    id: option.option_id.to_string().into(),
                    label: option.name.clone().into(),
                    primary: index == 0,
                    enabled: connected,
                    ..Default::default()
                })
                .collect();
            (choices, 1)
        }
        DiscussStreamEvent::ElicitationRequested { payload, .. } => {
            view.can_decline = connected;
            view.title = payload.message.clone().into();
            let questions = form(event)
                .filter(|schema| schema.fields.len() <= MAX_FIELDS && supported(schema))
                .map(questions)
                .unwrap_or_default();
            match questions.get(step) {
                Some(Question { field, other }) => {
                    view.has_other = other.is_some();
                    if let (Some(title), Some(description)) = (&field.title, &field.description)
                        && !title.is_empty()
                        && title != description
                    {
                        view.title = title.clone().into();
                    }
                    view.text = field
                        .description
                        .clone()
                        .or_else(|| field.title.clone())
                        .unwrap_or_else(|| field.name.clone())
                        .into();
                    let mut choices = question_field(&mut view, field);
                    ANSWERS.with(|answers| {
                        if let Some(entry) = answers.borrow().get(&(session, id.clone())) {
                            for choice in &mut choices {
                                choice.checked = entry.selection.contains(choice.id.as_str());
                            }
                            view.has_selection = !entry.selection.is_empty();
                        }
                    });
                    (choices, questions.len())
                }
                _ => {
                    view.text = payload.message.clone().into();
                    view.can_answer = false;
                    (Vec::new(), 1)
                }
            }
        }
        _ => return None,
    };
    view.can_back = view.can_answer && step > 0;
    view.can_next = step + 1 < steps;
    view.options = cached(options, &id, choices);
    Some(view)
}

/// Sets the card's control for one form field and returns the field's offered options.
fn question_field(view: &mut crate::ChatDecision, field: &DiscussRestrictedFormField) -> Vec<crate::ChatChoice> {
    view.field_kind = match field.field_type {
        FieldType::String if !field.options.is_empty() => crate::ChatFieldKind::SingleChoice,
        FieldType::String => crate::ChatFieldKind::Text,
        FieldType::Array if !field.options.is_empty() => crate::ChatFieldKind::MultiChoice,
        FieldType::Boolean => crate::ChatFieldKind::Boolean,
        FieldType::Number | FieldType::Integer => {
            view.integer = field.field_type == FieldType::Integer;
            if let Some(minimum) = field.min {
                view.minimum = minimum as f32;
                view.has_minimum = true;
                view.can_answer &= view.minimum.is_finite();
            }
            if let Some(maximum) = field.max {
                view.maximum = maximum as f32;
                view.has_maximum = true;
                view.can_answer &= view.maximum.is_finite();
            }
            crate::ChatFieldKind::Number
        }
        FieldType::Array => {
            view.can_answer = false;
            crate::ChatFieldKind::Text
        }
    };
    field
        .options
        .iter()
        .map(|option| crate::ChatChoice {
            id: option.value.clone().into(),
            label: option
                .title
                .clone()
                .unwrap_or_else(|| option.value.clone())
                .into(),
            detail: option.description.clone().unwrap_or_default().into(),
            enabled: view.can_answer,
            ..Default::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {

    use corv::{DiscussElicitationAnswer, DiscussRestrictedFormSchema, DiscussSessionId};
    use serde_json::json;
    use uuid::Uuid;

    use super::{Card, Kind, answer, back, questions, toggle};

    #[test]
    fn returning_to_a_question_restores_the_step_and_answers_after_another_chat() {
        let schema: DiscussRestrictedFormSchema = serde_json::from_value(json!({
            "fields": [
                {"name":"first", "type":"boolean", "options":[], "required":true},
                {"name":"items", "type":"array", "options":[{"value":"one"},{"value":"two"}], "required":true}
            ], "required":["first", "items"]
        }))
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let session = DiscussSessionId::new();
        let card = |session| Card {
            session,
            id: &id,
            schema: &schema,
        };
        assert!(answer(&mut card(session), Kind::Boolean, "true").is_none());
        toggle(&card(session), "two", true);
        assert!(answer(&mut card(DiscussSessionId::new()), Kind::Boolean, "false").is_none());
        let mut resumed = card(session);
        assert_eq!(resumed.step(), 1);
        let input = answer(&mut resumed, Kind::MultiChoice, "").unwrap();
        assert!(matches!(input.answer, DiscussElicitationAnswer::Accept { content }
            if content == json!({"first":true, "items":["two"]})));
    }

    #[test]
    fn choice_and_custom_answer_share_one_step_and_submit_only_the_selected_field() {
        let mut schema: DiscussRestrictedFormSchema = serde_json::from_value(json!({
            "fields": [
                {"name":"docs", "type":"string", "options":[{"value":"mirror"}], "required":false},
                {"name":"docs_custom", "type":"string", "options":[], "required":false},
                {"name":"confirm", "type":"boolean", "options":[], "required":true}
            ],
            "required": ["confirm"]
        }))
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let mut card = Card {
            session: DiscussSessionId::new(),
            id: &id,
            schema: &schema,
        };
        assert_eq!(questions(&schema).len(), 2);
        assert!(answer(&mut card, Kind::SingleChoice, "mirror").is_none());
        assert_eq!(card.step(), 1);
        back(&mut card);
        assert!(answer(&mut card, Kind::Text, "attach").is_none());
        let input = answer(&mut card, Kind::Boolean, "true").unwrap();
        assert!(matches!(input.answer, DiscussElicitationAnswer::Accept { content }
            if content == json!({"docs_custom":"attach", "confirm":true})));

        schema.fields.pop();
        schema.required.clear();
        let mut single = Card {
            session: DiscussSessionId::new(),
            id: &id,
            schema: &schema,
        };
        let input = answer(&mut single, Kind::SingleChoice, "mirror").unwrap();
        assert!(matches!(input.answer, DiscussElicitationAnswer::Accept { content }
            if content == json!({"docs":"mirror"})));
    }
}
