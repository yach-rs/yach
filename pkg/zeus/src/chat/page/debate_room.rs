//! Presentation of the operator's shared room snapshot.

use corv::{
    AddOperatorCommentInput, ArchiveRoomInput, DebateContribution, DebateEndKind, DebateLedgerEntry, DebateMember,
    DebateOperatorRoomView, DebateOutcome, DebateProposalSummary, DebateRoomId, DebateRoomStatus, DeleteRoomInput,
    EndRoomInput, GetRoomInput, PauseRoomInput, ResumeRoomInput,
};
use gpui::{Anchor, Context, IntoElement, ParentElement as _, Styled as _, Window, div, prelude::*, px, relative};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, WindowExt as _,
    button::{ButtonVariant, ButtonVariants as _},
    input::Input,
    popover::Popover,
};
use hades::gate::ReadDebateBindingForRoomInput;
use hades::utils::config::load_chat_provider_settings;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

use super::ChatPage;
use crate::components::Button;
use crate::labels::debate as labels;

#[derive(Debug, PartialEq, Eq)]
enum RoomState {
    Live,
    Paused,
    Agreed,
    NoConsensus,
    Cancelled,
    Failed,
    Unavailable,
}

fn room_state(status: &DebateRoomStatus, outcome: Option<&DebateOutcome>) -> RoomState {
    match (status, outcome) {
        (DebateRoomStatus::Active, _) => RoomState::Live,
        (DebateRoomStatus::Paused, _) => RoomState::Paused,
        (DebateRoomStatus::Ended, Some(DebateOutcome::Consensus { .. })) => RoomState::Agreed,
        (DebateRoomStatus::Ended, Some(DebateOutcome::NoConsensus { .. })) => RoomState::NoConsensus,
        (DebateRoomStatus::Ended, Some(DebateOutcome::Cancelled)) => RoomState::Cancelled,
        (DebateRoomStatus::Ended, Some(DebateOutcome::Failed)) => RoomState::Failed,
        (DebateRoomStatus::Ended, None) => RoomState::Unavailable,
    }
}

fn deletion_allowed(supervised: bool, evidence_stored: bool) -> bool {
    supervised || evidence_stored
}

fn removal_allowed(
    status: &DebateRoomStatus,
    outcome: Option<&DebateOutcome>,
    delete: bool,
    supervised: bool,
    evidence_stored: bool,
) -> bool {
    matches!(status, DebateRoomStatus::Ended)
        && outcome.is_some()
        && (!delete || deletion_allowed(supervised, evidence_stored))
}

