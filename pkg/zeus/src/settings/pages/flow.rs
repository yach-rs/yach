use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Anchor, App, Context, Entity, IntoElement, PathPromptOptions, Render, Subscription, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
    popover::Popover,
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use crate::components::{
    layout::{self, action, hint},
    project_store::ProjectStore,
};
use aves::bus::BusRpcContext;
use aves::config::{ConfigError, SaveConfigSectionInput, dispatch_save_config_section};
use aves::flow::FlowSettings;
use hades::project::{ProjectSudoService, SetBuildLogDirInput};
use hades::ticket::DEFAULT_BUILD_LOG_DIR;

use crate::settings::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, SaveFuture, read_section,
};
use hades::utils::config::{
    ExecutionWorkspaceSettings, RECORD_RETENTION_SECTION, RecordRetentionSettings, load_execution_workspace_settings,
    load_record_retention, save_execution_workspace_settings,
};
use hades::utils::error::YachError;
use {crate::components::Button, crate::labels::settings as labels};

use super::types::AreaView;

const SECTION: &str = "flow";

/// The two retained whole-number retention settings shown in the Flow area.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Retention {
    /// Flow's completed-run count; its save also updates the live Flow owner value.
    Completed,
    /// The independent discarded-record Config section; success means persisted.
    Discarded,
}

#[derive(Clone, Copy)]
struct RetentionText {
    title: &'static str,
    unit: &'static str,
    loading: &'static str,
    load_failed: &'static str,
    invalid: &'static str,
    retry_id: &'static str,
}

impl Retention {
    fn text(self) -> RetentionText {
        match self {
            Self::Completed => RetentionText {
                title: labels::COMPLETED_RUN_RETENTION,
                unit: labels::COMPLETED_RUN_RETENTION_UNIT,
                loading: labels::FLOW_CONFIG_LOADING,
                load_failed: labels::FLOW_CONFIG_LOAD_FAILED,
                invalid: labels::FLOW_RETENTION_INVALID,
                retry_id: "settings-flow-retention-retry",
            },
            Self::Discarded => RetentionText {
                title: labels::DISCARDED_RECORD_RETENTION,
                unit: labels::DISCARDED_RECORD_RETENTION_UNIT,
                loading: labels::RECORD_RETENTION_LOADING,
                load_failed: labels::RECORD_RETENTION_LOAD_FAILED,
                invalid: labels::RECORD_RETENTION_INVALID,
                retry_id: "settings-record-retention-retry",
            },
        }
    }

    async fn load(self, context: &BusRpcContext) -> Result<u32, YachError> {
        match self {
            Self::Completed => Ok(read_section::<FlowSettings>(context, SECTION)
                .await?
                .retention_completed_runs),
            Self::Discarded => Ok(load_record_retention(context)
                .await?
                .discarded_record_retention_days),
        }
    }

    async fn save(self, context: &BusRpcContext, days: u32) -> Result<(), YachError> {
        let (section, value) = match self {
            Self::Completed => (
                SECTION,
                serde_json::to_value(FlowSettings {
                    retention_completed_runs: days,
                }),
            ),
            Self::Discarded => (
                RECORD_RETENTION_SECTION,
                serde_json::to_value(RecordRetentionSettings {
                    discarded_record_retention_days: days,
                }),
            ),
        };
        dispatch_save_config_section(
            context,
            SaveConfigSectionInput {
                section: section.to_owned(),
                value: value.map_err(ConfigError::from)?,
            },
        )
        .await?;
        Ok(())
    }

    fn feedback_text(self, feedback: EditFeedback, failure: Option<&YachError>) -> Option<String> {
        match (self, feedback) {
            (_, EditFeedback::Pending) => Some(labels::PENDING.to_owned()),
            (_, EditFeedback::AppliedLive) => Some(labels::SAVED.to_owned()),
            (Self::Completed, EditFeedback::AwaitingRuntime) => Some(labels::FLOW_RETENTION_APPLY_PENDING.to_owned()),
            // The write succeeded, so the value is persisted even before a live owner confirms it.
            (Self::Discarded, EditFeedback::AwaitingRuntime) => Some(labels::SAVED.to_owned()),
            (Self::Completed, EditFeedback::SavedButNotReapplied) => {
                failure.map(|error| labels::flow_owner_update_failed(&error.to_string()))
            }
            (Self::Completed, EditFeedback::Failed) => {
                failure.map(|error| labels::flow_retention_save_failed(&error.to_string()))
            }
            (Self::Discarded, EditFeedback::SavedButNotReapplied | EditFeedback::Failed) => {
                failure.map(|error| labels::record_retention_save_failed(&error.to_string()))
            }
            (_, EditFeedback::Idle) => None,
        }
    }
}

