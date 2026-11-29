use std::path::PathBuf;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, IntoElement, PathPromptOptions, Render, Subscription, Task, Window,
    div, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{broadcast, oneshot, watch},
};

use aves::{
    bus::BusRpcContext,
    config::{ConfigBroadcast, SaveConfigSectionInput, dispatch_save_config_section},
};
use kea::KnowledgeConfig;
use serde_json::{Map, Value};

use hades::utils::{error::YachError, events::YachBroadcast};

use crate::components::layout::{settings_page, settings_section};
use {crate::components::Button, crate::labels::knowledge as labels};

use super::super::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, SaveFuture, read_section,
};
use super::types::{AreaView, action};

const SECTION: &str = "knowledge";
const FIELD_COUNT: usize = 4;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Field {
    Root,
    Trash,
    Excluded,
    Extensions,
}

impl Field {
    const ALL: [Self; FIELD_COUNT] = [Self::Root, Self::Trash, Self::Excluded, Self::Extensions];
    const fn key(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Trash => "trash_path",
            Self::Excluded => "excluded_paths",
            Self::Extensions => "allowed_extensions",
        }
    }
    const fn list_identity(self) -> &'static str {
        match self {
            Self::Excluded => "excluded",
            Self::Extensions => "extensions",
            Self::Root | Self::Trash => "",
        }
    }
    const fn label(self) -> &'static str {
        match self {
            Self::Root => labels::ROOT,
            Self::Trash => labels::TRASH_PATH,
            Self::Excluded => labels::EXCLUDED_PATHS,
            Self::Extensions => labels::ALLOWED_EXTENSIONS,
        }
    }
}

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

struct KnowledgeArea {
    load: LoadState,
    data_dir: PathBuf,
    context: BusRpcContext,
    inputs: [Option<Entity<InputState>>; FIELD_COUNT],
    list_inputs: [Vec<Entity<InputState>>; FIELD_COUNT],
    list_initialized: [bool; FIELD_COUNT],
    subscriptions: Vec<Subscription>,
    edits: [Option<Arc<LiveEditController<String>>>; FIELD_COUNT],
    states: [Option<watch::Receiver<EditSnapshot<String>>>; FIELD_COUNT],
    picked_root: Option<String>,
    root_picker_error: Option<String>,
    _broadcast_watch: Option<Task<()>>,
}

