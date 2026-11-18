use corv::DiscussSessionId;
use gpui::{
    AsyncWindowContext, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, VisualContext as _,
    Window, div, prelude::*,
};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use tokio::runtime::Handle;

use crate::application_ui::{components::Button, labels::project_view as labels};
use crate::bridges::DiscussBridge;

/// Retained one-off input for the project's Manage session.
pub(super) struct SonyaBar {
    input: Entity<InputState>,
    bridge: DiscussBridge,
    runtime: Handle,
    session: Option<DiscussSessionId>,
    sending: bool,
    failed: bool,
    failed_request: Option<String>,
    waiting_request: bool,
    window: AsyncWindowContext,
}

impl SonyaBar {
    pub(super) fn new(bridge: DiscussBridge, runtime: Handle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::STEER));
        Self {
            input,
            bridge,
            runtime,
            session: None,
            sending: false,
            failed: false,
            failed_request: None,
            waiting_request: false,
            window: window.to_async(cx),
        }
    }

    pub(super) fn bind(&mut self, session: Option<DiscussSessionId>, cx: &mut Context<Self>) {
        self.session = session;
        if session.is_some() && self.waiting_request && !self.sending {
            self.waiting_request = false;
            if let Some(text) = self.failed_request.take() {
                self.ask(text, cx);
            }
        }
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        self.send_text(text, true, cx);
    }

    pub(super) fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        self.send_text(text, false, cx);
    }

    fn send_text(&mut self, text: String, draft: bool, cx: &mut Context<Self>) {
        if self.session.is_none() || self.sending || (!draft && self.failed_request.is_some()) {
            if !draft && self.failed_request.is_none() {
                self.waiting_request = self.session.is_none();
                self.failed_request = Some(text);
            }
            self.failed = true;
            cx.notify();
            return;
        }
        let Some(session) = self.session else { return };
        if text.trim().is_empty() {
            return;
        }
        self.sending = true;
        self.failed = false;
        let bridge = self.bridge.clone();
        let sent = text.clone();
        let task = self
            .runtime
            .spawn(async move { bridge.send_user_turn(session, sent).await });
        let mut window = self.window.clone();
        cx.spawn(async move |weak, _| {
            let result = task.await;
            let Some(entity) = weak.upgrade() else { return };
            let _ = window.update_window_entity(&entity, |bar, window, cx| {
                bar.sending = false;
                bar.failed = !matches!(result, Ok(Ok(_)));
                if bar.failed && !draft {
                    bar.failed_request = Some(text.clone());
                }
                if !bar.failed && !draft {
                    bar.failed_request = None;
                }
                if !bar.failed && draft && bar.input.read(cx).value().as_ref() == text.as_str() {
                    bar.input
                        .update(cx, |input, cx| input.set_value(String::new(), window, cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for SonyaBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().flex().gap_3().child(Input::new(&self.input)).child(
                    Button::new("sonya-send")
                        .icon(super::frame::send_icon())
                        .label(labels::SONYA_SEND)
                        .primary()
                        .disabled(self.session.is_none() || self.sending)
                        .on_click(cx.listener(|bar, _, _, cx| bar.send(cx))),
                ),
            )
            .children(self.failed.then_some(labels::SONYA_SEND_FAILED))
            .children(self.failed_request.clone().map(|text| {
                div().child(text).child(
                    Button::new("sonya-retry-request")
                        .label(labels::MANAGE_RETRY)
                        .disabled(self.session.is_none() || self.sending)
                        .on_click(cx.listener(|bar, _, _, cx| {
                            if let Some(text) = bar.failed_request.take() {
                                bar.ask(text, cx);
                            }
                        })),
                )
            }))
    }
}