fn pause_control(status: &DebateRoomStatus) -> Option<bool> {
    match status {
        DebateRoomStatus::Active => Some(true),
        DebateRoomStatus::Paused => Some(false),
        DebateRoomStatus::Ended => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LedgerRow<'a> {
    Contribution(&'a DebateContribution),
    OperatorComment(&'a DebateContribution),
    Proposal(&'a DebateProposalSummary, i64),
}

/// Projects only the operator snapshot's shared ledger, never participant sessions.
fn ledger_rows(room: &DebateOperatorRoomView) -> Vec<LedgerRow<'_>> {
    room.ledger
        .iter()
        .map(|entry| match entry {
            DebateLedgerEntry::Contribution { contribution } if matches!(&contribution.speaker, DebateMember::User) => {
                LedgerRow::OperatorComment(contribution)
            }
            DebateLedgerEntry::Contribution { contribution } => LedgerRow::Contribution(contribution),
            DebateLedgerEntry::Proposal { proposal, timestamp } => LedgerRow::Proposal(proposal, *timestamp),
        })
        .collect()
}

impl ChatPage {
    fn confirm_debate_end(&mut self, room_id: DebateRoomId, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let (confirmed, receiver) = oneshot::channel();
        let confirmed = Arc::new(Mutex::new(Some(confirmed)));
        cx.spawn(async move |_, app| {
            if receiver.await.is_ok() {
                let _ = weak.update(app, |this, cx| this.end_debate(room_id, cx));
            }
        })
        .detach();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let on_confirm = confirmed.clone();
            alert
                .title(labels::END_CONFIRM_TITLE)
                .description(labels::END_CONFIRM_DESCRIPTION)
                .confirm()
                .ok_text(labels::END)
                .cancel_text(labels::CANCEL)
                .on_ok(move |_, _, _| {
                    if let Ok(mut sender) = on_confirm.lock()
                        && let Some(sender) = sender.take()
                    {
                        let _ = sender.send(());
                    }
                    true
                })
        });
    }

    fn end_debate(&mut self, room_id: DebateRoomId, cx: &mut Context<Self>) {
        let Some(domains) = &self.workshop_domains else { return };
        let Some(service) = domains.debate.clone() else { return };
        let store = domains.store.clone();
        let task = self.runtime.spawn(async move {
            service
                .end_room(EndRoomInput {
                    room_id,
                    reason: labels::END_REASON.to_owned(),
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if matches!(result, Ok(Ok(_))) {
                    store.invalidate_debate_room(room_id);
                } else {
                    this.tabs.debate_error = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_debate_evidence(&mut self, room_id: DebateRoomId, cx: &mut Context<Self>) {
        self.tabs.debate_evidence.remove(&room_id);
        self.tabs.debate_evidence_generation = self.tabs.debate_evidence_generation.wrapping_add(1);
        let generation = self.tabs.debate_evidence_generation;
        let Some(domains) = &self.workshop_domains else { return };
        let gate = domains.gate.clone();
        let task = self.runtime.spawn(async move {
            gate.read_debate_binding_for_room(ReadDebateBindingForRoomInput {
                room_id: room_id.0.0.to_string(),
            })
            .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.tabs.debate_evidence_generation != generation {
                    return;
                }
                let stored =
                    matches!(result, Ok(Ok(output)) if output.binding.as_ref().is_some_and(|binding| binding.evidence_stored));
                this.tabs.debate_evidence.insert(room_id, stored);
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_debate_removal(
        &mut self,
        room_id: DebateRoomId,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.weak_entity();
        let (confirmed, receiver) = oneshot::channel();
        let confirmed = Arc::new(Mutex::new(Some(confirmed)));
        cx.spawn(async move |_, app| {
            if receiver.await.is_ok() {
                let _ = weak.update(app, |this, cx| this.remove_debate_room(room_id, delete, cx));
            }
        })
        .detach();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let on_confirm = confirmed.clone();
            alert
                .title(if delete {
                    labels::DELETE_CONFIRM_TITLE
                } else {
                    labels::ARCHIVE_CONFIRM_TITLE
                })
                .description(if delete {
                    labels::DELETE_CONFIRM_DESCRIPTION
                } else {
                    labels::ARCHIVE_CONFIRM_DESCRIPTION
                })
                .confirm()
                .ok_text(if delete { labels::DELETE } else { labels::ARCHIVE })
                .cancel_text(labels::CANCEL)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, _| {
                    if let Ok(mut sender) = on_confirm.lock()
                        && let Some(sender) = sender.take()
                    {
                        let _ = sender.send(());
                    }
                    true
                })
        });
    }

    fn remove_debate_room(&mut self, room_id: DebateRoomId, delete: bool, cx: &mut Context<Self>) {
        let Some(domains) = &self.workshop_domains else { return };
        let Some(service) = domains.debate.clone() else { return };
        let gate = domains.gate.clone();
        let store = domains.store.clone();
        let bus = self.bus.clone();
        let task = self.runtime.spawn(async move {
            let room = service
                .get_room(GetRoomInput { room_id })
                .await
                .map_err(|_| ())?
                .room;
            if !removal_allowed(&room.status, room.outcome.as_ref(), false, false, false) {
                return Err(());
            }
            if delete {
                let supervised = load_chat_provider_settings(&bus)
                    .await
                    .ok()
                    .is_some_and(|settings| settings.supervised_debates.contains(&room_id));
                let evidence_stored = if supervised {
                    false
                } else {
                    gate.read_debate_binding_for_room(ReadDebateBindingForRoomInput {
                        room_id: room_id.0.0.to_string(),
                    })
                    .await
                    .ok()
                    .and_then(|output| output.binding)
                    .is_some_and(|binding| binding.evidence_stored)
                };
                if !removal_allowed(&room.status, room.outcome.as_ref(), true, supervised, evidence_stored) {
                    return Err(());
                }
                service
                    .delete_room(DeleteRoomInput { room_id })
                    .await
                    .map_err(|_| ())?;
            } else {
                service
                    .archive_room(ArchiveRoomInput { room_id })
                    .await
                    .map_err(|_| ())?;
            }
            Ok(())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if matches!(result, Ok(Ok(()))) {
                    store.invalidate_debate_room(room_id);
                    store.invalidate_debate_rooms();
                } else {
                    this.tabs.debate_error = true;
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Controls and state for the selected room's view bar.
    pub(crate) fn render_debate_view_bar(
        &mut self,
        room_id: DebateRoomId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut bar = div().flex().items_center().gap_2();
        let Some(room) = self
            .workshop_domains
            .as_ref()
            .and_then(|domains| domains.store.debate_room(room_id))
        else {
            return bar.child(labels::ROOM_LOAD_FAILED);
        };
        let (label, color) = match room_state(&room.status, room.outcome.as_ref()) {
            RoomState::Live => (labels::LIVE, cx.theme().cyan),
            RoomState::Paused => (labels::PAUSED, cx.theme().muted_foreground),
            RoomState::Agreed => (labels::AGREED, cx.theme().success),
            RoomState::NoConsensus => (labels::NO_CONSENSUS, cx.theme().warning),
            RoomState::Cancelled => (labels::CANCELLED, cx.theme().muted_foreground),
            RoomState::Failed => (labels::FAILED, cx.theme().danger),
            RoomState::Unavailable => (labels::ROOM_LOAD_FAILED, cx.theme().muted_foreground),
        };
        bar = bar
            .child(room.question.clone())
            .child(div().text_color(color).child(label));
        let pause = pause_control(&room.status);
        if let Some(pause) = pause {
            bar = bar.child(
                Button::new("debate-pause-resume")
                    .label(if pause { labels::PAUSE } else { labels::RESUME })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_debate_paused(room_id, pause, cx))),
            );
            bar = bar.child(
                Button::new("debate-end")
                    .label(labels::END)
                    .on_click(cx.listener(move |this, _, window, cx| this.confirm_debate_end(room_id, window, cx))),
            );
            let weak = cx.weak_entity();
            let on_open = weak.clone();
            bar = bar.child(
                Popover::new("debate-more-menu")
                    .anchor(Anchor::TopRight)
                    .open(self.tabs.debate_menu_open)
                    .on_open_change(move |open, _, cx| {
                        let _ = on_open.update(cx, |page, cx| {
                            page.tabs.debate_menu_open = *open;
                            cx.notify();
                        });
                    })
                    .trigger(
                        Button::new("debate-more")
                            .ghost()
                            .icon(IconName::Ellipsis)
                            .accessibility_label(labels::MORE)
                            .tooltip(labels::MORE),
                    )
                    .content(move |_, _, _| {
                        let weak = weak.clone();
                        div()
                            .child(
                                Button::new("debate-more-room")
                                    .label(labels::ROOM)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak.update(cx, |page, cx| {
                                            page.tabs
                                                .debate_sidebars
                                                .insert(room_id, Default::default());
                                            page.tabs.debate_menu_open = false;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .into_any_element()
                    }),
            );
        }
        bar
    }

    fn set_debate_paused(&mut self, room_id: DebateRoomId, pause: bool, cx: &mut Context<Self>) {
        let Some(domains) = &self.workshop_domains else { return };
        let Some(service) = domains.debate.clone() else { return };
        let store = domains.store.clone();
        let task = self.runtime.spawn(async move {
            if pause {
                service
                    .pause_room(PauseRoomInput { room_id })
                    .await
                    .map(|_| ())
            } else {
                service
                    .resume_room(ResumeRoomInput { room_id })
                    .await
                    .map(|_| ())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if matches!(result, Ok(Ok(()))) {
                    store.invalidate_debate_room(room_id);
                } else {
                    this.tabs.debate_error = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_debate_room(
        &mut self,
        room_id: DebateRoomId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if !self.tabs.debate_inputs.contains_key(&room_id) {
            cx.defer_in(window, move |this, window, cx| {
                this.tabs
                    .debate_inputs
                    .entry(room_id)
                    .or_insert_with(|| cx.new(|cx| super::InputState::new(window, cx).placeholder(labels::COMMENT)));
                cx.notify();
            });
        }
        let mut body = div().flex().flex_col().gap_3().flex_1().min_h_0();
        let Some(room) = self
            .workshop_domains
            .as_ref()
            .and_then(|domains| domains.store.debate_room(room_id))
        else {
            return body.child(labels::ROOM_LOAD_FAILED);
        };
        let status = match room_state(&room.status, room.outcome.as_ref()) {
            RoomState::Live => labels::LIVE,
            RoomState::Paused => labels::PAUSED,
            RoomState::Agreed => labels::AGREED,
            RoomState::NoConsensus => labels::NO_CONSENSUS,
            RoomState::Cancelled => labels::CANCELLED,
            RoomState::Failed => labels::FAILED,
            RoomState::Unavailable => labels::ROOM_LOAD_FAILED,
        };
        body = body.child(room.question.clone()).child(status);
        body = body.child(self.render_debate_ledger(room_id, &room, cx));
        body = self.render_debate_result(body, room_id, &room, cx);
        body = self.render_debate_composer(body, room_id, &room, cx);
        if self.tabs.debate_error {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::ACTION_FAILED),
            );
        }
        let mut state = self
            .tabs
            .debate_sidebars
            .remove(&room_id)
            .unwrap_or_default();
        let closed = state.is_closed();
        let sidebar = if closed {
            None
        } else {
            Some(super::debate_sidebar::render_debate_sidebar(
                self, room_id, &room, &mut state, window, cx,
            ))
        };
        self.tabs.debate_sidebars.insert(room_id, state);
        let reopen = Button::new("debate-sidebar-open")
            .label(labels::ROOM)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tabs
                    .debate_sidebars
                    .insert(room_id, Default::default());
                cx.notify();
            }));
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .child(body)
            .children(sidebar)
            .children(closed.then_some(reopen))
    }

    fn render_debate_ledger(
        &self,
        room_id: DebateRoomId,
        room: &DebateOperatorRoomView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut ledger = div()
            .id("debate-ledger")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, entry) in ledger_rows(room).into_iter().enumerate() {
            match entry {
                LedgerRow::Contribution(contribution) | LedgerRow::OperatorComment(contribution) => {
                    let speaker = match &contribution.speaker {
                        DebateMember::User => labels::YOU.to_owned(),
                        DebateMember::Participant(id) => room
                            .participants
                            .iter()
                            .find(|participant| participant.participant.id == *id)
                            .map(|participant| {
                                labels::participant(&participant.participant.label, &participant.participant.roles)
                            })
                            .unwrap_or_default(),
                    };
                    let is_user = matches!(&contribution.speaker, DebateMember::User);
                    ledger = ledger.child(
                        div()
                            .flex()
                            .flex_col()
                            .when(is_user, |row| row.items_end())
                            .child(
                                div().flex().gap_2().child(speaker).child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(labels::timestamp(contribution.timestamp)),
                                ),
                            )
                            .child(crate::components::markdown::markdown(
                                ("debate-entry", index),
                                contribution.markdown.clone(),
                            )),
                    );
                }
                LedgerRow::Proposal(proposal, timestamp) => {
                    let proposal_id = proposal.id;
                    let detail = room
                        .proposals
                        .iter()
                        .enumerate()
                        .find(|(_, item)| item.id == proposal_id);
                    let mut card = div()
                        .flex()
                        .flex_col()
                        .border_1()
                        .border_color(cx.theme().border);
                    if let Some((number, detail)) = detail {
                        ledger = ledger.child(
                            div()
                                .flex()
                                .justify_center()
                                .gap_2()
                                .text_color(cx.theme().muted_foreground)
                                .child(labels::proposal_announced(number + 1))
                                .child(labels::timestamp(timestamp)),
                        );
                        let total = detail.agree.len() + detail.disagree.len() + detail.undecided.len();
                        let denominator = total.max(1) as f32;
                        let tally = div()
                            .flex()
                            .w_full()
                            .h(px(5.0))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(detail.agree.len() as f32 / denominator))
                                    .bg(cx.theme().success),
                            )
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(detail.disagree.len() as f32 / denominator))
                                    .bg(cx.theme().danger),
                            )
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(detail.undecided.len() as f32 / denominator))
                                    .bg(cx.theme().muted_foreground),
                            );
                        card = card
                            .child(labels::proposal_number(number + 1))
                            .child(detail.title.clone())
                            .child(detail.answer.clone())
                            .child(tally)
                            .child(labels::positions(
                                detail.agree.len(),
                                detail.disagree.len(),
                                detail.undecided.len(),
                            ));
                    } else {
                        card = card.child(proposal.title.clone());
                    }
                    ledger = ledger.child(
                        card.child(
                            Button::new(("debate-proposal-view", index))
                                .label(labels::VIEW)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let state = this.tabs.debate_sidebars.entry(room_id).or_default();
                                    super::debate_sidebar::open_proposal(state, proposal_id);
                                    cx.notify();
                                })),
                        ),
                    );
                }
            }
        }
        if let Some(holder) = &room.mic_holder {
            let name = match holder {
                DebateMember::User => labels::YOU.to_owned(),
                DebateMember::Participant(id) => room
                    .participants
                    .iter()
                    .find(|participant| participant.participant.id == *id)
                    .map(|participant| participant.participant.label.clone())
                    .unwrap_or_default(),
            };
            if !name.is_empty() {
                ledger = ledger.child(
                    div()
                        .flex()
                        .justify_center()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::holds_mic(&name)),
                );
            }
        }
        ledger
    }

    fn render_debate_result(
        &self,
        mut body: gpui::Div,
        room_id: DebateRoomId,
        room: &DebateOperatorRoomView,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if removal_allowed(&room.status, room.outcome.as_ref(), false, false, false) {
            let Some(outcome) = &room.outcome else { unreachable!() };
            match outcome {
                DebateOutcome::Consensus {
                    proposal_id,
                    answer,
                    backers,
                } => {
                    let proposal_id = *proposal_id;
                    let mut card = div()
                        .flex()
                        .flex_col()
                        .border_1()
                        .border_color(cx.theme().success)
                        .child(labels::AGREED_ANSWER)
                        .child(answer.clone())
                        .child(labels::BACKED_BY);
                    for member in backers {
                        let name = match member {
                            DebateMember::User => labels::YOU.to_owned(),
                            DebateMember::Participant(id) => room
                                .participants
                                .iter()
                                .find(|p| p.participant.id == *id)
                                .map(|p| p.participant.label.clone())
                                .unwrap_or_default(),
                        };
                        card = card.child(name);
                    }
                    card = card.child(
                        Button::new("debate-agreed-proposal")
                            .label(labels::VIEW_PROPOSAL)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let state = this.tabs.debate_sidebars.entry(room_id).or_default();
                                super::debate_sidebar::open_proposal(state, proposal_id);
                                cx.notify();
                            })),
                    );
                    body = body.child(card);
                }
                DebateOutcome::NoConsensus { reason, end_kind } => {
                    let ended_by = match end_kind {
                        DebateEndKind::UserEnded => labels::ENDED_BY_YOU,
                        DebateEndKind::Timeout => labels::ENDED_BY_TIMEOUT,
                    };
                    let mut card = div()
                        .flex()
                        .flex_col()
                        .border_1()
                        .border_color(cx.theme().warning)
                        .child(labels::NO_CONSENSUS)
                        .child(ended_by)
                        .child(reason.clone());
                    for proposal in room.proposals.iter().filter(|proposal| proposal.active) {
                        card = card.child(proposal.title.clone()).child(labels::positions(
                            proposal.agree.len(),
                            proposal.disagree.len(),
                            proposal.undecided.len(),
                        ));
                    }
                    body = body.child(card);
                }
                DebateOutcome::Cancelled | DebateOutcome::Failed => {}
            }
            let can_delete = deletion_allowed(
                self.debate_is_supervised(room_id),
                self.tabs
                    .debate_evidence
                    .get(&room_id)
                    .copied()
                    .unwrap_or(false),
            );
            let archive = Button::new("debate-archive")
                .label(labels::ARCHIVE)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.confirm_debate_removal(room_id, false, window, cx)),
                );
            let delete = Button::new("debate-delete")
                .label(labels::DELETE)
                .disabled(!can_delete)
                .tooltip(labels::DELETE_UNAVAILABLE)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.confirm_debate_removal(room_id, true, window, cx)),
                );
            body = body.child(div().flex().gap_2().child(archive).child(delete));
            if !can_delete {
                body = body.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::DELETE_UNAVAILABLE),
                );
            }
        }
        body
    }

    fn render_debate_composer(
        &self,
        mut body: gpui::Div,
        room_id: DebateRoomId,
        room: &DebateOperatorRoomView,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if !matches!(&room.status, DebateRoomStatus::Ended)
            && let Some(input) = self.tabs.debate_inputs.get(&room_id)
        {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(input).aria_label(labels::COMMENT)),
                    )
                    .child(
                        Button::new("debate-comment-send")
                            .label(labels::SEND)
                            .disabled(
                                self.tabs.debate_sending
                                    || self
                                        .workshop_domains
                                        .as_ref()
                                        .is_none_or(|domains| domains.debate.is_none()),
                            )
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.send_debate_comment(room_id, window, cx)),
                            ),
                    ),
            );
        }
        body
    }

    fn send_debate_comment(&mut self, room_id: DebateRoomId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.debate_sending {
            return;
        }
        let Some(input) = self.tabs.debate_inputs.get(&room_id).cloned() else {
            return;
        };
        let content = input.read(cx).value().to_string();
        if content.trim().is_empty() {
            return;
        }
        let Some(domains) = &self.workshop_domains else { return };
        let Some(service) = domains.debate.clone() else { return };
        let store = domains.store.clone();
        self.tabs.debate_sending = true;
        self.tabs.debate_error = false;
        let sent = content.clone();
        let task = self.runtime.spawn(async move {
            service
                .add_operator_comment(AddOperatorCommentInput { room_id, content: sent })
                .await
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.tabs.debate_sending = false;
                if matches!(result, Ok(Ok(_))) {
                    if input.read(cx).value().as_ref() == content.as_str() {
                        input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
                    }
                    store.invalidate_debate_room(room_id);
                } else {
                    this.tabs.debate_error = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use corv::{
        DebateContribution, DebateEndKind, DebateLedgerEntry, DebateMember, DebateOperatorRoomView, DebateOutcome,
        DebateParticipantId, DebatePolicyCombinator, DebateProposalId, DebateProposalSummary, DebateRolePolicy,
        DebateRoomConfig, DebateRoomId, DebateRoomStatus,
    };

    use super::{LedgerRow, RoomState, deletion_allowed, ledger_rows, pause_control, removal_allowed, room_state};

    #[test]
    fn gate_room_projection_exposes_only_shared_ledger_entries() {
        let policy = DebateRolePolicy {
            roles: vec![],
            rules: vec![],
            combinator: DebatePolicyCombinator::All,
        };
        let participant = DebateContribution {
            speaker: DebateMember::Participant(DebateParticipantId::new()),
            timestamp: 1,
            markdown: "shared contribution".into(),
        };
        let comment = DebateContribution {
            speaker: DebateMember::User,
            timestamp: 2,
            markdown: "operator comment".into(),
        };
        let proposal = DebateProposalSummary {
            id: DebateProposalId::new(),
            title: "proposal".into(),
        };
        let room = DebateOperatorRoomView {
            id: DebateRoomId::new(),
            question: "gate question".into(),
            config: DebateRoomConfig::new(1, policy),
            status: DebateRoomStatus::Active,
            archived: false,
            participants: vec![],
            ledger: vec![
                DebateLedgerEntry::Contribution {
                    contribution: participant.clone(),
                },
                DebateLedgerEntry::Proposal {
                    proposal: proposal.clone(),
                    timestamp: 3,
                },
                DebateLedgerEntry::Contribution {
                    contribution: comment.clone(),
                },
            ],
            proposals: vec![],
            queue: vec![],
            mic_holder: None,
            mic_remaining_secs: None,
            outcome: None,
        };
        assert_eq!(
            ledger_rows(&room),
            vec![
                LedgerRow::Contribution(&participant),
                LedgerRow::Proposal(&proposal, 3),
                LedgerRow::OperatorComment(&comment),
            ]
        );
    }

    #[test]
    fn deletion_requires_supervised_provenance_or_stored_gate_evidence() {
        assert!(!deletion_allowed(false, false));
        assert!(deletion_allowed(true, false));
        assert!(deletion_allowed(false, true));
        assert!(deletion_allowed(true, true));
    }

    #[test]
    fn terminal_archive_and_fresh_delete_authority_are_required_at_effect_boundary() {
        let outcome = DebateOutcome::Cancelled;
        for status in [DebateRoomStatus::Active, DebateRoomStatus::Paused] {
            assert!(!removal_allowed(&status, Some(&outcome), false, false, false));
            assert!(!removal_allowed(&status, Some(&outcome), true, true, true));
        }
        assert!(!removal_allowed(&DebateRoomStatus::Ended, None, false, false, false));
        assert!(removal_allowed(
            &DebateRoomStatus::Ended,
            Some(&outcome),
            false,
            false,
            false
        ));
        assert!(removal_allowed(
            &DebateRoomStatus::Ended,
            Some(&outcome),
            true,
            false,
            true
        ));
        assert!(!removal_allowed(
            &DebateRoomStatus::Ended,
            Some(&outcome),
            true,
            false,
            false
        ));
    }

    #[test]
    fn terminal_state_requires_an_outcome_and_distinguishes_each_result() {
        let status = DebateRoomStatus::Ended;
        assert_eq!(room_state(&status, None), RoomState::Unavailable);
        let agreed = DebateOutcome::Consensus {
            proposal_id: DebateProposalId::new(),
            answer: "accepted answer".into(),
            backers: vec![],
        };
        let no_consensus = DebateOutcome::NoConsensus {
            reason: "deadline".into(),
            end_kind: DebateEndKind::Timeout,
        };
        assert_eq!(room_state(&status, Some(&agreed)), RoomState::Agreed);
        assert_eq!(room_state(&status, Some(&no_consensus)), RoomState::NoConsensus);
        assert_eq!(
            room_state(&status, Some(&DebateOutcome::Cancelled)),
            RoomState::Cancelled
        );
        assert_eq!(room_state(&status, Some(&DebateOutcome::Failed)), RoomState::Failed);
    }

    #[test]
    fn active_and_paused_states_do_not_invent_a_terminal_result() {
        assert_eq!(room_state(&DebateRoomStatus::Active, None), RoomState::Live);
        assert_eq!(room_state(&DebateRoomStatus::Paused, None), RoomState::Paused);
        assert_eq!(pause_control(&DebateRoomStatus::Active), Some(true));
        assert_eq!(pause_control(&DebateRoomStatus::Paused), Some(false));
        assert_eq!(pause_control(&DebateRoomStatus::Ended), None);
    }
}
