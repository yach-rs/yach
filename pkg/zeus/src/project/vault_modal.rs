//! Project vault folder settings.

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, PathPromptOptions, Render, Styled as _,
    Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};
use hades::project::{GetProjectVaultInput, ProjectError, SetProjectVaultRootInput, dispatch_get_project_vault};
use hades::ticket::ProjectId;
use tokio::fs;

use crate::application::shell::services::DomainServices;
use crate::components::{Button, Input, InputState, WindowExt as _, layout};
use crate::labels::project_vault as labels;

/// Opens the project vault settings for a project with a local root.
pub(crate) fn open(window: &mut Window, cx: &mut App, domains: DomainServices, project_id: ProjectId, root: PathBuf) {
    if window.has_active_dialog(cx) {
        return;
    }
    let editor = cx.new(|cx| VaultEditor {
        domains,
        project_id,
        root,
        folder: cx.new(|cx| InputState::new(window, cx).placeholder(labels::DEFAULT_FOLDER)),
        loading: true,
        busy: false,
        picking: false,
        error: None,
    });
    let weak = editor.downgrade();
    let body = editor.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let weak = weak.clone();
        let width = (window.viewport_size().width - px(48.0)).min(px(720.0));
        dialog
            .title(labels::TITLE)
            .w(width)
            .centered()
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| weak.read_with(cx, |editor, _| !editor.busy).unwrap_or(true))
            .child(body.clone())
    });
    editor.update(cx, |editor, cx| editor.load(window, cx));
}

#[derive(Clone, Copy)]
enum Error {
    Load,
    Invalid,
    Save,
    Picker,
}

struct VaultEditor {
    domains: DomainServices,
    project_id: ProjectId,
    root: PathBuf,
    folder: Entity<InputState>,
    loading: bool,
    busy: bool,
    picking: bool,
    error: Option<Error>,
}

impl VaultEditor {
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let domains = self.domains.clone();
        let project_id = self.project_id.0.clone();
        let root = self.root.clone();
        let task = domains.runtime.clone().spawn(async move {
            let project_root = fs::canonicalize(root).await.map_err(|_| ())?;
            let vault = dispatch_get_project_vault(&domains.requests, GetProjectVaultInput { project_id })
                .await
                .map_err(|_| ())?;
            let relative = vault.root.strip_prefix(&project_root).map_err(|_| ())?;
            let relative = if relative.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                relative.to_path_buf()
            };
            Ok::<_, ()>((project_root, relative))
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |editor, window, cx| {
                editor.loading = false;
                match result {
                    Ok(Ok((root, relative))) => {
                        editor.root = root;
                        editor.folder.update(cx, |input, cx| {
                            input.set_value(relative.to_string_lossy().into_owned(), window, cx)
                        });
                    }
                    _ => editor.error = Some(Error::Load),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.busy || self.loading {
            return;
        }
        self.picking = true;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(labels::CHOOSE_FOLDER.into()),
        });
        let runtime = self.domains.runtime.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let picked = match picker.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => {
                        let task = runtime.spawn(async move {
                            let path = fs::canonicalize(path).await.map_err(|_| ())?;
                            path.strip_prefix(root)
                                .map(|path| {
                                    if path.as_os_str().is_empty() {
                                        PathBuf::from(".")
                                    } else {
                                        path.to_path_buf()
                                    }
                                })
                                .map_err(|_| ())
                        });
                        Some(task.await.unwrap_or(Err(())).map_err(|_| Error::Invalid))
                    }
                    None => None,
                },
                Ok(Ok(None)) => None,
                _ => Some(Err(Error::Picker)),
            };
            let _ = weak.update_in(cx, |editor, window, cx| {
                editor.picking = false;
                match picked {
                    Some(Ok(path)) => {
                        editor.error = None;
                        editor.folder.update(cx, |input, cx| {
                            input.set_value(path.to_string_lossy().into_owned(), window, cx)
                        });
                    }
                    Some(Err(error)) => editor.error = Some(error),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.loading || self.picking {
            return;
        }
        let value = self.folder.read(cx).value().trim().to_owned();
        let request = SetProjectVaultRootInput {
            project_id: self.project_id.0.clone(),
            root: (!value.is_empty()).then(|| PathBuf::from(value)),
        };
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.set_project_vault_root(request).await });
        self.busy = true;
        self.error = None;
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |editor, window, cx| {
                editor.busy = false;
                match result {
                    Ok(Ok(_)) => window.close_dialog(cx),
                    Ok(Err(ProjectError::InvalidVaultRoot)) => editor.error = Some(Error::Invalid),
                    _ => editor.error = Some(Error::Save),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for VaultEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.loading || self.busy || self.picking || matches!(self.error, Some(Error::Load));
        let mut field = div().w_full().min_w_0().flex().flex_col().gap_2().child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .gap_2()
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&self.folder)
                            .aria_label(labels::FOLDER)
                            .disabled(disabled),
                    ),
                )
                .child(
                    div().flex_none().child(
                        Button::new("vault-choose")
                            .label(labels::CHOOSE_FOLDER)
                            .outline()
                            .disabled(disabled)
                            .on_click(cx.listener(|editor, _, window, cx| editor.choose_folder(window, cx))),
                    ),
                ),
        );
        if let Some(error) = self.error {
            let text = match error {
                Error::Load => labels::LOAD_FAILED,
                Error::Invalid => labels::INVALID_ROOT,
                Error::Save => labels::SAVE_FAILED,
                Error::Picker => labels::PICK_FAILED,
            };
            field = field.child(div().text_color(cx.theme().danger).child(text));
            if !matches!(error, Error::Invalid) {
                field = field.child(
                    Button::new("vault-retry")
                        .label(labels::RETRY)
                        .outline()
                        .disabled(self.busy || self.picking)
                        .on_click(cx.listener(move |editor, _, window, cx| match error {
                            Error::Load => editor.load(window, cx),
                            Error::Save => editor.save(window, cx),
                            Error::Picker => editor.choose_folder(window, cx),
                            Error::Invalid => {}
                        })),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(layout::settings_section(labels::FOLDER, None, field, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("vault-cancel")
                            .label(labels::CANCEL)
                            .outline()
                            .disabled(self.busy)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("vault-save")
                            .label(labels::SAVE)
                            .primary()
                            .disabled(disabled)
                            .on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx))),
                    ),
            )
    }
}