enum LoadState {
    Loading,
    Failed(Arc<YachError>),
    Ready,
}

/// One retained numeric field; each instance owns its own load state, controller and input.
struct RetentionField {
    which: Retention,
    load: LoadState,
    edits: Option<Arc<LiveEditController<u32>>>,
    state: Option<watch::Receiver<EditSnapshot<u32>>>,
    input: Option<Entity<InputState>>,
    _input_subscription: Option<Subscription>,
    invalid_input: bool,
}

impl RetentionField {
    fn new(which: Retention, runtime: &Handle, context: Arc<BusRpcContext>, cx: &mut Context<Self>) -> Self {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let runtime = runtime.clone();
        let load_context = Arc::clone(&context);
        runtime.spawn(async move {
            let _ = loaded_tx.send(which.load(&load_context).await);
        });

        cx.spawn(async move |weak, app| {
            if let Ok(result) = loaded_rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(days) => this.start_editing(which, &runtime, context, days, cx),
                        Err(error) => this.load = LoadState::Failed(Arc::new(error)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();

        Self {
            which,
            load: LoadState::Loading,
            edits: None,
            state: None,
            input: None,
            _input_subscription: None,
            invalid_input: false,
        }
    }

    fn start_editing(
        &mut self,
        which: Retention,
        runtime: &Handle,
        save_context: Arc<BusRpcContext>,
        persisted: u32,
        cx: &mut Context<Self>,
    ) {
        // Only Flow's completed-run save feeds the live owner bridge; record success is persistence alone.
        let (effective_tx, effective_rx) = match which {
            Retention::Completed => {
                let (tx, rx) = watch::channel::<Option<u32>>(None);
                (Some(tx), Some(rx))
            }
            Retention::Discarded => (None, None),
        };
        let edits = Arc::new(LiveEditController::new(
            runtime,
            persisted,
            CommitTrigger::Blur,
            ApplyBehavior::Live,
            move |days| {
                let effective_tx = effective_tx.clone();
                let save_context = Arc::clone(&save_context);
                Box::pin(async move {
                    which.save(&save_context, days).await?;
                    // Config returns success only after the Flow section's owner hook accepts it.
                    if let Some(tx) = &effective_tx {
                        tx.send_replace(Some(days));
                    }
                    Ok(())
                }) as SaveFuture
            },
        ));

        let mut state = edits.subscribe();
        cx.spawn(async move |weak, app| {
            while state.changed().await.is_ok() {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();

        if let Some(mut effective_rx) = effective_rx {
            cx.spawn(async move |weak, app| {
                while effective_rx.changed().await.is_ok() {
                    let value = *effective_rx.borrow_and_update();
                    if let Some(value) = value {
                        let _ = weak.update(app, |this, cx| {
                            if let Some(edits) = &this.edits {
                                edits.external_update(value);
                            }
                            cx.notify();
                        });
                    }
                }
            })
            .detach();
        }

        self.state = Some(edits.subscribe());
        self.edits = Some(edits);
        self.load = LoadState::Ready;
    }

    fn ensure_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<InputState>> {
        if self.input.is_none() {
            let initial = self.state.as_ref()?.borrow().persisted.to_string();
            let input = cx.new(|cx| {
                let mut state =
                    InputState::new(window, cx).validate(|value, _| value.bytes().all(|byte| byte.is_ascii_digit()));
                state.set_value(initial, window, cx);
                state
            });
            let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::Change) {
                    let parsed = input.read(cx).value().parse::<u32>();
                    this.invalid_input = parsed.is_err();
                    if matches!(event, InputEvent::Blur)
                        && let Some(edits) = &this.edits
                    {
                        match parsed {
                            Ok(value) => edits.on_blur(value),
                            Err(_) => edits.invalid(),
                        }
                    }
                    cx.notify();
                }
            });
            self.input = Some(input);
            self._input_subscription = Some(subscription);
        }
        self.input.clone()
    }

    fn retry(&self) {
        if let Some(edits) = &self.edits {
            edits.retry();
        }
    }
}

impl Render for RetentionField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.which.text();
        match &self.load {
            LoadState::Loading => {
                return div()
                    .w_full()
                    .text_color(cx.theme().muted_foreground)
                    .child(text.loading);
            }
            LoadState::Failed(error) => {
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(text.load_failed)
                    .child(error.to_string());
            }
            LoadState::Ready => {}
        }

        let Some(input) = self.ensure_input(window, cx) else {
            return div().w_full();
        };
        let snapshot = self.state.as_ref().map(|state| state.borrow().clone());
        let draft = input.read(cx).value().parse::<u32>().ok();
        let feedback = snapshot.as_ref().and_then(|snapshot| {
            let matches_draft =
                draft.is_some_and(|value| value == snapshot.persisted || snapshot.attempted == Some(value));
            if self.invalid_input || !matches_draft {
                return None;
            }
            self.which
                .feedback_text(snapshot.feedback, snapshot.failure.as_deref())
        });
        let retry = snapshot.as_ref().is_some_and(|snapshot| {
            !self.invalid_input
                && draft.is_some_and(|value| snapshot.attempted == Some(value))
                && snapshot.feedback == EditFeedback::Failed
        });
        let validation_error = self.invalid_input || draft.is_none();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(Input::new(&input).aria_label(text.title).w(px(160.0)))
                            .child(
                                div()
                                    .w(px(112.0))
                                    .text_size(rems(0.875))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(text.unit),
                            ),
                    ),
            )
            .when(validation_error, |row| {
                row.child(
                    div()
                        .text_size(rems(0.875))
                        .text_color(cx.theme().danger)
                        .child(text.invalid),
                )
            })
            .when_some(feedback, |row, message| row.child(hint(message, cx)))
            .when(retry, |row| {
                row.child(action(
                    Button::new(text.retry_id)
                        .text()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry();
                            cx.notify();
                        })),
                ))
            })
    }
}

