use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::Arc,
};

use corv::{
    AnswerElicitationInput, AnswerPermissionInput, CancelElicitationInput, DiscussElicitationAnswer,
    DiscussElicitationClassification, DiscussPermissionOption, DiscussRestrictedFormField,
    DiscussRestrictedFormFieldType, DiscussRestrictedFormSchema, DiscussSessionId, DiscussStreamEvent,
    ElicitationRequestId, PermissionRequestId,
};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, IntoElement, KeyDownEvent,
    ParentElement as _, Render, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    input::{InputEvent, Textarea, TextareaState},
    radio::Radio,
    switch::Switch,
};
use serde_json::{Map, Number, Value};
use tokio::runtime::Handle;

use hermes::{BridgeError, DiscussBridge};

use {crate::components::Button, crate::labels::chat as labels};

/// One retained actionable request, projected without reparsing provider JSON.
#[derive(Clone)]
enum PendingRequestCard {
    Permission {
        session_id: DiscussSessionId,
        request_id: PermissionRequestId,
        event: Arc<DiscussStreamEvent>,
    },
    Elicitation {
        session_id: DiscussSessionId,
        request_id: ElicitationRequestId,
        event: Arc<DiscussStreamEvent>,
    },
}

impl PendingRequestCard {
    fn from_pending(session_id: DiscussSessionId, pending: &[Arc<DiscussStreamEvent>]) -> Vec<Self> {
        pending
            .iter()
            .filter_map(|event| match event.as_ref() {
                DiscussStreamEvent::PermissionRequested {
                    discuss_session_id,
                    permission_request_id,
                    ..
                } if *discuss_session_id == session_id => Some(Self::Permission {
                    session_id: *discuss_session_id,
                    request_id: *permission_request_id,
                    event: Arc::clone(event),
                }),
                DiscussStreamEvent::ElicitationRequested {
                    discuss_session_id,
                    elicitation_request_id,
                    ..
                } if *discuss_session_id == session_id => Some(Self::Elicitation {
                    session_id: *discuss_session_id,
                    request_id: *elicitation_request_id,
                    event: Arc::clone(event),
                }),
                _ => None,
            })
            .collect()
    }

    fn event(&self) -> &Arc<DiscussStreamEvent> {
        match self {
            Self::Permission { event, .. } | Self::Elicitation { event, .. } => event,
        }
    }

    fn restricted_schema(&self) -> Option<&DiscussRestrictedFormSchema> {
        let Self::Elicitation { event, .. } = self else {
            return None;
        };
        let DiscussStreamEvent::ElicitationRequested { payload, .. } = event.as_ref() else {
            return None;
        };
        match &payload.classification {
            DiscussElicitationClassification::RestrictedForm { schema } => Some(schema),
            DiscussElicitationClassification::FormFallback { .. }
            | DiscussElicitationClassification::UrlDeferred
            | DiscussElicitationClassification::OtherRawFallback { .. } => None,
        }
    }

    fn answer_permission(&self, option: DiscussPermissionOption) -> Option<AnswerPermissionInput> {
        if let DiscussPermissionOption::Select { option_id } = &option
            && !self.is_offered_permission_option(option_id)
        {
            return None;
        }
        match self {
            Self::Permission {
                session_id, request_id, ..
            } => Some(AnswerPermissionInput {
                discuss_session_id: *session_id,
                permission_request_id: *request_id,
                option,
            }),
            Self::Elicitation { .. } => None,
        }
    }

    fn answer_elicitation(&self, answer: DiscussElicitationAnswer) -> Option<AnswerElicitationInput> {
        match self {
            Self::Elicitation {
                session_id, request_id, ..
            } => Some(AnswerElicitationInput {
                discuss_session_id: *session_id,
                elicitation_request_id: *request_id,
                answer,
            }),
            Self::Permission { .. } => None,
        }
    }

    fn cancel_elicitation(&self) -> Option<CancelElicitationInput> {
        match self {
            Self::Elicitation {
                session_id, request_id, ..
            } => Some(CancelElicitationInput {
                discuss_session_id: *session_id,
                elicitation_request_id: *request_id,
            }),
            Self::Permission { .. } => None,
        }
    }

    fn key(&self) -> RequestKey {
        match self {
            Self::Permission {
                session_id, request_id, ..
            } => RequestKey::Permission {
                session_id: *session_id,
                request_id: *request_id,
            },
            Self::Elicitation {
                session_id, request_id, ..
            } => RequestKey::Elicitation {
                session_id: *session_id,
                request_id: *request_id,
            },
        }
    }

    fn is_offered_permission_option(&self, option_id: &str) -> bool {
        let Self::Permission { event, .. } = self else {
            return false;
        };
        let DiscussStreamEvent::PermissionRequested { payload, .. } = event.as_ref() else {
            return false;
        };
        payload
            .options
            .iter()
            .any(|option| option.option_id.to_string() == option_id)
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) enum RequestKey {
    Permission {
        session_id: DiscussSessionId,
        request_id: PermissionRequestId,
    },
    Elicitation {
        session_id: DiscussSessionId,
        request_id: ElicitationRequestId,
    },
}

impl RequestKey {
    pub(super) fn session_id(&self) -> DiscussSessionId {
        match self {
            Self::Permission { session_id, .. } | Self::Elicitation { session_id, .. } => *session_id,
        }
    }