impl KnowledgeArea {
    fn new(
        runtime: &Handle,
        context: BusRpcContext,
        data_dir: PathBuf,
        mut broadcasts: broadcast::Receiver<YachBroadcast>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = oneshot::channel();
        let load_runtime = runtime.clone();
        let load_context = context.clone();
        load_runtime.spawn(async move {
            let _ = tx.send(read_section::<KnowledgeConfig>(&load_context, SECTION).await);
        });
        let load_result_runtime = runtime.clone();
        cx.spawn(async move |weak, app| {
            if let Ok(result) = rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(config) => this.start_editing(&load_result_runtime, config),
                        Err(error) => this.load = LoadState::Failed(Arc::new(error)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        let broadcast_runtime = runtime.clone();
        let broadcast_context = context.clone();
        let broadcast_watch = cx.spawn(async move |weak, app| {
            loop {
                match broadcasts.recv().await {
                    Ok(YachBroadcast::Config(ConfigBroadcast::ConfigChanged { section, value })) if section == SECTION => {
                        if weak.update(app, |this, cx| { this.external_update(&value); cx.notify(); }).is_err() { break; }
                    }
                    Ok(_) => {},
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let context = broadcast_context.clone();
                        match broadcast_runtime.spawn(async move { read_section::<KnowledgeConfig>(&context, SECTION).await }).await {
                            Ok(Ok(config)) => {
                                if weak.update(app, |this, cx| { this.external_update_config(&config); cx.notify(); }).is_err() { break; }
                            }
                            Ok(Err(error)) => tracing::warn!(%error, "Could not refresh Knowledge settings after a missed Config broadcast"),
                            Err(error) => tracing::warn!(%error, "Knowledge settings refresh task failed after a missed Config broadcast"),
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        Self {
            load: LoadState::Loading,
            data_dir,
            context,
            inputs: std::array::from_fn(|_| None),
            list_inputs: std::array::from_fn(|_| Vec::new()),
            list_initialized: [false; FIELD_COUNT],
            subscriptions: Vec::new(),
            edits: std::array::from_fn(|_| None),
            states: std::array::from_fn(|_| None),
            picked_root: None,
            root_picker_error: None,
            _broadcast_watch: Some(broadcast_watch),
        }
    }

    fn start_editing(&mut self, runtime: &Handle, config: KnowledgeConfig) {
        for field in Field::ALL {
            let context = self.context.clone();
            let initial = field_value(field, &config);
            let edits = Arc::new(LiveEditController::new(
                runtime,
                initial,
                CommitTrigger::Blur,
                ApplyBehavior::Live,
                move |value| save_field(context.clone(), field, value),
            ));
            self.states[as_index(field)] = Some(edits.subscribe());
            self.edits[as_index(field)] = Some(edits);
        }
        self.load = LoadState::Ready;
    }

    fn external_update(&self, value: &Value) {
        let Ok(config) = serde_json::from_value::<KnowledgeConfig>(value.clone()) else {
            return;
        };
        self.external_update_config(&config);
    }

    fn external_update_config(&self, config: &KnowledgeConfig) {
        for field in Field::ALL {
            if let Some(edit) = &self.edits[as_index(field)] {
                edit.external_update(field_value(field, config));
            }
        }
    }

    fn ensure_input(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<InputState>> {
        let index = as_index(field);
        if self.inputs[index].is_none() {
            let initial = self.states[index].as_ref()?.borrow().persisted.clone();
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(initial, window, cx);
                state
            });
            let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if matches!(event, InputEvent::Blur)
                        && let Some(edit) = &this.edits[index]
                    {
                        edit.on_blur(value);
                    }
                    cx.notify();
                }
            });
            self.inputs[index] = Some(input.clone());
            self.subscriptions.push(subscription);
        }
        if field == Field::Root
            && let Some(value) = self.picked_root.take()
        {
            if let Some(input) = &self.inputs[index] {
                input.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
            }
            if let Some(edit) = &self.edits[index] {
                edit.on_blur(value);
            }
        }
        self.inputs[index].clone()
    }

    fn ensure_list_inputs(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let index = as_index(field);
        if !self.list_initialized[index] {
            self.list_initialized[index] = true;
            let serialized = self.states[index]
                .as_ref()
                .map(|state| state.borrow().persisted.clone())
                .unwrap_or_default();
            for value in decode_list(&serialized) {
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(value, window, cx);
                    state
                });
                let subscription = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::Change) {
                        if matches!(event, InputEvent::Blur) {
                            let value = encode_list(
                                &this.list_inputs[index]
                                    .iter()
                                    .map(|input| input.read(cx).value().to_string())
                                    .collect::<Vec<_>>(),
                            );
                            if let Some(edit) = &this.edits[index] {
                                edit.on_blur(value);
                            }
                        }
                        cx.notify();
                    }
                });
                self.subscriptions.push(subscription);
                self.list_inputs[index].push(input);
            }
        }
    }

    fn add_list_entry(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let index = as_index(field);
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::Change) {
                if matches!(event, InputEvent::Blur) {
                    let value = encode_list(
                        &this.list_inputs[index]
                            .iter()
                            .map(|input| input.read(cx).value().to_string())
                            .collect::<Vec<_>>(),
                    );
                    if let Some(edit) = &this.edits[index] {
                        edit.on_blur(value);
                    }
                }
                cx.notify();
            }
        });
        self.subscriptions.push(subscription);
        self.list_inputs[index].push(input);
        cx.notify();
    }

    fn remove_list_entry(&mut self, field: Field, entry: usize, cx: &mut Context<Self>) {
        let index = as_index(field);
        if entry < self.list_inputs[index].len() {
            self.list_inputs[index].remove(entry);
            let value = encode_list(
                &self.list_inputs[index]
                    .iter()
                    .map(|input| input.read(cx).value().to_string())
                    .collect::<Vec<_>>(),
            );
            if let Some(edit) = &self.edits[index] {
                edit.on_blur(value);
            }
            cx.notify();
        }
    }

    fn retry(&self, field: Field) {
        if let Some(edit) = &self.edits[as_index(field)] {
            edit.retry();
        }
    }
}

fn as_index(field: Field) -> usize {
    match field {
        Field::Root => 0,
        Field::Trash => 1,
        Field::Excluded => 2,
        Field::Extensions => 3,
    }
}

