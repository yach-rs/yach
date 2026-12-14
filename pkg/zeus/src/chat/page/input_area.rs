use corv::{DiscussSessionId, ProviderRuntimeState, ProviderRuntimeStatus};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement as _, SharedString, div, prelude::*, px};
use gpui_kit::component::ActiveTheme as _;

use super::{ChatPage, ChatPageEvent};
use crate::chat::composer::Composer;
use hades::utils::acp_registry;
use {
    crate::application::theme::ticket_heading, crate::components::Button, crate::components::ProviderMark,
    crate::labels::canvas, crate::labels::chat as labels,
};

impl ChatPage {
    /// Whether this session belongs to a phase that no longer accepts turns.
    pub(in crate::chat) fn phase_read_only(&self, id: DiscussSessionId) -> bool {
        let Some(link) = self.session_links.get(&id) else {
            return false;
        };
        let ticket = self
            .workshop_domains
            .as_ref()
            .and_then(|domains| domains.store.ticket(&link.ticket().id));
        link.phase_read_only(id, ticket.as_ref())
    }

    /// Whether this session's input is read-only.
    pub(super) fn read_only(&self, id: DiscussSessionId) -> bool {
        self.embedded_read_only
            || self.phase_read_only(id)
            || self.harness_driven.contains(&id)
            || self.pending_new_defaults.contains_key(&id)
    }

    /// The message input, or a plain statement of why there is none: never an input that cannot deliver.
    pub(super) fn render_input_area(
        &self,
        id: DiscussSessionId,
        composer: Option<Entity<Composer>>,
        attached: bool,
        has_provider_session: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| div().text_color(muted).child(text);
        if self.phase_read_only(id) {
            return div()
                .flex()
                .justify_end()
                .text_sm()
                .child(note(labels::PHASE_READ_ONLY))
                .into_any_element();
        }
        if self.is_disconnected(id) && !self.embedded_read_only && !self.harness_driven.contains(&id) {
            return div()
                .flex()
                .items_center()
                .gap_3()
                .when_some(self.reconnect_errors.get(&id), |row, error| {
                    row.child(div().text_color(muted).child(error.to_string()))
                })
                .child(div().flex_1())
                .child(
                    Button::new("chat-reconnect")
                        .label(labels::RECONNECT)
                        .outline()
                        .on_click(cx.listener(move |this, _, _, cx| this.reconnect(id, cx))),
                )
                .into_any_element();
        }
        if self.harness_driven.contains(&id) && self.embedded_session.is_none() {
            return div()
                .flex()
                .items_center()
                .gap_3()
                .child(note(canvas::HARNESS_DRIVING))
                .when(self.take_back_failed, |row| {
                    row.child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::TAKE_BACK_FAILED),
                    )
                })
                .child(
                    Button::new("chat-take-back")
                        .label(labels::TAKE_BACK)
                        .outline()
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPageEvent::TakeBack(id)))),
                )
                .into_any_element();
        }
        if self.pending_new_defaults.contains_key(&id) {
            let error = self
                .options
                .error
                .as_ref()
                .map(|error| error.to_string())
                .or_else(|| self.action_error.as_ref().map(|error| error.to_string()));
            return div()
                .flex()
                .items_center()
                .gap_3()
                .child(note(if self.options.error.is_some() || self.action_error.is_some() {
                    labels::OPTIONS_FAILED
                } else {
                    labels::OPTIONS_LOADING
                }))
                .when_some(error, |row, error| row.child(div().text_color(muted).child(error)))
                .when(self.options.error.is_some() || self.action_error.is_some(), |row| {
                    row.child(
                        Button::new("chat-defaults-retry")
                            .label(labels::RECONNECT)
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| this.retry_new_defaults(id, cx))),
                    )
                })
                .into_any_element();
        }
        let restoring_agent = self
            .pending_session_agent
            .as_ref()
            .is_some_and(|(session, _)| *session == id)
            && !self.embedded_read_only
            && !self.harness_driven.contains(&id)
            && !self.reconnect_errors.contains_key(&id);
        let composer = composer.filter(|_| attached);
        let loading = restoring_agent && self.options.error.is_none() && self.action_error.is_none();
        if let Some(composer) = &composer {
            composer.update(cx, |composer, cx| {
                composer.set_provider_options_loading(loading, cx);
            });
            if loading {
                return composer.clone().into_any_element();
            }
        }
        if restoring_agent {
            let error = self
                .options
                .error
                .as_ref()
                .map(|error| error.to_string())
                .or_else(|| self.action_error.as_ref().map(|error| error.to_string()));
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(note(if error.is_some() {
                            labels::OPTIONS_FAILED
                        } else {
                            labels::OPTIONS_LOADING
                        }))
                        .when_some(error.clone(), |row, error| {
                            row.child(div().text_color(muted).child(error))
                        })
                        .when(error.is_some(), |row| {
                            row.child(
                                Button::new("chat-agent-restore-retry")
                                    .label(labels::RECONNECT)
                                    .outline()
                                    .on_click(cx.listener(move |this, _, _, cx| this.retry_restore(id, cx))),
                            )
                        }),
                )
                .when_some(composer, |column, composer| column.child(composer))
                .into_any_element();
        }
        if self.read_only(id) {
            return note(canvas::HARNESS_DRIVING).into_any_element();
        }
        if let Some(composer) = composer {
            return composer.into_any_element();
        }
        if !has_provider_session && !self.created_sessions.contains(&id) {
            return note(labels::HISTORY_ONLY_SESSION).into_any_element();
        }
        note(labels::ATTACHING).into_any_element()
    }

    /// A grouped list of providers: one ruled row each, mark on the left, runtime status on the right.
    pub(super) fn render_provider_choices(
        &self,
        providers: &[ProviderRuntimeState],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
        let mut rows = div().flex().flex_col().border_t_1().border_color(border);
        for provider in providers {
            let name = provider.provider_name.clone();
            let status = match provider.status {
                ProviderRuntimeStatus::Running => labels::PROVIDER_RUNNING,
                ProviderRuntimeStatus::Starting => labels::PROVIDER_STARTING,
                ProviderRuntimeStatus::AutoRestarting => labels::PROVIDER_RESTARTING,
                ProviderRuntimeStatus::Stopped => labels::PROVIDER_STOPPED,
            };
            let mark = ProviderMark::new(
                acp_registry::icon(&name),
                acp_registry::display_name(&name)
                    .map(crate::labels::providers::provider_name)
                    .unwrap_or_else(|| name.clone()),
            );
            let launching = self.launching;
            rows = rows.child(
                div()
                    .id(SharedString::from(name.clone()))
                    .h(px(44.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(border)
                    .when(!launching, |row| row.cursor_pointer().hover(|style| style.bg(hover)))
                    .when(launching, |row| row.opacity(0.5))
                    .child(mark)
                    .child(div().flex_1())
                    .child(div().text_size(px(12.0)).text_color(muted).child(status))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.launching {
                            this.start_selected_provider_action(name.clone(), window, cx);
                        }
                    })),
            );
        }
        div()
            .w_full()
            .max_w(px(560.0))
            .flex()
            .flex_col()
            .gap_2()
            .child(ticket_heading(labels::START_TITLE))
            .child(div().text_color(muted).child(labels::CHOOSE_PROVIDER))
            .child(div().pt_2().child(rows))
    }
}
