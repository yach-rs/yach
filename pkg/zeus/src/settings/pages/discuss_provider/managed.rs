use std::{cell::Cell, rc::Rc, sync::Arc};

use aves::bus::BusRpcContext;
use corv::{
    DiscussProviderConfigSudoService, GetProviderManagedConfigInput, SetProviderManagedConfigInput,
    dispatch_get_provider_managed_config,
};
use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, SharedString, Subscription, Task, WeakEntity, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    input::{Editor, EditorState},
};
use tokio::runtime::Handle;

use crate::{components::Button, labels::harness_panel as labels};

enum Load {
    Loading,
    Failed(String),
    Unavailable,
    Ready,
}

/// The provider-owned document, edited locally until the panel saves it.
pub(super) struct ManagedConfig {
    provider_name: String,
    runtime: Handle,
    context: BusRpcContext,
    service: Option<Arc<dyn DiscussProviderConfigSudoService>>,
    owner: WeakEntity<Self>,
    load: Load,
    summary: SharedString,
    warnings: Vec<String>,
    editor: Option<Entity<EditorState>>,
    editor_watch: Option<Subscription>,
    saved: String,
    error: Option<String>,
    saving: Rc<Cell<bool>>,
    expanded: bool,
}

impl ManagedConfig {
    pub(super) fn new<Parent: 'static>(
        provider_name: String,
        runtime: &Handle,
        context: BusRpcContext,
        service: Option<Arc<dyn DiscussProviderConfigSudoService>>,
        window: &mut Window,
        cx: &mut Context<Parent>,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
                provider_name,
                runtime: runtime.clone(),
                context,
                service,
                owner: cx.entity().downgrade(),
                load: Load::Loading,
                summary: SharedString::default(),
                warnings: Vec::new(),
                editor: None,
                editor_watch: None,
                saved: String::new(),
                error: None,
                saving: Rc::new(Cell::new(false)),
                expanded: false,
            };
            this.load(window, cx);
            this
        })
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        let context = self.context.clone();
        let provider_name = self.provider_name.clone();
        let task = self.runtime.spawn(async move {
            dispatch_get_provider_managed_config(&context, GetProviderManagedConfigInput { provider_name }).await
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(output)) if !output.available => this.load = Load::Unavailable,
                    Ok(Ok(output)) if output.document.is_none() => this.load = Load::Unavailable,
                    Ok(Ok(output)) => {
                        let language = output.path.as_deref().map_or("text", |path| {
                            match std::path::Path::new(path)
                                .extension()
                                .and_then(|ext| ext.to_str())
                            {
                                Some("json" | "jsonc") => "json",
                                Some("toml") => "toml",
                                Some("yaml" | "yml") => "yaml",
                                _ => "text",
                            }
                        });
                        this.summary = output.path.or(output.kind).unwrap_or_default().into();
                        this.warnings = output
                            .warnings
                            .into_iter()
                            .map(|warning| warning.message)
                            .collect();
                        this.saved = output.document.unwrap_or_default();
                        let editor = cx.new(|cx| {
                            let mut editor = EditorState::new(window, cx).language(language);
                            editor.set_value(this.saved.clone(), window, cx);
                            editor
                        });
                        this.editor_watch = Some(cx.observe(&editor, |_, _, cx| cx.notify()));
                        this.editor = Some(editor);
                        this.load = Load::Ready;
                    }
                    Ok(Err(error)) => this.load = Load::Failed(error.to_string()),
                    Err(error) => this.load = Load::Failed(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn pending_document(&self, cx: &App) -> Option<String> {
        self.editor
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string())
    }

    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.pending_document(cx)
            .is_some_and(|document| document != self.saved)
    }

    pub(super) fn summary(&self) -> SharedString {
        self.summary.clone()
    }

    pub(super) fn commit(&self, cx: &mut App) -> Task<Result<(), String>> {
        let document = self.pending_document(cx);
        let service = self.service.clone();
        let provider_name = self.provider_name.clone();
        let owner = self.owner.clone();
        let saving = self.saving.clone();
        let busy = saving.replace(true);
        let task = (!busy).then(|| {
            self.runtime.spawn(async move {
                let document = document.ok_or_else(|| labels::MANAGED_UNAVAILABLE.to_owned())?;
                let service = service.ok_or_else(|| labels::MANAGED_UNAVAILABLE.to_owned())?;
                service
                    .set_provider_managed_config(SetProviderManagedConfigInput {
                        provider_name,
                        document: document.clone(),
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>(document)
            })
        });
        cx.spawn(async move |cx| {
            let Some(task) = task else {
                return Err(labels::MANAGED_BUSY.to_owned());
            };
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            saving.set(false);
            let _ = owner.update(cx, |this, cx| {
                match &result {
                    Ok(document) => {
                        this.saved = document.clone();
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.clone()),
                }
                cx.notify();
            });
            result.map(|_| ())
        })
    }
}

impl Render for ManagedConfig {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_2();
        match &self.load {
            Load::Loading => body = body.child(labels::MANAGED_LOADING),
            Load::Unavailable => body = body.child(labels::MANAGED_UNAVAILABLE),
            Load::Failed(error) => {
                body = body
                    .child(labels::MANAGED_LOAD_FAILED)
                    .child(error.clone())
                    .child(
                        Button::new("managed-load-retry")
                            .outline()
                            .label(labels::RETRY)
                            .on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
                    );
            }
            Load::Ready => {
                body = body
                    .child(self.summary.clone())
                    .children(self.warnings.iter().map(|warning| {
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(warning.clone())
                    }));
                if let Some(editor) = &self.editor {
                    body = body.child(div().h(px(240.0)).child(Editor::new(editor).size_full()));
                }
            }
        }
        if let Some(error) = &self.error {
            body = body
                .child(
                    div()
                        .text_color(cx.theme().danger)
                        .child(labels::MANAGED_SAVE_FAILED)
                        .child(error.clone()),
                )
                .child(
                    Button::new("managed-save-retry")
                        .outline()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.commit(cx).detach();
                        })),
                );
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Button::new("managed-config-toggle")
                    .ghost()
                    .label(labels::MANAGED_CONFIG)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.expanded = !this.expanded;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.summary()),
            )
            .children(self.expanded.then_some(body))
    }
}