/// The outcome of the last folder save, shown beneath the field.
enum FolderStatus {
    Saving,
    Saved,
    Relative,
    Failed(String),
}

/// The managed execution workspace parent: typed or picked, saved for the next startup.
struct ExecutionFolderField {
    runtime: Handle,
    context: Arc<BusRpcContext>,
    default: PathBuf,
    load: LoadState,
    saved: Option<PathBuf>,
    input: Option<Entity<InputState>>,
    _input_subscription: Option<Subscription>,
    status: Option<FolderStatus>,
}

impl ExecutionFolderField {
    fn new(runtime: &Handle, context: Arc<BusRpcContext>, data_dir: &Path, cx: &mut Context<Self>) -> Self {
        let (loaded_tx, loaded_rx) = oneshot::channel();
        let load_context = Arc::clone(&context);
        runtime.spawn(async move {
            let _ = loaded_tx.send(load_execution_workspace_settings(&load_context).await);
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = loaded_rx.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(settings) => {
                            this.saved = settings.parent;
                            this.load = LoadState::Ready;
                        }
                        Err(error) => this.load = LoadState::Failed(Arc::new(error.into())),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        Self {
            runtime: runtime.clone(),
            context,
            default: data_dir.join("flows").join("executions"),
            load: LoadState::Loading,
            saved: None,
            input: None,
            _input_subscription: None,
            status: None,
        }
    }

    fn ensure_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.input {
            return input.clone();
        }
        let initial = self
            .saved
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let placeholder = self.default.to_string_lossy().into_owned();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_value(initial, window, cx);
            state
        });
        let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur) {
                let value = input.read(cx).value().trim().to_owned();
                this.save(value, cx);
            }
        });
        self.input = Some(input.clone());
        self._input_subscription = Some(subscription);
        input
    }

    /// Saves the folder; an empty value returns to the default, a relative one is refused.
    fn save(&mut self, value: String, cx: &mut Context<Self>) {
        let parent = (!value.is_empty()).then(|| PathBuf::from(value));
        if parent.as_ref().is_some_and(|path| !path.is_absolute()) {
            self.status = Some(FolderStatus::Relative);
            cx.notify();
            return;
        }
        if parent == self.saved {
            return;
        }
        self.status = Some(FolderStatus::Saving);
        let (saved_tx, saved_rx) = oneshot::channel();
        let context = Arc::clone(&self.context);
        let settings = ExecutionWorkspaceSettings { parent: parent.clone() };
        self.runtime.spawn(async move {
            let _ = saved_tx.send(save_execution_workspace_settings(&context, &settings).await);
        });
        cx.spawn(async move |weak, app| {
            let result = saved_rx.await;
            let _ = weak.update(app, |this, cx| {
                this.status = Some(match result {
                    Ok(Ok(())) => {
                        this.saved = parent;
                        FolderStatus::Saved
                    }
                    Ok(Err(error)) => FolderStatus::Failed(error.to_string()),
                    Err(error) => FolderStatus::Failed(error.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Puts a chosen or cleared folder in the field and saves it.
    fn apply(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.ensure_input(window, cx);
        input.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        self.save(value, cx);
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(labels::EXECUTION_FOLDER_CHOOSE.into()),
        });
        cx.spawn_in(window, async move |weak, app| {
            let picked = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next().map(Ok),
                Ok(Err(error)) => Some(Err(error.to_string())),
                _ => None,
            };
            let _ = weak.update_in(app, |this, window, cx| match picked {
                Some(Ok(path)) => this.apply(path.to_string_lossy().into_owned(), window, cx),
                Some(Err(error)) => {
                    this.status = Some(FolderStatus::Failed(error));
                    cx.notify();
                }
                None => {}
            });
        })
        .detach();
    }
}

impl Render for ExecutionFolderField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.load {
            LoadState::Loading => {
                return div()
                    .w_full()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::EXECUTION_FOLDER_LOADING);
            }
            LoadState::Failed(error) => {
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(labels::EXECUTION_FOLDER_LOAD_FAILED)
                    .child(error.to_string());
            }
            LoadState::Ready => {}
        }
        let input = self.ensure_input(window, cx);
        let feedback = match &self.status {
            Some(FolderStatus::Saving) => Some(hint(labels::PENDING, cx)),
            Some(FolderStatus::Saved) => Some(hint(labels::EXECUTION_FOLDER_SAVED, cx)),
            Some(FolderStatus::Relative) => Some(
                div()
                    .text_size(rems(0.875))
                    .text_color(cx.theme().danger)
                    .child(labels::EXECUTION_FOLDER_RELATIVE),
            ),
            Some(FolderStatus::Failed(error)) => Some(
                div()
                    .text_size(rems(0.875))
                    .text_color(cx.theme().danger)
                    .child(labels::execution_folder_save_failed(error)),
            ),
            None => None,
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(Input::new(&input).aria_label(labels::EXECUTION_FOLDER)),
                    )
                    .child(
                        Button::new("settings-execution-folder-pick")
                            .label(labels::EXECUTION_FOLDER_CHOOSE)
                            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                    )
                    .child(
                        Button::new("settings-execution-folder-default")
                            .label(labels::EXECUTION_FOLDER_DEFAULT)
                            .outline()
                            .disabled(self.saved.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.apply(String::new(), window, cx))),
                    ),
            )
            .children(feedback)
    }
}

