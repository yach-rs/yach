use aves::machine::messages::{RenameMachineInput, dispatch_rename_machine};
use gpui::{App, Context, Entity, IntoElement, Render, Window, div, prelude::*, px};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use hermes::GlobalUnit;

use crate::application::shell::services::DomainServices;
use crate::components::layout::{hint, settings_section};
use crate::components::{Button, machine_row::stored_machine_status};
use crate::labels::machines as labels;

struct MachineName {
    domains: DomainServices,
    name: Option<String>,
    input: Option<Entity<InputState>>,
    saving: bool,
    note: Option<String>,
}

impl MachineName {
    fn load(&mut self, cx: &mut Context<Self>) {
        let domains = self.domains.clone();
        let task = domains
            .runtime
            .clone()
            .spawn(async move { stored_machine_status(&domains).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(status)) => view.name = Some(status.inventory.local.name),
                    _ => view.note = Some(labels::LOAD_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            self.note = Some(labels::RENAME_EMPTY.to_owned());
            cx.notify();
            return;
        }
        self.saving = true;
        self.note = Some(labels::RENAMING.to_owned());
        let requests = self.domains.requests.clone();
        let selected = name.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_rename_machine(&requests, RenameMachineInput { name }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.saving = false;
                view.note = Some(match result {
                    Ok(Ok(_)) => {
                        view.name = Some(selected);
                        view.domains.store.invalidate_global(GlobalUnit::Machine);
                        labels::RENAMED.to_owned()
                    }
                    Ok(Err(error)) => labels::rename_failed(&error.to_string()),
                    Err(_) => labels::OPERATION_INTERRUPTED.to_owned(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for MachineName {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_2();
        if let Some(name) = &self.name {
            let input = self
                .input
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        let mut state = InputState::new(window, cx);
                        state.set_value(name.clone(), window, cx);
                        state
                    })
                })
                .clone();
            let field = input.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Input::new(&input).aria_label(labels::NAME).w(px(220.0)))
                    .child(
                        Button::new("settings-machines-rename")
                            .outline()
                            .label(labels::RENAME)
                            .disabled(self.saving)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let name = field.read(cx).value().trim().to_owned();
                                view.rename(name, cx);
                            })),
                    ),
            );
        } else if self.note.is_some() {
            body = body.child(
                Button::new("settings-machines-retry")
                    .text()
                    .label(labels::RETRY)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.note = None;
                        view.load(cx);
                        cx.notify();
                    })),
            );
        } else {
            body = body.child(labels::LOADING);
        }
        let body = body.children(self.note.as_ref().map(|note| hint(note.clone(), cx)));
        settings_section(labels::THIS_MACHINE, None, body, cx)
    }
}

pub(super) fn view(cx: &mut App, domains: DomainServices) -> gpui::AnyView {
    cx.new(|cx| {
        let mut view = MachineName {
            domains,
            name: None,
            input: None,
            saving: false,
            note: None,
        };
        view.load(cx);
        view
    })
    .into()
}