    fn control_id(&self, control: &str, field_index: Option<usize>, option_index: Option<usize>) -> String {
        match self {
            Self::Permission { session_id, request_id } => {
                labels::request_control_id(session_id, request_id, "permission", control, field_index, option_index)
            }
            Self::Elicitation { session_id, request_id } => labels::request_control_id(
                session_id,
                request_id,
                "elicitation",
                control,
                field_index,
                option_index,
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum RequestsEvent {
    /// The bridge acknowledged an explicit response and removed this canonical pending ID.
    Acknowledged {
        session_id: DiscussSessionId,
        focus: FocusHandle,
    },
}

enum FieldControl {
    /// A free-text answer: one line that grows to seven as the answer wraps; Enter still advances.
    Text(Entity<TextareaState>),
    Select {
        value: Option<String>,
    },
    Boolean {
        value: bool,
        touched: bool,
    },
    Multiple {
        values: Vec<String>,
        touched: bool,
    },
    Unsupported,
}

struct RequestField {
    definition: DiscussRestrictedFormField,
    required: bool,
    supported: bool,
    control: FieldControl,
    error: Option<&'static str>,
}

enum RequestStatus {
    Ready,
    Submitting,
    Failed(RequestFailure),
}

enum RequestFailure {
    Bridge(Arc<BridgeError>),
    Task,
}

/// One question of a form: a field, plus its free-text companion when the provider sent one.
#[derive(Clone, Copy)]
struct Step {
    field: usize,
    other: Option<usize>,
}

struct RequestCardState {
    card: PendingRequestCard,
    fields: Vec<RequestField>,
    schema_supported: bool,
    status: RequestStatus,
    steps: Vec<Step>,
    step: usize,
    /// Select fields whose "Something else" row is chosen instead of an offered option.
    other_chosen: HashSet<usize>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl RequestCardState {
    fn new(card: PendingRequestCard, window: &mut Window, cx: &mut Context<RequestsView>) -> Self {
        let key = card.key();
        let schema = card.restricted_schema();
        let mut subscriptions = Vec::new();
        let (fields, schema_supported) = if let Some(schema) = schema {
            let mut fields_supported = true;
            let fields = schema
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    let required = field.required || schema.required.iter().any(|name| name == &field.name);
                    let field_state = RequestField::new(field, required, &key, index, window, cx, &mut subscriptions);
                    fields_supported &= field_state.supported;
                    field_state
                })
                .collect::<Vec<_>>();
            let represented_required = schema.required.iter().all(|name| {
                schema
                    .fields
                    .iter()
                    .any(|field| field.name.as_str() == name.as_str())
            });
            let unique_fields = schema.fields.iter().enumerate().all(|(index, field)| {
                schema.fields[..index]
                    .iter()
                    .all(|earlier| earlier.name != field.name)
            });
            (fields, fields_supported && represented_required && unique_fields)
        } else {
            (Vec::new(), false)
        };

        let steps = form_steps(&fields);
        Self {
            card,
            fields,
            schema_supported,
            status: RequestStatus::Ready,
            steps,
            step: 0,
            other_chosen: HashSet::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
            _task: None,
        }
    }

    fn current(&self) -> Option<Step> {
        self.steps.get(self.step).copied()
    }

    fn last_step(&self) -> bool {
        self.step + 1 >= self.steps.len()
    }

    /// Choices on the current step: offered options, then the free-text row when it has a companion.
    fn choice_count(&self) -> usize {
        let Some(step) = self.current() else {
            return 0;
        };
        match &self.fields[step.field].control {
            FieldControl::Select { .. } | FieldControl::Multiple { .. } => {
                self.fields[step.field].definition.options.len() + usize::from(step.other.is_some())
            }
            _ => 0,
        }
    }

    fn companion_primary(&self, field: usize) -> Option<usize> {
        self.steps
            .iter()
            .find(|step| step.other == Some(field))
            .map(|step| step.field)
    }

    fn busy(&self) -> bool {
        matches!(&self.status, RequestStatus::Submitting)
    }

    fn supported(&self) -> bool {
        self.schema_supported && self.fields.iter().all(|field| field.supported)
    }
}

/// Groups each `<name>_custom` free-text field with the choice field `<name>` it answers for.
fn form_steps(fields: &[RequestField]) -> Vec<Step> {
    let companion = |primary: &RequestField| {
        fields.iter().position(|candidate| {
            !primary.definition.options.is_empty()
                && candidate.definition.options.is_empty()
                && candidate
                    .definition
                    .name
                    .strip_suffix("_custom")
                    .is_some_and(|name| name == primary.definition.name)
        })
    };
    let companions = fields.iter().filter_map(companion).collect::<HashSet<_>>();
    fields
        .iter()
        .enumerate()
        .filter(|(index, _)| !companions.contains(index))
        .map(|(index, field)| Step {
            field: index,
            other: companion(field),
        })
        .collect()
}

impl RequestField {
    fn new(
        definition: &DiscussRestrictedFormField,
        required: bool,
        key: &RequestKey,
        field_index: usize,
        window: &mut Window,
        cx: &mut Context<RequestsView>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Self {
        let mut field = Self {
            definition: definition.clone(),
            required,
            supported: true,
            control: FieldControl::Unsupported,
            error: None,
        };
        let unique_options = definition
            .options
            .iter()
            .enumerate()
            .all(|(index, option)| {
                definition.options[..index]
                    .iter()
                    .all(|earlier| earlier.value != option.value)
            });
        let valid_range = definition
            .min
            .zip(definition.max)
            .is_none_or(|(minimum, maximum)| minimum <= maximum);
        if !unique_options || !valid_range {
            field.supported = false;
            return field;
        }
        let default = definition.default.as_ref();
        field.control = match definition.field_type {
            DiscussRestrictedFormFieldType::String if definition.pattern.is_some() => {
                field.supported = false;
                FieldControl::Unsupported
            }
            DiscussRestrictedFormFieldType::String if definition.options.is_empty() => {
                let default = default.and_then(Value::as_str).map(str::to_owned);
                if definition.default.is_some() && default.is_none() {
                    field.supported = false;
                    FieldControl::Unsupported
                } else {
                    let initial = default.unwrap_or_default();
                    let input = cx.new(|cx| {
                        let mut state = TextareaState::new(window, cx)
                            .auto_grow(1, 7)
                            .submit_on_enter(true);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        if let Some(description) = &definition.description {
                            state = state.placeholder(description.clone());
                        }
                        state
                    });
                    let field_key = key.clone();
                    subscriptions.push(cx.subscribe(&input, move |this, _, event, cx| match event {
                        InputEvent::Change => this.text_changed(&field_key, field_index, cx),
                        InputEvent::PressEnter { shift: false, .. } => this.advance(&field_key, cx),
                        _ => {}
                    }));
                    FieldControl::Text(input)
                }
            }
            DiscussRestrictedFormFieldType::String => {
                let default = default.and_then(Value::as_str).map(str::to_owned);
                let offered = default.as_ref().is_none_or(|value| {
                    definition
                        .options
                        .iter()
                        .any(|option| &option.value == value)
                });
                if offered {
                    FieldControl::Select { value: default }
                } else {
                    field.supported = false;
                    FieldControl::Unsupported
                }
            }
            DiscussRestrictedFormFieldType::Number | DiscussRestrictedFormFieldType::Integer
                if definition.options.is_empty() && definition.pattern.is_none() =>
            {
                let default = default.and_then(Value::as_number).map(Number::to_string);
                if definition.default.is_some() && default.is_none() {
                    field.supported = false;
                    FieldControl::Unsupported
                } else {
                    let initial = default.unwrap_or_default();
                    let input = cx.new(|cx| {
                        let mut state = TextareaState::new(window, cx)
                            .auto_grow(1, 7)
                            .submit_on_enter(true);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        if let Some(description) = &definition.description {
                            state = state.placeholder(description.clone());
                        }
                        state
                    });
                    let field_key = key.clone();
                    subscriptions.push(cx.subscribe(&input, move |this, _, event, cx| match event {
                        InputEvent::Change => this.text_changed(&field_key, field_index, cx),
                        InputEvent::PressEnter { shift: false, .. } => this.advance(&field_key, cx),
                        _ => {}
                    }));
                    FieldControl::Text(input)
                }
            }
            DiscussRestrictedFormFieldType::Boolean
                if definition.options.is_empty()
                    && definition.pattern.is_none()
                    && definition.min.is_none()
                    && definition.max.is_none() =>
            {
                let default = default.and_then(Value::as_bool);
                if definition.default.is_some() && default.is_none() {
                    field.supported = false;
                    FieldControl::Unsupported
                } else {
                    FieldControl::Boolean {
                        value: default.unwrap_or(false),
                        touched: default.is_some(),
                    }
                }
            }
            DiscussRestrictedFormFieldType::Array if !definition.options.is_empty() && definition.pattern.is_none() => {
                let values = match default {
                    None => Some(Vec::new()),
                    Some(Value::Array(values)) => values
                        .iter()
                        .map(Value::as_str)
                        .collect::<Option<Vec<_>>>()
                        .map(|values| values.into_iter().map(str::to_owned).collect::<Vec<_>>()),
                    Some(_) => None,
                };
                let valid_values = values.as_ref().is_some_and(|values| {
                    values.iter().all(|value| {
                        definition
                            .options
                            .iter()
                            .any(|option| &option.value == value)
                    })
                });
                if values.is_none() || !valid_values {
                    field.supported = false;
                    FieldControl::Unsupported
                } else {
                    FieldControl::Multiple {
                        values: values.unwrap_or_default(),
                        touched: default.is_some(),
                    }
                }
            }
            DiscussRestrictedFormFieldType::Boolean | DiscussRestrictedFormFieldType::Array => {
                field.supported = false;
                FieldControl::Unsupported
            }
            _ => {
                field.supported = false;
                FieldControl::Unsupported
            }
        };
        field
    }

    fn value(&self, cx: &Context<RequestsView>) -> Result<Option<Value>, &'static str> {
        let value = match &self.control {
            FieldControl::Text(input) => input.read(cx).value().to_string(),
            FieldControl::Select { value, .. } => {
                let Some(value) = value.as_ref() else {
                    return self.required_error();
                };
                return self.validate_string_value(value.clone());
            }
            FieldControl::Boolean { value, touched } => {
                return if self.required || *touched {
                    Ok(Some(Value::Bool(*value)))
                } else {
                    Ok(None)
                };
            }
            FieldControl::Multiple { values, touched } => {
                let ordered = self
                    .definition
                    .options
                    .iter()
                    .filter(|option| values.contains(&option.value))
                    .map(|option| Value::String(option.value.clone()))
                    .collect::<Vec<_>>();
                if ordered.is_empty() && !touched && !self.required {
                    return Ok(None);
                }
                if !self.validate_range(ordered.len() as f64) {
                    return Err(labels::REQUEST_VALUE_OUT_OF_RANGE);
                }
                return Ok(Some(Value::Array(ordered)));
            }
            FieldControl::Unsupported => return Err(labels::REQUEST_UNSUPPORTED_FIELD),
        };

        if value.is_empty() {
            return self.required_error();
        }
        match self.definition.field_type {
            DiscussRestrictedFormFieldType::String => self.validate_string_value(value),
            DiscussRestrictedFormFieldType::Number => {
                let number = Number::from_str(&value).map_err(|_| labels::REQUEST_INVALID_NUMBER)?;
                let numeric = number.as_f64().ok_or(labels::REQUEST_INVALID_NUMBER)?;
                if !self.validate_range(numeric) {
                    return Err(labels::REQUEST_VALUE_OUT_OF_RANGE);
                }
                Ok(Some(Value::Number(number)))
            }
            DiscussRestrictedFormFieldType::Integer => {
                let number = Number::from_str(&value).map_err(|_| labels::REQUEST_INVALID_INTEGER)?;
                if number.as_i64().is_none()
                    && number.as_u64().is_none()
                    && number.as_f64().is_none_or(|value| value.fract() != 0.0)
                {
                    return Err(labels::REQUEST_INVALID_INTEGER);
                }
                let numeric = number.as_f64().ok_or(labels::REQUEST_INVALID_INTEGER)?;
                if !self.validate_range(numeric) {
                    return Err(labels::REQUEST_VALUE_OUT_OF_RANGE);
                }
                Ok(Some(Value::Number(number)))
            }
            DiscussRestrictedFormFieldType::Boolean | DiscussRestrictedFormFieldType::Array => {
                Err(labels::REQUEST_UNSUPPORTED_FIELD)
            }
        }
    }

    fn validate_string_value(&self, value: String) -> Result<Option<Value>, &'static str> {
        let length = value.chars().count() as f64;
        if !self.validate_range(length) {
            return Err(labels::REQUEST_VALUE_OUT_OF_RANGE);
        }
        Ok(Some(Value::String(value)))
    }

    fn validate_range(&self, value: f64) -> bool {
        self.definition.min.is_none_or(|minimum| value >= minimum)
            && self.definition.max.is_none_or(|maximum| value <= maximum)
    }

    fn required_error(&self) -> Result<Option<Value>, &'static str> {
        if self.required {
            Err(labels::REQUEST_REQUIRED_VALUE)
        } else {
            Ok(None)
        }
    }
}

enum RequestOperation {
    Permission(AnswerPermissionInput),
    Elicitation(AnswerElicitationInput),
    Cancel(CancelElicitationInput),
}

async fn dispatch_request(bridge: DiscussBridge, operation: RequestOperation) -> Result<(), BridgeError> {
    match operation {
        RequestOperation::Permission(input) => bridge.answer_permission(input).await,
        RequestOperation::Elicitation(input) => bridge.answer_elicitation(input).await,
        RequestOperation::Cancel(input) => bridge.cancel_elicitation(input).await,
    }
}

/// Retains actionable cards from the bridge snapshot and owns each response task until acknowledgement.
pub(super) struct RequestsView {
    bridge: DiscussBridge,
    runtime: Handle,
    cards: HashMap<RequestKey, RequestCardState>,
    order: Vec<RequestKey>,
}

impl EventEmitter<RequestsEvent> for RequestsView {}

impl RequestsView {
    /// Retains only actionable requests for the selected canonical bridge session.
    pub(super) fn new(
        bridge: DiscussBridge,
        runtime: Handle,
        session_id: Option<DiscussSessionId>,
        pending: &[Arc<DiscussStreamEvent>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            bridge,
            runtime,
            cards: HashMap::new(),
            order: Vec::new(),
        };
        view.update_pending(session_id, pending, window, cx);
        view
    }