/// Workspace and retention preferences presented in Workshop’s Machines section.
struct FlowArea {
    completed: Entity<RetentionField>,
    discarded: Entity<RetentionField>,
    folder: Entity<ExecutionFolderField>,
    logs: Entity<BuildLogField>,
}

impl FlowArea {
    fn new(
        runtime: &Handle,
        context: BusRpcContext,
        data_dir: &Path,
        project: Arc<dyn ProjectSudoService>,
        cx: &mut Context<Self>,
    ) -> Self {
        let context = Arc::new(context);
        let completed = cx.new(|cx| RetentionField::new(Retention::Completed, runtime, Arc::clone(&context), cx));
        let discarded = cx.new(|cx| RetentionField::new(Retention::Discarded, runtime, Arc::clone(&context), cx));
        let folder = cx.new(|cx| ExecutionFolderField::new(runtime, context, data_dir, cx));
        Self {
            completed,
            discarded,
            folder,
            logs: cx.new(|cx| BuildLogField {
                runtime: runtime.clone(),
                service: project,
                project: None,
                input: None,
                saving: false,
                feedback: None,
                _projects: ProjectStore::global(cx).map(|store| cx.observe(&store, |_, _, cx| cx.notify())),
            }),
        }
    }
}

impl Render for FlowArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        layout::settings_page(
            [
                layout::settings_section(
                    labels::EXECUTION_FOLDER,
                    Some(labels::EXECUTION_FOLDER_HINT.into()),
                    self.folder.clone(),
                    cx,
                ),
                layout::settings_section(
                    labels::BUILD_LOG_FOLDER,
                    Some(labels::BUILD_LOG_HINT.into()),
                    self.logs.clone(),
                    cx,
                ),
                layout::settings_section(Retention::Completed.text().title, None, self.completed.clone(), cx),
                layout::settings_section(Retention::Discarded.text().title, None, self.discarded.clone(), cx),
            ],
            cx,
        )
    }
}

/// Creates the Workshop preferences view using the existing configuration owners.
pub(in crate::settings) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    data_dir: &Path,
    project: Arc<dyn ProjectSudoService>,
) -> AreaView {
    cx.new(|cx| FlowArea::new(runtime, context, data_dir, project, cx))
        .into()
}

