//! Inline naming and persistence for a response saved from a transcript.

use corv::DiscussSessionId;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, WeakEntity, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};

use super::{ChatPage, session_title};
use hades::user::{
    CreateResponse, CreateSavedResponseInput, ResponseSourceSession, UserError, dispatch_create_saved_response,
};
use {
    crate::application::shell::services::DomainServices, crate::chat::view_model::TurnIdentity,
    crate::components::Button, crate::labels::chat as labels,
};

pub(super) struct PendingResponseSave {
    identity: TurnIdentity,
    message: String,
    source: ResponseSourceSession,
    session: DiscussSessionId,
}

pub(super) enum ResponseSaveEvent {
    Saved,
    Cancel,
}

pub(in crate::chat) struct ResponseSaveForm {
    input: Entity<InputState>,
    pending: PendingResponseSave,
    page: WeakEntity<ChatPage>,
    domains: Option<DomainServices>,
    busy: bool,
    error: Option<&'static str>,
}

impl EventEmitter<ResponseSaveEvent> for ResponseSaveForm {}

impl ResponseSaveForm {
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.input.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.error = Some(labels::RESPONSE_NAME_BLANK);
            cx.notify();
            return;
        }
        let Some(domains) = self.domains.clone() else {
            self.error = Some(labels::RESPONSES_UNAVAILABLE);
            cx.notify();
            return;
        };
        let mut source = self.pending.source.clone();
        if let Some(page) = self.page.upgrade()
            && let Some(info) = page.read(cx).session_info(self.pending.session)
        {
            source.title = session_title(info).to_owned();
        }
        let response = CreateResponse {
            name,
            message: self.pending.message.clone(),
            description: None,
            source_session: Some(source),
        };
        self.busy = true;
        self.error = None;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_create_saved_response(&requests, CreateSavedResponseInput { response }).await
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(_)) => cx.emit(ResponseSaveEvent::Saved),
                    Ok(Err(UserError::ResponseNameBlank)) => this.error = Some(labels::RESPONSE_NAME_BLANK),
                    Ok(Err(UserError::ResponseMessageBlank)) => this.error = Some(labels::RESPONSE_MESSAGE_BLANK),
                    _ => this.error = Some(labels::RESPONSE_SAVE_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for ResponseSaveForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(12.0))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .child(labels::SAVE_AS_RESPONSE)
            .child(
                Input::new(&self.input)
                    .aria_label(labels::RESPONSE_NAME)
                    .disabled(self.busy),
            )
            .children(
                self.error
                    .map(|error| div().text_color(theme.danger).child(error)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("save-response-confirm")
                            .primary()
                            .label(labels::SAVE_RESPONSE)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    )
                    .child(
                        Button::new("save-response-cancel")
                            .outline()
                            .label(labels::CANCEL)
                            .disabled(self.busy)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ResponseSaveEvent::Cancel))),
                    ),
            )
    }
}

impl ChatPage {
    pub(in crate::chat) fn open_response_save(
        &mut self,
        identity: TurnIdentity,
        message: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .response_form
            .as_ref()
            .is_some_and(|(_, form)| form.read(cx).busy)
        {
            return;
        }
        let Some(session) = self.current_session() else {
            return;
        };
        let title = self
            .session_info(session)
            .map(session_title)
            .unwrap_or(labels::DEFAULT_SESSION_NAME)
            .to_owned();
        self.response_save = Some(PendingResponseSave {
            identity,
            message,
            session,
            source: ResponseSourceSession { id: session, title },
        });
        self.response_form = None;
        self.response_form_events = None;
        cx.notify();
    }

    pub(super) fn prepare_response_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.response_save.take() else {
            return;
        };
        let identity = pending.identity.clone();
        let domains = self.workshop_domains.clone();
        let page = cx.weak_entity();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::RESPONSE_NAME));
        let form = cx.new(|_| ResponseSaveForm {
            input,
            pending,
            page,
            domains,
            busy: false,
            error: None,
        });
        self.response_form_events = Some(cx.subscribe(&form, |page, _, event, cx| {
            if matches!(event, ResponseSaveEvent::Saved) {
                for composer in page.composers.values() {
                    composer
                        .view
                        .update(cx, |composer, cx| composer.refresh_responses(cx));
                }
            }
            page.response_form = None;
            page.response_form_events = None;
            cx.notify();
        }));
        self.response_form = Some((identity, form));
    }
}