    /// Reconciles only the selected session's retained bridge events; history and view lifetime do not own requests.
    pub(super) fn update_pending(
        &mut self,
        session_id: Option<DiscussSessionId>,
        pending: &[Arc<DiscussStreamEvent>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending_cards = match session_id {
            Some(session_id) => PendingRequestCard::from_pending(session_id, pending),
            None => Vec::new(),
        };
        let pending_keys = pending_cards
            .iter()
            .map(PendingRequestCard::key)
            .collect::<HashSet<_>>();
        if let Some(session_id) = session_id {
            // Hermes can remove the pending entry before the response task delivers its acknowledgement.
            self.cards
                .retain(|key, card| key.session_id() != session_id || pending_keys.contains(key) || card.busy());
        }
        let mut order = Vec::with_capacity(pending_cards.len());
        for card in pending_cards {
            let key = card.key();
            let state = if let Some(mut state) = self.cards.remove(&key) {
                state.card = card;
                state
            } else {
                // A new question takes keyboard focus so its number keys and Enter work at once.
                let state = RequestCardState::new(card, window, cx);
                window.focus(&state.focus, cx);
                state
            };
            order.push(key.clone());
            self.cards.insert(key, state);
        }
        self.order = order;
        cx.notify();
    }

    fn clear_field_error(&mut self, key: &RequestKey, field_index: usize, cx: &mut Context<Self>) {
        if let Some(card) = self.cards.get_mut(key) {
            if let Some(field) = card.fields.get_mut(field_index) {
                field.error = None;
            }
            if matches!(&card.status, RequestStatus::Failed(_)) {
                card.status = RequestStatus::Ready;
            }
            cx.notify();
        }
    }

    /// Typing into a choice's free-text companion chooses "Something else" for that question.
    fn text_changed(&mut self, key: &RequestKey, field_index: usize, cx: &mut Context<Self>) {
        if let Some(card) = self.cards.get_mut(key)
            && let Some(primary) = card.companion_primary(field_index)
            && let FieldControl::Text(input) = &card.fields[field_index].control
            && !input.read(cx).value().is_empty()
        {
            card.other_chosen.insert(primary);
            if let FieldControl::Select { value } = &mut card.fields[primary].control {
                *value = None;
            }
        }
        self.clear_field_error(key, field_index, cx);
    }

    /// Picks choice `choice` on the current step: an offered option, or the free-text row after them.
    fn choose(&mut self, key: &RequestKey, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get_mut(key) else {
            return;
        };
        let Some(step) = card.current() else {
            return;
        };
        if card.busy() || choice >= card.choice_count() {
            return;
        }
        let options = card.fields[step.field].definition.options.clone();
        match (&mut card.fields[step.field].control, options.get(choice)) {
            (FieldControl::Select { value }, Some(option)) => {
                *value = Some(option.value.clone());
                card.other_chosen.remove(&step.field);
            }
            (FieldControl::Select { value }, None) => {
                *value = None;
                card.other_chosen.insert(step.field);
                if let Some(other) = step.other
                    && let FieldControl::Text(input) = &card.fields[other].control
                {
                    let focus = input.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            (FieldControl::Multiple { values, touched }, Some(option)) => {
                if !values.contains(&option.value) {
                    values.push(option.value.clone());
                } else {
                    values.retain(|value| value != &option.value);
                }
                *touched = true;
            }
            _ => {}
        }
        card.fields[step.field].error = None;
        if matches!(&card.status, RequestStatus::Failed(_)) {
            card.status = RequestStatus::Ready;
        }
        cx.notify();
    }

    /// Next question, or submit on the last one.
    fn advance(&mut self, key: &RequestKey, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get_mut(key) else {
            return;
        };
        if card.last_step() {
            self.submit_elicitation(key, cx);
        } else {
            card.step += 1;
            cx.notify();
        }
    }

    fn back(&mut self, key: &RequestKey, cx: &mut Context<Self>) {
        if let Some(card) = self.cards.get_mut(key) {
            card.step = card.step.saturating_sub(1);
            cx.notify();
        }
    }

    fn handle_card_key(&mut self, key: &RequestKey, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get(key) else {
            return;
        };
        if !card.focus.is_focused(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "enter" => self.advance(key, cx),
            digit => {
                if let Ok(number) = digit.parse::<usize>()
                    && number >= 1
                {
                    self.choose(key, number - 1, window, cx);
                }
            }
        }
    }

    fn update_boolean(&mut self, key: &RequestKey, field_index: usize, value: bool, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get_mut(key) else {
            return;
        };
        let Some(field) = card.fields.get_mut(field_index) else {
            return;
        };
        if let FieldControl::Boolean {
            value: checked,
            touched,
        } = &mut field.control
        {
            *checked = value;
            *touched = true;
            field.error = None;
            if matches!(&card.status, RequestStatus::Failed(_)) {
                card.status = RequestStatus::Ready;
            }
            cx.notify();
        }
    }

    fn submit_elicitation(&mut self, key: &RequestKey, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get_mut(key) else {
            return;
        };
        if !card.supported() || card.busy() {
            return;
        }
        let mut content = Map::new();
        let mut first_invalid = None;
        let other_chosen = card.other_chosen.clone();
        let companions = card
            .steps
            .iter()
            .filter_map(|step| step.other.map(|other| (other, step.field)))
            .collect::<HashMap<_, _>>();
        for (index, field) in card.fields.iter_mut().enumerate() {
            // A companion answers only when its question chose "Something else"; the choice then stays unset.
            if companions
                .get(&index)
                .is_some_and(|primary| !other_chosen.contains(primary))
                || other_chosen.contains(&index)
            {
                continue;
            }
            match field.value(cx) {
                Ok(Some(value)) => {
                    content.insert(field.definition.name.clone(), value);
                }
                Ok(None) => {}
                Err(error) => {
                    field.error = Some(error);
                    first_invalid.get_or_insert(index);
                }
            }
        }
        if let Some(invalid) = first_invalid {
            let owner = companions.get(&invalid).copied().unwrap_or(invalid);
            if let Some(step) = card.steps.iter().position(|step| step.field == owner) {
                card.step = step;
            }
            cx.notify();
            return;
        }
        let Some(input) = card
            .card
            .answer_elicitation(DiscussElicitationAnswer::Accept {
                content: Value::Object(content),
            })
        else {
            return;
        };
        self.start_request(key.clone(), RequestOperation::Elicitation(input), cx);
    }

    fn answer_permission(&mut self, key: &RequestKey, option_id: Option<String>, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get(key) else {
            return;
        };
        if card.busy() {
            return;
        }
        let option = if let Some(option_id) = option_id {
            if !card.card.is_offered_permission_option(&option_id) {
                return;
            }
            DiscussPermissionOption::Select { option_id }
        } else {
            DiscussPermissionOption::Cancel
        };
        if let Some(input) = card.card.answer_permission(option) {
            self.start_request(key.clone(), RequestOperation::Permission(input), cx);
        }
    }

    fn answer_elicitation(&mut self, key: &RequestKey, answer: DiscussElicitationAnswer, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get(key) else {
            return;
        };
        if card.busy() {
            return;
        }
        if let Some(input) = card.card.answer_elicitation(answer) {
            self.start_request(key.clone(), RequestOperation::Elicitation(input), cx);
        }
    }

    fn cancel_elicitation(&mut self, key: &RequestKey, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get(key) else {
            return;
        };
        if card.busy() {
            return;
        }
        if let Some(input) = card.card.cancel_elicitation() {
            self.start_request(key.clone(), RequestOperation::Cancel(input), cx);
        }
    }

    fn start_request(&mut self, key: RequestKey, operation: RequestOperation, cx: &mut Context<Self>) {
        let Some(card) = self.cards.get_mut(&key) else {
            return;
        };
        if card.busy() {
            return;
        }
        card.status = RequestStatus::Submitting;
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let task_key = key.clone();
        let task = cx.spawn(async move |view, cx| {
            let result = runtime.spawn(dispatch_request(bridge, operation)).await;
            let result = match result {
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(RequestFailure::Bridge(Arc::new(error))),
                Err(_) => {
                    tracing::error!("Discuss request task terminated before acknowledgement");
                    Err(RequestFailure::Task)
                }
            };
            if let Err(error) = view.update(cx, |this, cx| this.finish_request(task_key, result, cx)) {
                tracing::debug!(%error, "Request card was detached before its acknowledgement update");
            }
        });
        if let Some(card) = self.cards.get_mut(&key) {
            card._task = Some(task);
        }
        cx.notify();
    }

    fn finish_request(&mut self, key: RequestKey, result: Result<(), RequestFailure>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                let card = self.cards.remove(&key);
                self.order.retain(|candidate| candidate != &key);
                if let Some(card) = card {
                    cx.emit(RequestsEvent::Acknowledged {
                        session_id: key.session_id(),
                        focus: card.focus,
                    });
                }
            }
            Err(error) => {
                if let Some(card) = self.cards.get_mut(&key) {
                    card._task = None;
                    card.status = RequestStatus::Failed(error);
                }
            }
        }
        cx.notify();
    }

    /// The current question: its text, any constraints, and its control.
    fn render_step(
        &self,
        key: &RequestKey,
        state: &RequestCardState,
        message: &str,
        step: Step,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, primary, selection, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.selection,
            theme.danger,
        );
        let busy = state.busy();
        let field = &state.fields[step.field];
        let definition = &field.definition;
        let question = definition
            .description
            .clone()
            .or_else(|| (!message.is_empty()).then(|| message.to_owned()))
            .or_else(|| definition.title.clone())
            .unwrap_or_else(|| definition.name.clone());
        let mut body = div().flex().flex_col().gap(px(12.0));
        if state.steps.len() == 1
            && let Some(title) = &definition.title
            && title != &question
        {
            body = body.child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title.clone()),
            );
        }
        body = body.child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::MEDIUM)
                .child(question.clone()),
        );
        let mut notes = Vec::new();
        if field.required {
            notes.push(labels::REQUEST_REQUIRED_MARKER.to_owned());
        }
        if let Some(pattern) = &definition.pattern {
            notes.push(labels::request_field_pattern(pattern));
        }
        if let Some(minimum) = definition.min {
            notes.push(labels::request_field_minimum(minimum));
        }
        if let Some(maximum) = definition.max {
            notes.push(labels::request_field_maximum(maximum));
        }
        if !notes.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .gap_3()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .children(notes),
            );
        }
        let row = |id: String, selected: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(12.0))
                .min_h(px(40.0))
                .px(px(12.0))
                .border_1()
                .rounded(px(2.0))
                .cursor_pointer()
                .border_color(if selected { primary } else { border })
                .when(selected, |row| row.bg(selection))
        };
        let control = match &field.control {
            FieldControl::Select { .. } | FieldControl::Multiple { .. } if !definition.options.is_empty() => {
                let multiple = matches!(field.control, FieldControl::Multiple { .. });
                let mut list = div().flex().flex_col().gap(px(6.0));
                for (index, option) in definition.options.iter().enumerate() {
                    let selected = match &field.control {
                        FieldControl::Select { value } => value.as_deref() == Some(option.value.as_str()),
                        FieldControl::Multiple { values, .. } => values.contains(&option.value),
                        _ => false,
                    };
                    let title = option.title.clone().unwrap_or_else(|| option.value.clone());
                    let mark = if multiple {
                        Checkbox::new(key.control_id("mark", Some(step.field), Some(index)))
                            .checked(selected)
                            .into_any_element()
                    } else {
                        Radio::new(key.control_id("mark", Some(step.field), Some(index)))
                            .checked(selected)
                            .into_any_element()
                    };
                    let card_key = key.clone();
                    list = list.child(
                        row(key.control_id("option", Some(step.field), Some(index)), selected)
                            .child(mark)
                            .child(
                                div()
                                    .w(px(180.0))
                                    .flex_shrink_0()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .children(option.description.clone().map(|description| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .py(px(10.0))
                                    .text_size(px(13.0))
                                    .text_color(muted)
                                    .child(description)
                            }))
                            .when(!busy, |row| {
                                row.on_click(
                                    cx.listener(move |this, _, window, cx| this.choose(&card_key, index, window, cx)),
                                )
                            }),
                    );
                }
                if let Some(other) = step.other
                    && let FieldControl::Text(input) = &state.fields[other].control
                {
                    let chosen = state.other_chosen.contains(&step.field);
                    let card_key = key.clone();
                    let choice = definition.options.len();
                    list = list.child(
                        row(key.control_id("other", Some(step.field), None), chosen)
                            .child(Radio::new(key.control_id("other-mark", Some(step.field), None)).checked(chosen))
                            .child(
                                div()
                                    .w(px(180.0))
                                    .flex_shrink_0()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(labels::QUESTION_OTHER),
                            )
                            .child(
                                div().flex_1().min_w_0().py(px(4.0)).child(
                                    Textarea::new(input)
                                        .accessibility_id(key.control_id("input", Some(other), None))
                                        .aria_label(labels::QUESTION_OTHER)
                                        .disabled(busy),
                                ),
                            )
                            .when(!busy, |row| {
                                row.on_click(
                                    cx.listener(move |this, _, window, cx| this.choose(&card_key, choice, window, cx)),
                                )
                            }),
                    );
                }
                list.into_any_element()
            }
            FieldControl::Text(input) => Textarea::new(input)
                .accessibility_id(key.control_id("input", Some(step.field), None))
                .aria_label(question)
                .disabled(busy)
                .into_any_element(),
            FieldControl::Boolean { value, .. } => {
                let card_key = key.clone();
                let index = step.field;
                Switch::new(key.control_id("boolean", Some(index), None))
                    .label(
                        definition
                            .title
                            .clone()
                            .unwrap_or_else(|| definition.name.clone()),
                    )
                    .checked(*value)
                    .disabled(busy)
                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                        this.update_boolean(&card_key, index, *checked, cx);
                    }))
                    .into_any_element()
            }
            _ => div()
                .text_size(px(13.0))
                .text_color(muted)
                .child(labels::REQUEST_UNSUPPORTED_FIELD)
                .into_any_element(),
        };
        body = body.child(control);
        let errors = [Some(step.field), step.other]
            .into_iter()
            .flatten()
            .filter_map(|index| state.fields[index].error);
        body.children(errors.map(|error| div().text_size(px(12.0)).text_color(danger).child(error)))
            .into_any_element()
    }

    fn render_card(
        &self,
        key: &RequestKey,
        state: &RequestCardState,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, primary, background, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.background,
            theme.danger,
        );
        let busy = state.busy();
        let card_key = key.clone();
        let mut card = div()
            .id(key.control_id("card", None, None))
            .track_focus(&state.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.handle_card_key(&card_key, event, window, cx)
            }))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .p(px(16.0))
            .border_1()
            .border_color(border)
            .rounded(px(4.0))
            .bg(background);
        let button = |control: &str| Button::new(key.control_id(control, None, None)).disabled(busy);
        let listener = |action: fn(&mut Self, &RequestKey, &mut Context<Self>)| {
            let key = key.clone();
            cx.listener(move |this: &mut Self, _, _, cx| action(this, &key, cx))
        };
        let mut left = div().flex().items_center().gap(px(12.0));
        let mut right = div().flex().items_center().gap(px(8.0));
        let wrap_actions = matches!(state.card.event().as_ref(), DiscussStreamEvent::PermissionRequested { .. });
        match state.card.event().as_ref() {
            DiscussStreamEvent::PermissionRequested { payload, .. } => {
                let question = labels::request_tool_details(
                    payload.tool_call.fields.title.as_deref(),
                    payload.tool_call.fields.name.as_deref(),
                )
                .unwrap_or_else(|| labels::PERMISSION_REQUEST.to_owned());
                card = card.child(
                    div()
                        .id(key.control_id("tool-details", None, None))
                        .max_h((window.viewport_size().height * 0.25).min(px(160.0)))
                        .overflow_y_scroll()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(question),
                );
                if payload.options.is_empty() {
                    card = card.child(
                        div()
                            .text_size(px(13.0))
                            .text_color(muted)
                            .child(labels::REQUEST_NO_PERMISSION_OPTIONS),
                    );
                }
                right = right.child(
                    button("cancel")
                        .text()
                        .label(labels::REQUEST_CANCEL)
                        .on_click(cx.listener({
                            let key = key.clone();
                            move |this, _, _, cx| this.answer_permission(&key, None, cx)
                        })),
                );
                for (option_index, option) in payload.options.iter().enumerate() {
                    let option_id = option.option_id.to_string();
                    let key = key.clone();
                    let choice =
                        Button::new(key.control_id("option", None, Some(option_index)))
                            .label(option.name.clone())
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.answer_permission(&key, Some(option_id.clone()), cx)
                            }));
                    right = right.child(if option_index == 0 {
                        choice.primary()
                    } else {
                        choice.outline()
                    });
                }
            }
            DiscussStreamEvent::ElicitationRequested { payload, .. } => {
                match state.current().filter(|_| state.supported()) {
                    Some(step) => card = card.child(self.render_step(key, state, &payload.message, step, cx)),
                    None => {
                        card = card
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(payload.message.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(muted)
                                    .child(labels::REQUEST_UNSUPPORTED_FORM),
                            )
                    }
                }
                if state.steps.len() > 1 {
                    let dots = (0..state.steps.len()).map(|index| {
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(if index == state.step { primary } else { border })
                    });
                    left = left.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(labels::question_progress(state.step + 1, state.steps.len()))
                            .children(dots),
                    );
                }
                left = left.child(
                    button("cancel")
                        .text()
                        .label(labels::REQUEST_CANCEL)
                        .on_click(listener(Self::cancel_elicitation)),
                );
                let choices = state.choice_count();
                if choices > 0 {
                    left = left.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(labels::question_keys_hint(choices.min(9))),
                    );
                }
                if state.supported() {
                    if state.step > 0 {
                        right = right.child(
                            button("back")
                                .outline()
                                .label(labels::QUESTION_BACK)
                                .on_click(listener(Self::back)),
                        );
                    }
                    let decline_key = key.clone();
                    right = right
                        .child(
                            button("decline")
                                .outline()
                                .label(labels::REQUEST_DECLINE)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.answer_elicitation(&decline_key, DiscussElicitationAnswer::Decline, cx)
                                })),
                        )
                        .child(
                            button("submit")
                                .primary()
                                .label(if state.last_step() {
                                    labels::REQUEST_SUBMIT
                                } else {
                                    labels::QUESTION_NEXT
                                })
                                .on_click(listener(Self::advance)),
                        );
                }
            }
            _ => return div().into_any_element(),
        }
        let status = match &state.status {
            RequestStatus::Ready => None,
            RequestStatus::Submitting => Some((labels::REQUEST_SUBMITTING.to_owned(), muted)),
            RequestStatus::Failed(RequestFailure::Bridge(error)) => {
                Some((labels::request_action_failed(&error.to_string()), danger))
            }
            RequestStatus::Failed(RequestFailure::Task) => Some((labels::REQUEST_ACTION_FAILED.to_owned(), danger)),
        };
        let actions = if wrap_actions {
            right.flex_wrap()
        } else {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(left)
                .child(right)
        };
        card.children(status.map(|(text, color)| div().text_size(px(12.0)).text_color(color).child(text)))
            .child(actions)
            .into_any_element()
    }
}