struct BuildLogField {
    runtime: Handle,
    service: Arc<dyn ProjectSudoService>,
    project: Option<String>,
    input: Option<Entity<InputState>>,
    saving: bool,
    feedback: Option<&'static str>,
    _projects: Option<Subscription>,
}

impl BuildLogField {
    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(labels::EXECUTION_FOLDER_CHOOSE.into()),
        });
        cx.spawn_in(window, async move |view, window| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = view.update_in(window, |view, window, cx| {
                if view.saving || view.input.as_ref() != Some(&input) {
                    return;
                }
                input.update(cx, |input, cx| {
                    input.set_value(path.to_string_lossy().into_owned(), window, cx)
                });
                view.save(false, window, cx);
            });
        })
        .detach();
    }

    fn save(&mut self, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(project_id), Some(input)) = (&self.project, &self.input) else {
            return;
        };
        if self.saving {
            return;
        }
        let value = if clear {
            String::new()
        } else {
            input.read(cx).value().trim().to_owned()
        };
        let request = SetBuildLogDirInput {
            project_id: project_id.clone(),
            log_dir: (!value.is_empty()).then(|| value.clone()),
        };
        let service = self.service.clone();
        let save = self
            .runtime
            .spawn(async move { service.set_build_log_dir(request).await });
        self.saving = true;
        self.feedback = None;
        cx.spawn_in(window, async move |view, window| {
            let saved = save.await.is_ok_and(|result| result.is_ok());
            let _ = view.update_in(window, |view, window, cx| {
                view.saving = false;
                view.feedback = Some(if saved {
                    labels::BUILD_LOG_SAVED
                } else {
                    labels::BUILD_LOG_SAVE_FAILED
                });
                if saved
                    && clear
                    && let Some(input) = &view.input
                {
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for BuildLogField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let projects = ProjectStore::global(cx)
            .and_then(|store| store.read(cx).projects().cloned())
            .and_then(Result::ok)
            .unwrap_or_default();
        let selected = projects
            .iter()
            .find(|project| Some(&project.id) == self.project.as_ref());
        let view = cx.weak_entity();
        let picker = Popover::new("settings-build-log-project")
            .anchor(Anchor::TopLeft)
            .trigger(
                Button::new("settings-build-log-choose")
                    .outline()
                    .disabled(self.saving || projects.is_empty())
                    .label(
                        selected
                            .map_or(labels::BUILD_LOG_PROJECT, |project| project.name.as_str())
                            .to_owned(),
                    ),
            )
            .content(move |_, _, cx| {
                let popup = cx.weak_entity();
                div()
                    .flex()
                    .flex_col()
                    .children(projects.iter().enumerate().map(|(index, project)| {
                        let (id, path) = (project.id.clone(), project.build_log_dir.clone().unwrap_or_default());
                        let (view, popup) = (view.clone(), popup.clone());
                        layout::menu_item(("settings-build-log-project-item", index), project.name.clone()).on_click(
                            move |_, window, cx| {
                                let _ = popup.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = view.update(cx, |view, cx| {
                                    view.project = Some(id.clone());
                                    view.feedback = None;
                                    view.input = Some(cx.new(|cx| {
                                        let mut state = InputState::new(window, cx).placeholder(DEFAULT_BUILD_LOG_DIR);
                                        state.set_value(path.clone(), window, cx);
                                        state
                                    }));
                                    cx.notify();
                                });
                            },
                        )
                    }))
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().child(picker))
            .children(
                self.input
                    .as_ref()
                    .filter(|_| self.project.is_some())
                    .map(|input| {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(160.0))
                                    .child(
                                        Input::new(input).aria_label(labels::BUILD_LOG_FOLDER).disabled(self.saving),
                                    ),
                            )
                            .child(
                                Button::new("settings-build-log-choose-folder")
                                    .label(labels::EXECUTION_FOLDER_CHOOSE)
                                    .outline()
                                    .disabled(self.saving)
                                    .on_click(cx.listener(|view, _, window, cx| view.choose_folder(window, cx))),
                            )
                            .child(
                                Button::new("settings-build-log-save")
                                    .label(labels::BUILD_LOG_SAVE)
                                    .outline()
                                    .disabled(self.saving)
                                    .on_click(cx.listener(|view, _, window, cx| view.save(false, window, cx))),
                            )
                            .child(
                                Button::new("settings-build-log-default")
                                    .label(labels::EXECUTION_FOLDER_DEFAULT)
                                    .outline()
                                    .disabled(self.saving)
                                    .on_click(cx.listener(|view, _, window, cx| view.save(true, window, cx))),
                            )
                    }),
            )
            .children(self.feedback.map(|message| hint(message, cx)))
    }
}
