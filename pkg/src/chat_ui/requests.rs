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
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString,
    Subscription, Task, Window, div, prelude::*,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use serde_json::{Map, Number, Value};
use tokio::runtime::Handle;

use crate::{
    application_ui::{components::Button, labels::chat as labels},
    bridges::{BridgeError, DiscussBridge},
};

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

    fn title(&self) -> &'static str {
        match self {
            Self::Permission { .. } => labels::PERMISSION_REQUEST,
            Self::Elicitation { .. } => labels::ELICITATION_REQUEST,
        }
    }

    fn pending_label(&self) -> &'static str {
        labels::REQUEST_PENDING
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
    Acknowledged,
}

#[derive(Clone)]
struct FormOption {
    title: SharedString,
    description: Option<String>,
    value: String,
}

impl SelectItem for FormOption {
    type Value = String;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let title = self.title.clone();
        div()
            .flex()
            .flex_col()
            .child(title)
            .when_some(self.description.clone(), |this, description| {
                this.child(div().child(description))
            })
    }
}

enum FieldControl {
    Text(Entity<InputState>),
    Select {
        state: Entity<SelectState<Vec<FormOption>>>,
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

struct RequestCardState {
    card: PendingRequestCard,
    fields: Vec<RequestField>,
    schema_supported: bool,
    status: RequestStatus,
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

        Self {
            card,
            fields,
            schema_supported,
            status: RequestStatus::Ready,
            _subscriptions: subscriptions,
            _task: None,
        }
    }

    fn busy(&self) -> bool {
        matches!(&self.status, RequestStatus::Submitting)
    }

    fn supported(&self) -> bool {
        self.schema_supported && self.fields.iter().all(|field| field.supported)
    }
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
                        let mut state = InputState::new(window, cx);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        if let Some(description) = &definition.description {
                            state = state.placeholder(description.clone());
                        }
                        state
                    });
                    let field_key = key.clone();
                    subscriptions.push(cx.subscribe(&input, move |this, _, event, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.clear_field_error(&field_key, field_index, cx);
                        }
                    }));
                    FieldControl::Text(input)
                }
            }
            DiscussRestrictedFormFieldType::String => {
                let options = form_options(definition);
                let default = default.and_then(Value::as_str).map(str::to_owned);
                let selected_index = default
                    .as_ref()
                    .and_then(|value| options.iter().position(|option| &option.value == value))
                    .map(gpui_kit::component::IndexPath::new);
                if default.as_ref().is_some_and(|_| selected_index.is_none()) {
                    field.supported = false;
                    FieldControl::Unsupported
                } else {
                    let state = cx.new(|cx| SelectState::new(options, selected_index, window, cx));
                    let field_key = key.clone();
                    subscriptions.push(cx.subscribe(&state, move |this, _, event, cx| {
                        let SelectEvent::Confirm(value) = event;
                        this.update_select_value(&field_key, field_index, value.clone(), cx);
                    }));
                    FieldControl::Select { state, value: default }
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
                        let mut state = InputState::new(window, cx);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        if let Some(description) = &definition.description {
                            state = state.placeholder(description.clone());
                        }
                        state
                    });
                    let field_key = key.clone();
                    subscriptions.push(cx.subscribe(&input, move |this, _, event, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.clear_field_error(&field_key, field_index, cx);
                        }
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

fn form_options(field: &DiscussRestrictedFormField) -> Vec<FormOption> {
    field
        .options
        .iter()
        .map(|option| FormOption {
            title: option
                .title
                .clone()
                .unwrap_or_else(|| option.value.clone())
                .into(),
            description: option.description.clone(),
            value: option.value.clone(),
        })
        .collect()
}

fn field_type_label(field_type: DiscussRestrictedFormFieldType) -> &'static str {
    match field_type {
        DiscussRestrictedFormFieldType::String => labels::REQUEST_TEXT_FIELD,
        DiscussRestrictedFormFieldType::Number => labels::REQUEST_NUMBER_FIELD,
        DiscussRestrictedFormFieldType::Integer => labels::REQUEST_INTEGER_FIELD,
        DiscussRestrictedFormFieldType::Boolean => labels::REQUEST_BOOLEAN_FIELD,
        DiscussRestrictedFormFieldType::Array => labels::REQUEST_ARRAY_FIELD,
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
            self.cards
                .retain(|key, _| key.session_id() != session_id || pending_keys.contains(key));
        }
        let mut order = Vec::with_capacity(pending_cards.len());
        for card in pending_cards {
            let key = card.key();
            let state = if let Some(mut state) = self.cards.remove(&key) {
                state.card = card;
                state
            } else {
                RequestCardState::new(card, window, cx)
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

    fn update_select_value(
        &mut self,
        key: &RequestKey,
        field_index: usize,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.cards.get_mut(key) else {
            return;
        };
        let Some(field) = card.fields.get_mut(field_index) else {
            return;
        };
        if let FieldControl::Select { value: selected, .. } = &mut field.control {
            *selected = value;
            field.error = None;
            if matches!(&card.status, RequestStatus::Failed(_)) {
                card.status = RequestStatus::Ready;
            }
            cx.notify();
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

    fn update_multiple(
        &mut self,
        key: &RequestKey,
        field_index: usize,
        option: &str,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.cards.get_mut(key) else {
            return;
        };
        let Some(field) = card.fields.get_mut(field_index) else {
            return;
        };
        if let FieldControl::Multiple { values, touched } = &mut field.control {
            if selected && !values.iter().any(|value| value == option) {
                values.push(option.to_owned());
            } else if !selected {
                values.retain(|value| value != option);
            }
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
        for (index, field) in card.fields.iter_mut().enumerate() {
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
        if first_invalid.is_some() {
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
                self.cards.remove(&key);
                self.order.retain(|candidate| candidate != &key);
                cx.emit(RequestsEvent::Acknowledged);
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

    fn render_field(
        &self,
        key: &RequestKey,
        index: usize,
        field: &RequestField,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let title = field
            .definition
            .title
            .as_deref()
            .unwrap_or(&field.definition.name)
            .to_owned();
        let mut row = div().flex().flex_col().gap_1();
        if !matches!(field.definition.field_type, DiscussRestrictedFormFieldType::Boolean) {
            row = row
                .child(title.clone())
                .child(field_type_label(field.definition.field_type));
        }
        if field.required {
            row = row.child(div().child(labels::REQUEST_REQUIRED_MARKER));
        }
        if let Some(description) = &field.definition.description {
            row = row.child(div().child(description.clone()));
        }
        if let Some(pattern) = &field.definition.pattern {
            row = row.child(div().child(labels::request_field_pattern(pattern)));
        }
        if let Some(minimum) = field.definition.min {
            row = row.child(div().child(labels::request_field_minimum(minimum)));
        }
        if let Some(maximum) = field.definition.max {
            row = row.child(div().child(labels::request_field_maximum(maximum)));
        }
        row = match &field.control {
            FieldControl::Text(input) => row.child(
                Input::new(input)
                    .id(key.control_id("input", Some(index), None))
                    .aria_label(title.clone())
                    .disabled(busy),
            ),
            FieldControl::Select { state, .. } => row.child(
                Select::new(state)
                    .placeholder(labels::REQUEST_SELECT_OPTION)
                    .accessibility_label(title)
                    .disabled(busy),
            ),
            FieldControl::Boolean { value, .. } => {
                let key = key.clone();
                row.child(
                    Checkbox::new(key.control_id("boolean", Some(index), None))
                        .label(title.clone())
                        .checked(*value)
                        .disabled(busy)
                        .on_change(cx.listener(move |this, checked, _, cx| {
                            this.update_boolean(&key, index, *checked, cx);
                        })),
                )
            }
            FieldControl::Multiple { values, .. } => {
                for (option_index, option) in field.definition.options.iter().enumerate() {
                    let option_value = option.value.clone();
                    let key = key.clone();
                    let title = option.title.clone().unwrap_or_else(|| option.value.clone());
                    row = row.child(
                        Checkbox::new(key.control_id("option", Some(index), Some(option_index)))
                            .label(title)
                            .checked(values.contains(&option_value))
                            .disabled(busy)
                            .on_change(cx.listener(move |this, checked, _, cx| {
                                this.update_multiple(&key, index, &option_value, *checked, cx);
                            })),
                    );
                    if let Some(description) = &option.description {
                        row = row.child(div().child(description.clone()));
                    }
                }
                row
            }
            FieldControl::Unsupported => row.child(div().child(labels::REQUEST_UNSUPPORTED_FIELD)),
        };
        if let Some(error) = field.error {
            row = row.child(div().child(error));
        }
        row.into_any_element()
    }

    fn render_card(&self, key: &RequestKey, state: &RequestCardState, cx: &Context<Self>) -> AnyElement {
        let busy = state.busy();
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .child(state.card.title())
            .child(state.card.pending_label());
        match state.card.event().as_ref() {
            DiscussStreamEvent::PermissionRequested { payload, .. } => {
                if let Some(details) = labels::request_tool_details(
                    payload.tool_call.fields.title.as_deref(),
                    payload.tool_call.fields.name.as_deref(),
                ) {
                    card = card.child(details);
                }
                let mut options = div().flex().flex_wrap().gap_2();
                for (option_index, option) in payload.options.iter().enumerate() {
                    let option_id = option.option_id.to_string();
                    options = options.child(
                        Button::new(key.control_id("option", None, Some(option_index)))
                            .label(option.name.clone())
                            .disabled(busy)
                            .on_click(cx.listener({
                                let key = key.clone();
                                move |this, _, _, cx| this.answer_permission(&key, Some(option_id.clone()), cx)
                            })),
                    );
                }
                if payload.options.is_empty() {
                    card = card.child(labels::REQUEST_NO_PERMISSION_OPTIONS);
                }
                card = card.child(options).child(
                    Button::new(key.control_id("cancel", None, None))
                        .label(labels::REQUEST_CANCEL)
                        .disabled(busy)
                        .on_click(cx.listener({
                            let key = key.clone();
                            move |this, _, _, cx| this.answer_permission(&key, None, cx)
                        })),
                );
            }
            DiscussStreamEvent::ElicitationRequested { payload, .. } => {
                card = card.child(payload.message.clone());
                if let Some(schema) = state.card.restricted_schema() {
                    if let Some(title) = &schema.title {
                        card = card.child(title.clone());
                    }
                    if let Some(description) = &schema.description {
                        card = card.child(description.clone());
                    }
                    for (index, field) in state.fields.iter().enumerate() {
                        card = card.child(self.render_field(key, index, field, busy, cx));
                    }
                    if !state.supported() {
                        card = card.child(labels::REQUEST_UNSUPPORTED_FORM);
                    }
                    card = card.child(
                        Button::new(key.control_id("submit", None, None))
                            .label(labels::REQUEST_SUBMIT)
                            .disabled(busy || !state.supported())
                            .on_click(cx.listener({
                                let key = key.clone();
                                move |this, _, _, cx| this.submit_elicitation(&key, cx)
                            })),
                    );
                    if state.supported() {
                        card = card.child(
                            Button::new(key.control_id("decline", None, None))
                                .label(labels::REQUEST_DECLINE)
                                .disabled(busy)
                                .on_click(cx.listener({
                                    let key = key.clone();
                                    move |this, _, _, cx| {
                                        this.answer_elicitation(&key, DiscussElicitationAnswer::Decline, cx)
                                    }
                                })),
                        );
                    }
                } else {
                    card = card.child(labels::REQUEST_UNSUPPORTED_FORM);
                }
                card = card.child(
                    Button::new(key.control_id("cancel", None, None))
                        .label(labels::REQUEST_CANCEL)
                        .disabled(busy)
                        .on_click(cx.listener({
                            let key = key.clone();
                            move |this, _, _, cx| this.cancel_elicitation(&key, cx)
                        })),
                );
            }
            _ => return div().into_any_element(),
        }
        match &state.status {
            RequestStatus::Ready => {}
            RequestStatus::Submitting => card = card.child(labels::REQUEST_SUBMITTING),
            RequestStatus::Failed(RequestFailure::Bridge(error)) => {
                card = card
                    .child(labels::REQUEST_ACTION_FAILED)
                    .child(error.to_string());
            }
            RequestStatus::Failed(RequestFailure::Task) => {
                card = card.child(labels::REQUEST_ACTION_FAILED);
            }
        }
        card.into_any_element()
    }
}

impl Render for RequestsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut cards = div().flex().flex_col().gap_3();
        for key in &self.order {
            if let Some(state) = self.cards.get(key) {
                cards = cards.child(self.render_card(key, state, cx));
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