impl Render for RequestsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut cards = div().flex().flex_col().gap_3();
        for key in &self.order {
            if let Some(state) = self.cards.get(key) {
                cards = cards.child(self.render_card(key, state, window, cx));
            }
        }
        cards
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_projection_keeps_canonical_session_and_offered_permission_options() {
        let id = DiscussSessionId::new();
        let request_id = PermissionRequestId::new();
        let event: Arc<DiscussStreamEvent> = Arc::new(serde_json::from_value(json!({
            "kind": "permissionRequested", "discuss_session_id": id,
            "acp_session_id": "provider-session", "permission_request_id": request_id,
            "payload": { "sessionId": "provider-session", "toolCall": { "toolCallId": "read", "title": "Read a file", "name": "read_file" },
                "options": [{ "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" }] }
        })).unwrap());
        assert!(PendingRequestCard::from_pending(DiscussSessionId::new(), &[Arc::clone(&event)]).is_empty());
        let cards = PendingRequestCard::from_pending(id, &[Arc::clone(&event)]);
        let card = &cards[0];
        let input = card
            .answer_permission(DiscussPermissionOption::Select {
                option_id: "allow_once".to_owned(),
            })
            .unwrap();

        assert!(card.is_offered_permission_option("allow_once"));
        assert!(!card.is_offered_permission_option("deny"));
        assert!(
            card.answer_permission(DiscussPermissionOption::Select {
                option_id: "deny".to_owned(),
            })
            .is_none()
        );
        assert_eq!(input.discuss_session_id, id);
        assert_eq!(input.permission_request_id, request_id);
        let DiscussStreamEvent::PermissionRequested { payload, .. } = card.event().as_ref() else {
            panic!("permission payload was not retained");
        };
        assert_eq!(payload.options.len(), 1);
        assert_eq!(
            serde_json::to_value(payload).unwrap()["options"][0]["optionId"],
            "allow_once"
        );
        assert!(
            card.answer_elicitation(DiscussElicitationAnswer::Decline)
                .is_none()
        );
    }

    #[test]
    fn elicitation_projection_keeps_restricted_schema_and_typed_answer_ids() {
        let id = DiscussSessionId::new();
        let request_id = ElicitationRequestId::new();
        let event: Arc<DiscussStreamEvent> = Arc::new(serde_json::from_value(json!({
            "kind": "elicitationRequested", "discuss_session_id": id,
            "acp_session_id": "provider-session", "elicitation_request_id": request_id,
            "payload": { "classification": { "kind": "restrictedForm", "schema": {
                "title": "Details", "fields": [
                    {"name":"text","type":"string","options":[],"required":true},
                    {"name":"choice","type":"string","options":[{"value":"one","title":"One","description":"First choice"}],"required":false},
                    {"name":"number","type":"number","options":[],"required":false,"min":0,"max":10},
                    {"name":"integer","type":"integer","options":[],"required":false},
                    {"name":"confirm","type":"boolean","options":[],"required":true},
                    {"name":"multiple","type":"array","options":[{"value":"tag","title":"Tag"}],"required":false}
                ],
                "required": ["confirm"]
            }}, "message": "Confirm the action", "rawFallback": false,
                "rawRequest": { "mode": "url", "url":"https://example.invalid",
                    "sessionId":"provider-session", "message":"Confirm the action", "elicitationId":"request"} }
        })).unwrap());

        let cards = PendingRequestCard::from_pending(id, &[Arc::clone(&event)]);
        let card = &cards[0];
        let answer = card
            .answer_elicitation(DiscussElicitationAnswer::Decline)
            .unwrap();
        let cancel = card.cancel_elicitation().unwrap();

        assert_eq!(answer.discuss_session_id, id);
        assert_eq!(answer.elicitation_request_id, request_id);
        assert_eq!(cancel.discuss_session_id, id);
        assert_eq!(cancel.elicitation_request_id, request_id);
        let DiscussStreamEvent::ElicitationRequested { payload, .. } = card.event().as_ref() else {
            panic!("elicitation payload was not retained");
        };
        assert!(matches!(
            &payload.classification,
            DiscussElicitationClassification::RestrictedForm { .. }
        ));
        let schema = card.restricted_schema().unwrap();
        assert_eq!(
            schema
                .fields
                .iter()
                .map(|field| field.field_type)
                .collect::<Vec<_>>(),
            vec![
                DiscussRestrictedFormFieldType::String,
                DiscussRestrictedFormFieldType::String,
                DiscussRestrictedFormFieldType::Number,
                DiscussRestrictedFormFieldType::Integer,
                DiscussRestrictedFormFieldType::Boolean,
                DiscussRestrictedFormFieldType::Array,
            ]
        );
        assert_eq!(schema.fields[1].options[0].title.as_deref(), Some("One"));
        assert_eq!(schema.fields[1].options[0].description.as_deref(), Some("First choice"));
        assert_eq!(schema.fields[5].options[0].value, "tag");
        assert!(
            card.answer_permission(DiscussPermissionOption::Cancel)
                .is_none()
        );
    }
}
