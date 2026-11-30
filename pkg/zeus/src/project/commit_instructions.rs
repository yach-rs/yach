//! Project commit-message instructions editor.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Textarea, TextareaState},
};
use hades::project::{GetCommitInstructionsInput, SetCommitInstructionsInput, dispatch_get_commit_instructions};
use hades::ticket::ProjectId;

use crate::application::shell::services::DomainServices;
use crate::components::{Button, WindowExt as _, layout};
use crate::labels::project_view as labels;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Loading,
    LoadFailed,
    Ready,
    Saving,
    SaveFailed,
}

pub(crate) fn open(window: &mut Window, cx: &mut App, domains: DomainServices, project_id: ProjectId) {
    if window.has_active_dialog(cx) {
        return;
    }
    let editor = cx.new(|cx| CommitInstructionsEditor {
        input: cx.new(|cx| TextareaState::new(window, cx).rows(4)),
        domains,
        project_id,
        state: State::Loading,
    });
    let weak = editor.downgrade();
    let body = editor.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let weak = weak.clone();
        dialog
            .title(labels::COMMIT_INSTRUCTIONS)
            .centered()
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| {
                weak.read_with(cx, |editor, _| editor.state != State::Saving)
                    .unwrap_or(true)
            })
            .child(body.clone())
    });
    editor.update(cx, |editor, cx| editor.load(window, cx));
}

struct CommitInstructionsEditor {
    input: Entity<TextareaState>,
    domains: DomainServices,
    project_id: ProjectId,
    state: State,
}

impl CommitInstructionsEditor {
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = State::Loading;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_get_commit_instructions(&requests, GetCommitInstructionsInput { project_id }).await
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |editor, window, cx| {
                match result {
                    Ok(Ok(output)) => {
                        editor.input.update(cx, |input, cx| {
                            input.set_value(output.instructions.text.unwrap_or_default(), window, cx)
                        });
                        editor.state = State::Ready;
                    }
                    _ => editor.state = State::LoadFailed,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Ready | State::SaveFailed) {
            return;
        }
        self.state = State::Saving;
        let input = SetCommitInstructionsInput {
            project_id: self.project_id.0.clone(),
            text: self.input.read(cx).value().to_string(),
        };
        let service = self.domains.project.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { service.set_commit_instructions(input).await });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |editor, window, cx| {
                if matches!(result, Ok(Ok(_))) {
                    editor.state = State::Ready;
                    window.close_dialog(cx);
                } else {
                    editor.state = State::SaveFailed;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for CommitInstructionsEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(labels::COMMIT_INSTRUCTIONS_NOTE);
        if self.state == State::Loading {
            body = body.child(layout::loading_line(labels::COMMIT_INSTRUCTIONS_LOADING, cx));
        } else if self.state != State::LoadFailed {
            body = body.child(Textarea::new(&self.input).disabled(self.state == State::Saving));
        }
        if matches!(self.state, State::LoadFailed | State::SaveFailed) {
            let failed_load = self.state == State::LoadFailed;
            body = body
                .child(div().text_color(cx.theme().danger).child(if failed_load {
                    labels::COMMIT_INSTRUCTIONS_LOAD_FAILED
                } else {
                    labels::COMMIT_INSTRUCTIONS_SAVE_FAILED
                }))
                .child(
                    Button::new("commit-instructions-retry")
                        .label(labels::COMMIT_INSTRUCTIONS_RETRY)
                        .outline()
                        .small()
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            if failed_load {
                                editor.load(window, cx);
                            } else {
                                editor.save(window, cx);
                            }
                        })),
                );
        }
        body.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("commit-instructions-cancel")
                        .label(labels::COMMIT_INSTRUCTIONS_CANCEL)
                        .outline()
                        .disabled(self.state == State::Saving)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("commit-instructions-save")
                        .label(labels::COMMIT_INSTRUCTIONS_SAVE)
                        .primary()
                        .disabled(!matches!(self.state, State::Ready | State::SaveFailed))
                        .on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx))),
                ),
        )
    }
}