fn field_value(field: Field, config: &KnowledgeConfig) -> String {
    match field {
        Field::Root => config
            .root
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Field::Trash => config.trash_path.to_string_lossy().into_owned(),
        Field::Excluded => encode_list(&config.excluded_paths),
        Field::Extensions => encode_list(&config.allowed_extensions),
    }
}

fn encode_list(values: &[String]) -> String {
    Value::Array(values.iter().cloned().map(Value::String).collect()).to_string()
}

fn decode_list(value: &str) -> Vec<String> {
    serde_json::from_str(value).expect(labels::LIST_ENCODING_INVALID)
}

fn list_entry_id(field: Field, entry: usize) -> ElementId {
    let mut id = String::from("settings-knowledge-");
    id.push_str(field.list_identity());
    id.push_str("-entry-");
    id.push_str(&entry.to_string());
    ElementId::Name(id.into())
}

fn save_field(context: BusRpcContext, field: Field, value: String) -> SaveFuture {
    Box::pin(async move {
        let value = match field {
            Field::Root if value.is_empty() => Value::Null,
            Field::Root | Field::Trash => Value::String(value),
            Field::Excluded | Field::Extensions => {
                Value::Array(decode_list(&value).into_iter().map(Value::String).collect())
            }
        };
        let mut patch = Map::new();
        patch.insert(field.key().to_owned(), value);
        dispatch_save_config_section(
            &context,
            SaveConfigSectionInput {
                section: SECTION.to_owned(),
                value: Value::Object(patch),
            },
        )
        .await
        .map_err(YachError::from)?;
        Ok(())
    })
}

impl Render for KnowledgeArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.load {
            LoadState::Loading => {
                let line = div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::LOADING);
                return settings_page([div().p(px(24.0)).child(line).into_any_element()], cx);
            }
            LoadState::Failed(error) => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(24.0))
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::LOAD_FAILED),
                    )
                    .child(error.to_string());
                return settings_page([body.into_any_element()], cx);
            }
            LoadState::Ready => {}
        }
        let fields = Field::ALL.map(|field| self.render_field(field, window, cx));
        settings_page(fields, cx)
    }
}

impl KnowledgeArea {
    fn render_field(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let index = as_index(field);
        let Some(input) = self.ensure_input(field, window, cx) else {
            return div().into_any_element();
        };
        if matches!(field, Field::Excluded | Field::Extensions) {
            self.ensure_list_inputs(field, window, cx);
        }
        let snapshot = self.states[index]
            .as_ref()
            .map(|state| state.borrow().clone());
        let draft = if matches!(field, Field::Excluded | Field::Extensions) {
            encode_list(
                &self.list_inputs[index]
                    .iter()
                    .map(|item| item.read(cx).value().to_string())
                    .collect::<Vec<_>>(),
            )
        } else {
            input.read(cx).value().to_string()
        };
        let feedback = snapshot
            .as_ref()
            .filter(|state| {
                state
                    .attempted
                    .as_ref()
                    .is_none_or(|attempted| attempted == &draft)
            })
            .and_then(|state| match state.feedback {
                EditFeedback::Pending => Some(labels::SAVING.to_owned()),
                EditFeedback::AwaitingRuntime => Some(labels::SAVED.to_owned()),
                EditFeedback::AppliedLive => Some(labels::SAVED.to_owned()),
                EditFeedback::SavedButNotReapplied | EditFeedback::Failed => state
                    .failure
                    .as_ref()
                    .map(|error| labels::save_failed(&error.to_string())),
                EditFeedback::Idle => None,
            });
        let retry = snapshot.as_ref().is_some_and(|state| {
            state.attempted.as_ref() == Some(&draft)
                && matches!(
                    state.feedback,
                    EditFeedback::Failed | EditFeedback::SavedButNotReapplied
                )
        });
        let mut row = div().w_full().flex().flex_col().gap(px(6.0));
        let description = match field {
            Field::Root => Some(labels::ROOT_NO_MOVE),
            Field::Excluded => Some(labels::EXCLUDED_PATHS_HINT),
            Field::Extensions => Some(labels::ALLOWED_EXTENSIONS_HINT),
            Field::Trash => None,
        };
        if field == Field::Root {
            let hint = self
                .data_dir
                .join("knowledge")
                .to_string_lossy()
                .into_owned();
            row = row
                .child(
                    div()
                        .text_size(rems(0.875))
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::root_default_hint(&hint)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(Input::new(&input).aria_label(labels::ROOT).w_full())
                        .child(
                            Button::new("settings-knowledge-root-picker")
                                .outline()
                                .small()
                                .label(labels::CHOOSE_ROOT)
                                .on_click(cx.listener(move |_this, _, _window, cx| {
                                    let receiver = cx.prompt_for_paths(PathPromptOptions {
                                        files: false,
                                        directories: true,
                                        multiple: false,
                                        prompt: Some(labels::CHOOSE_ROOT.into()),
                                    });
                                    cx.spawn(async move |weak, app| match receiver.await {
                                        Ok(Ok(Some(paths))) => {
                                            if let Some(path) = paths.first() {
                                                let text = path.to_string_lossy().into_owned();
                                                let _ = weak.update(app, |this, cx| {
                                                    this.picked_root = Some(text);
                                                    this.root_picker_error = None;
                                                    cx.notify();
                                                });
                                            }
                                        }
                                        Ok(Err(error)) => {
                                            let _ = weak.update(app, |this, cx| {
                                                this.root_picker_error = Some(error.to_string());
                                                cx.notify();
                                            });
                                        }
                                        _ => {}
                                    })
                                    .detach();
                                })),
                        ),
                );
        } else if field == Field::Excluded || field == Field::Extensions {
            row = row
                .children(
                    self.list_inputs[index]
                        .iter()
                        .enumerate()
                        .map(|(entry, item)| {
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(Input::new(item).aria_label(field.label()).w_full())
                                .child(
                                    Button::new(list_entry_id(field, entry))
                                        .outline()
                                        .small()
                                        .label(labels::REMOVE_ENTRY)
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.remove_list_entry(field, entry, cx)),
                                        ),
                                )
                        }),
                )
                .child(action(
                    Button::new(if field == Field::Excluded {
                        "settings-knowledge-add-excluded"
                    } else {
                        "settings-knowledge-add-extensions"
                    })
                    .outline()
                    .small()
                    .label(labels::ADD_ENTRY)
                    .on_click(cx.listener(move |this, _, window, cx| this.add_list_entry(field, window, cx))),
                ));
        } else {
            row = row.child(Input::new(&input).aria_label(field.label()).w_full());
        }
        if field == Field::Root
            && let Some(error) = &self.root_picker_error
        {
            row = row.child(error.clone());
        }
        if let Some(feedback) = feedback {
            row = row.child(
                div()
                    .text_size(rems(0.875))
                    .text_color(cx.theme().muted_foreground)
                    .child(feedback),
            );
        }
        if retry {
            row = row.child(action(
                Button::new("settings-knowledge-retry")
                    .text()
                    .label(labels::RETRY)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry(field);
                        cx.notify();
                    })),
            ));
        }
        settings_section(field.label(), description.map(Into::into), row, cx)
    }
}

pub(crate) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    data_dir: PathBuf,
    broadcasts: broadcast::Receiver<YachBroadcast>,
) -> AreaView {
    cx.new(|cx| KnowledgeArea::new(runtime, context, data_dir, broadcasts, cx))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn field_values_convert_root_clear_and_list_fields() {
        let config = KnowledgeConfig {
            root: None,
            trash_path: PathBuf::from("/trash"),
            excluded_paths: vec!["one".into(), "two".into()],
            allowed_extensions: vec!["md".into(), "txt".into()],
        };

        assert_eq!(field_value(Field::Root, &config), "");
        assert_eq!(field_value(Field::Trash, &config), "/trash");
        assert_eq!(decode_list(&field_value(Field::Excluded, &config)), ["one", "two"]);
        assert_eq!(decode_list(&field_value(Field::Extensions, &config)), ["md", "txt"]);
    }

    #[test]
    fn list_encoding_preserves_commas_and_empty_lists() {
        let original = vec!["notes,archive".to_owned(), "other".to_owned()];
        let decoded = decode_list(&encode_list(&original));
        let edited = vec![decoded[0].clone(), "changed".to_owned()];
        assert_eq!(decode_list(&encode_list(&edited)), ["notes,archive", "changed"]);
        assert!(decode_list(&encode_list(&[])).is_empty());
    }

    #[test]
    fn field_keys_are_stable_and_unique() {
        assert_eq!(
            Field::ALL.map(Field::key),
            ["root", "trash_path", "excluded_paths", "allowed_extensions"]
        );
        assert_eq!(Field::ALL.map(as_index), [0, 1, 2, 3]);
    }
}
