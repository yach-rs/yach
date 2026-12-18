//! Policy helpers for the room's supplemental sidebar.

use std::{cell::RefCell, rc::Rc};

use corv::{
    CastUserVoteInput, DebateMember, DebateOperatorRoomView, DebateOutcome, DebateParticipantId, DebateProposalId,
    DebateProposalView, DebateRoomId, DebateRoomStatus, GrantMicInput, ReorderQueueInput, SetMutedInput,
};
use gpui::{AnyElement, Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, prelude::*};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};

use super::ChatPage;
use crate::{
    chat::tool_rail::{PanelClick, PanelNav, render_panel},
    components::{Button, markdown::markdown},
    labels::debate as labels,
};

/// Retained navigation state shared with sidebar callbacks.
#[derive(Default, Clone)]
pub(super) struct DebateSidebarState(Rc<RefCell<SidebarSelection>>);

impl DebateSidebarState {
    /// Whether the panel's close control was activated; the host owns its removal.
    pub(super) fn is_closed(&self) -> bool {
        self.0.borrow().closed
    }
}

#[derive(Default)]
struct SidebarSelection {
    proposal: Option<DebateProposalId>,
    queue_focus: Option<usize>,
    participant_menu: Option<DebateParticipantId>,
    closed: bool,
    failed: bool,
}

/// Navigate to a proposal without changing the room.
pub(super) fn open_proposal(state: &mut DebateSidebarState, proposal_id: DebateProposalId) {
    let mut selection = state.0.borrow_mut();
    selection.proposal = Some(proposal_id);
    selection.participant_menu = None;
    selection.queue_focus = None;
    selection.closed = false;
}

#[derive(Clone)]
struct QueueDrag {
    index: usize,
    label: String,
}

impl Render for QueueDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.label.clone())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OperatorAction {
    Vote(DebateProposalId, bool),
    Grant(DebateParticipantId),
    Mute(DebateParticipantId, bool),
    Reorder(Vec<DebateParticipantId>),
}

fn admitted_vote(room: &DebateOperatorRoomView, proposal_id: DebateProposalId, agree: bool) -> Option<OperatorAction> {
    room.proposals
        .iter()
        .find(|proposal| proposal.id == proposal_id)
        .filter(|proposal| user_can_vote(room, proposal))
        .map(|_| OperatorAction::Vote(proposal_id, agree))
}

fn admitted_grant(room: &DebateOperatorRoomView, id: DebateParticipantId) -> Option<OperatorAction> {
    (matches!(room.status, DebateRoomStatus::Active)
        && room.queue.contains(&DebateMember::Participant(id))
        && room
            .participants
            .iter()
            .any(|p| p.participant.id == id && !p.muted))
    .then_some(OperatorAction::Grant(id))
}

fn admitted_mute(room: &DebateOperatorRoomView, id: DebateParticipantId) -> Option<OperatorAction> {
    if matches!(room.status, DebateRoomStatus::Ended) {
        return None;
    }
    room.participants
        .iter()
        .find(|p| p.participant.id == id)
        .map(|participant| OperatorAction::Mute(id, !participant.muted))
}

fn dispatch(
    page: &mut ChatPage,
    room_id: DebateRoomId,
    state: DebateSidebarState,
    action: OperatorAction,
    cx: &mut Context<ChatPage>,
) {
    let Some(domains) = page.workshop_domains.clone() else {
        return;
    };
    let Some(service) = domains.debate.clone() else { return };
    // A vote must still be eligible at the effect boundary, not just when the button was painted.
    let admitted = domains
        .store
        .debate_room(room_id)
        .is_some_and(|room| match &action {
            OperatorAction::Vote(id, agree) => admitted_vote(&room, *id, *agree).as_ref() == Some(&action),
            OperatorAction::Grant(id) => admitted_grant(&room, *id).as_ref() == Some(&action),
            OperatorAction::Mute(id, _) => admitted_mute(&room, *id).as_ref() == Some(&action),
            OperatorAction::Reorder(_) => !matches!(room.status, DebateRoomStatus::Ended),
        });
    if !admitted {
        return;
    }
    let task = domains.runtime.spawn(async move {
        match action {
            OperatorAction::Vote(proposal_id, agree) => service
                .cast_user_vote(CastUserVoteInput {
                    room_id,
                    proposal_id,
                    agree,
                })
                .await
                .map(|_| ()),
            OperatorAction::Grant(member) => service
                .grant_mic(GrantMicInput { room_id, member })
                .await
                .map(|_| ()),
            OperatorAction::Mute(participant_id, muted) => service
                .set_muted(SetMutedInput {
                    room_id,
                    participant_id,
                    muted,
                })
                .await
                .map(|_| ()),
            OperatorAction::Reorder(queue) => service
                .reorder_queue(ReorderQueueInput { room_id, queue })
                .await
                .map(|_| ()),
        }
    });
    cx.spawn(async move |weak, cx| {
        let failed = !matches!(task.await, Ok(Ok(())));
        domains.store.invalidate_debate_room(room_id);
        let _ = weak.update(cx, |_, cx| {
            state.0.borrow_mut().failed = failed;
            cx.notify();
        });
    })
    .detach();
}

fn member_name(room: &DebateOperatorRoomView, member: &DebateMember) -> String {
    match member {
        DebateMember::User => labels::YOU.to_owned(),
        DebateMember::Participant(id) => room
            .participants
            .iter()
            .find(|p| p.participant.id == *id)
            .map(|p| p.participant.label.clone())
            .unwrap_or_default(),
    }
}

fn reorder(
    page: &mut ChatPage,
    room_id: DebateRoomId,
    state: DebateSidebarState,
    from: usize,
    to: usize,
    cx: &mut Context<ChatPage>,
) {
    let Some(room) = page
        .workshop_domains
        .as_ref()
        .and_then(|d| d.store.debate_room(room_id))
    else {
        return;
    };
    let Some(action) = reorder_action(&room.queue, from, to) else {
        return;
    };
    dispatch(page, room_id, state, action, cx);
}

fn reorder_action(queue: &[DebateMember], from: usize, to: usize) -> Option<OperatorAction> {
    let queue = move_queue_entry(queue, from, to)?;
    let queue = queue
        .into_iter()
        .map(|member| match member {
            DebateMember::Participant(id) => Some(id),
            DebateMember::User => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some(OperatorAction::Reorder(queue))
}

/// Render the room or the selected proposal in the shared supplemental panel.
pub(super) fn render_debate_sidebar(
    page: &mut ChatPage,
    room_id: DebateRoomId,
    room: &DebateOperatorRoomView,
    state: &mut DebateSidebarState,
    window: &mut Window,
    cx: &mut Context<ChatPage>,
) -> AnyElement {
    let state = state.clone();
    let selected = state.0.borrow().proposal;
    let proposal = selected.and_then(|id| room.proposals.iter().find(|p| p.id == id));
    let (mut content, vote_bar) = if let Some(proposal) = proposal {
        render_proposal_detail(room_id, room, &state, proposal, cx)
    } else {
        (render_room_sections(room_id, room, &state, cx), None)
    };
    if state.0.borrow().failed {
        content = content.child(labels::ACTION_FAILED);
    }
    let weak = cx.weak_entity();
    let close_state = state.clone();
    let close: PanelClick = Box::new(move |_, _, cx| {
        close_state.0.borrow_mut().closed = true;
        let _ = weak.update(cx, |_, cx| cx.notify());
    });
    let back = proposal.map(|p| {
        let weak = cx.weak_entity();
        let back_state = state.clone();
        let click: PanelClick = Box::new(move |_, _, cx| {
            back_state.0.borrow_mut().proposal = None;
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
        (p.title.clone().into(), click)
    });
    let _ = page;
    let body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(content.id("debate-sidebar-scroll").overflow_y_scroll())
        .children(vote_bar);
    render_panel(
        labels::ROOM,
        PanelNav {
            back,
            body_owns_scroll: true,
            ..PanelNav::default()
        },
        None,
        None,
        close,
        body.into_any_element(),
        window,
        cx,
    )
}

fn render_proposal_detail(
    room_id: DebateRoomId,
    room: &DebateOperatorRoomView,
    state: &DebateSidebarState,
    proposal: &DebateProposalView,
    cx: &mut Context<ChatPage>,
) -> (gpui::Div, Option<gpui::Div>) {
    let mut vote_bar = None;
    let mut content = div()
        .flex()
        .flex_col()
        .gap_3()
        .flex_1()
        .min_h_0()
        .child(labels::ANSWER)
        .child(
            div()
                .border_1()
                .border_color(cx.theme().border)
                .p_2()
                .child(proposal.answer.clone()),
        )
        .child(labels::ARGUMENT)
        .child(markdown("debate-argument", proposal.argument.clone()))
        .child(labels::POSITIONS);
    if !proposal.active {
        content = content.child(labels::INACTIVE);
    }
    for (title, members) in [
        (labels::AGREE, &proposal.agree),
        (labels::DISAGREE, &proposal.disagree),
        (labels::UNDECIDED, &proposal.undecided),
    ] {
        content = content.child(title);
        for member in members {
            content = content.child(member_name(room, member));
        }
    }
    if user_can_vote(room, proposal) {
        let roles = room
            .config
            .agreement
            .roles
            .iter()
            .chain(&room.config.disagreement.roles)
            .filter(|role| role.includes_user)
            .map(|role| role.name.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        let mut votes = div().flex().gap_2().child(labels::your_vote(&roles));
        for (agree, label) in [(false, labels::DISAGREE), (true, labels::AGREE)] {
            let state = state.clone();
            let proposal_id = proposal.id;
            votes = votes.child(
                Button::new(if agree {
                    "debate-vote-agree"
                } else {
                    "debate-vote-disagree"
                })
                .label(label)
                .on_click(cx.listener(move |page, _, _, cx| {
                    dispatch(
                        page,
                        room_id,
                        state.clone(),
                        OperatorAction::Vote(proposal_id, agree),
                        cx,
                    );
                })),
            );
        }
        vote_bar = Some(
            votes
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_2()
                .flex_shrink_0(),
        );
    }
    (content, vote_bar)
}

fn render_room_sections(
    room_id: DebateRoomId,
    room: &DebateOperatorRoomView,
    state: &DebateSidebarState,
    cx: &mut Context<ChatPage>,
) -> gpui::Div {
    let mut content = div()
        .flex()
        .flex_col()
        .gap_3()
        .flex_1()
        .min_h_0()
        .child(labels::MIC)
        .child(
            room.mic_holder
                .as_ref()
                .map(|m| member_name(room, m))
                .unwrap_or_else(|| labels::MIC_CLOSED.to_owned()),
        )
        .children(room.queue.first().map(|m| member_name(room, m)))
        .children(room.mic_remaining_secs.map(|secs| secs.to_string()))
        .child(labels::QUEUE);
    if room.queue.is_empty() {
        content = content.child(labels::NO_ONE_QUEUED);
    }
    for (index, member) in room.queue.iter().enumerate() {
        let name = member_name(room, member);
        let drag = QueueDrag {
            index,
            label: name.clone(),
        };
        let drop_state = state.clone();
        let mut row = div()
            .id(("debate-queue", index))
            .flex()
            .items_center()
            .gap_1()
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_drop(cx.listener(move |page, drag: &QueueDrag, _, cx| {
                reorder(page, room_id, drop_state.clone(), drag.index, index, cx)
            }))
            .child(name);
        for (to, id, label) in [
            (index.checked_sub(1), "debate-queue-up", labels::BACK),
            (
                (index + 1 < room.queue.len()).then_some(index + 1),
                "debate-queue-down",
                labels::NEXT,
            ),
        ] {
            if let Some(to) = to {
                let action_state = state.clone();
                row = row.child(Button::new((id, index)).small().label(label).on_click(
                    cx.listener(move |page, _, _, cx| reorder(page, room_id, action_state.clone(), index, to, cx)),
                ));
            }
        }
        if let DebateMember::Participant(id) = member
            && admitted_grant(room, *id).is_some()
        {
            let id = *id;
            let grant_state = state.clone();
            row = row.child(
                Button::new(("grant", index))
                    .small()
                    .label(labels::GRANT_MIC)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        dispatch(page, room_id, grant_state.clone(), OperatorAction::Grant(id), cx)
                    })),
            );
        }
        content = content.child(row);
    }
    content = content.child(labels::PARTICIPANTS);
    for (index, participant) in room.participants.iter().enumerate() {
        let id = participant.participant.id;
        let muted = !participant.muted;
        let action_state = state.clone();
        let menu_state = state.clone();
        let mut row = div().flex().flex_col().child(
            Button::new(("participant", index))
                .small()
                .label(participant.participant.label.clone())
                .on_click(cx.listener(move |_, _, _, cx| {
                    let mut selection = menu_state.0.borrow_mut();
                    selection.participant_menu = if selection.participant_menu == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                    cx.notify();
                })),
        );
        if participant.muted {
            row = row.child(labels::MUTED);
        }
        if state.0.borrow().participant_menu == Some(id) && admitted_mute(room, id).is_some() {
            row = row.child(
                Button::new(("mute", index))
                    .small()
                    .label(if muted { labels::MUTE } else { labels::UNMUTE })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        action_state.0.borrow_mut().participant_menu = None;
                        dispatch(page, room_id, action_state.clone(), OperatorAction::Mute(id, muted), cx);
                    })),
            );
        }
        content = content.child(row);
    }
    content = content
        .child(labels::PROPOSALS)
        .child(labels::proposal_count(
            room.proposals.iter().filter(|p| p.active).count(),
            room.config.max_live_proposals as usize,
        ));
    for (index, proposal) in room.proposals.iter().enumerate() {
        let proposal_id = proposal.id;
        let action_state = state.clone();
        content = content.child(
            Button::new(("proposal", index))
                .small()
                .label(proposal.title.clone())
                .on_click(cx.listener(move |_, _, _, cx| {
                    action_state.0.borrow_mut().proposal = Some(proposal_id);
                    cx.notify();
                })),
        );
        if matches!(&room.outcome, Some(DebateOutcome::Consensus { proposal_id, .. }) if *proposal_id == proposal.id) {
            content = content.child(labels::ACCEPTED);
        } else if !proposal.active {
            content = content.child(labels::INACTIVE);
        }
        content = content.child(
            div()
                .flex()
                .gap_2()
                .child(labels::AGREE)
                .child(proposal.agree.len().to_string())
                .child(labels::DISAGREE)
                .child(proposal.disagree.len().to_string())
                .child(labels::UNDECIDED)
                .child(proposal.undecided.len().to_string()),
        );
    }
    content = content
        .child(labels::TURNS_BEFORE_PROPOSALS)
        .child(room.config.min_completed_speaks.to_string())
        .child(labels::QUORUM);
    for rule in &room.config.agreement.rules {
        content = content.child(labels::rule(rule.required as usize, &rule.role));
        for proposal in room.proposals.iter().filter(|proposal| proposal.active) {
            let votes = proposal
                .agree
                .iter()
                .filter(|member| match member {
                    DebateMember::User => room
                        .config
                        .agreement
                        .roles
                        .iter()
                        .any(|role| role.name == rule.role && role.includes_user),
                    DebateMember::Participant(id) => room
                        .participants
                        .iter()
                        .any(|p| p.participant.id == *id && p.participant.roles.contains(&rule.role)),
                })
                .count();
            content = content.child(
                div()
                    .flex()
                    .gap_2()
                    .child(proposal.title.clone())
                    .child(labels::proposal_count(votes, rule.required as usize)),
            );
        }
    }
    content
}

/// A vote is available only while the room and proposal can accept it.
pub(super) fn user_can_vote(room: &DebateOperatorRoomView, proposal: &DebateProposalView) -> bool {
    matches!(room.status, DebateRoomStatus::Active)
        && proposal.active
        && room
            .config
            .agreement
            .roles
            .iter()
            .chain(&room.config.disagreement.roles)
            .any(|role| role.includes_user)
}

/// Move a queue entry without changing the identity or relative order of other members.
pub(super) fn move_queue_entry(queue: &[DebateMember], from: usize, to: usize) -> Option<Vec<DebateMember>> {
    if from >= queue.len() || to >= queue.len() || from == to {
        return None;
    }
    let mut reordered = queue.to_vec();
    let member = reordered.remove(from);
    reordered.insert(to, member);
    Some(reordered)
}

#[cfg(test)]
mod tests {
    use super::{
        OperatorAction, admitted_grant, admitted_mute, admitted_vote, move_queue_entry, reorder_action, user_can_vote,
    };
    use corv::{
        DebateMember, DebateOperatorParticipant, DebateOperatorRoomView, DebateParticipantId, DebateParticipantView,
        DebatePolicyCombinator, DebateProposalId, DebateProposalView, DebateRole, DebateRolePolicy, DebateRoomConfig,
        DebateRoomId, DebateRoomStatus,
    };

    #[test]
    fn grant_and_mute_actions_follow_the_live_participant_snapshot() {
        let policy = DebateRolePolicy {
            roles: vec![],
            rules: vec![],
            combinator: DebatePolicyCombinator::All,
        };
        let id = DebateParticipantId::new();
        let mut room = DebateOperatorRoomView {
            id: DebateRoomId::new(),
            question: String::new(),
            config: DebateRoomConfig::new(1, policy),
            status: DebateRoomStatus::Active,
            archived: false,
            participants: vec![DebateOperatorParticipant {
                participant: DebateParticipantView {
                    id,
                    label: "participant".into(),
                    roles: vec![],
                },
                muted: false,
            }],
            ledger: vec![],
            proposals: vec![],
            queue: vec![DebateMember::Participant(id)],
            mic_holder: None,
            mic_remaining_secs: None,
            outcome: None,
        };
        assert_eq!(admitted_grant(&room, id), Some(OperatorAction::Grant(id)));
        assert_eq!(admitted_mute(&room, id), Some(OperatorAction::Mute(id, true)));
        room.participants[0].muted = true;
        assert_eq!(admitted_grant(&room, id), None);
        assert_eq!(admitted_mute(&room, id), Some(OperatorAction::Mute(id, false)));
        room.status = DebateRoomStatus::Ended;
        assert_eq!(admitted_grant(&room, id), None);
        assert_eq!(admitted_mute(&room, id), None);
        assert_eq!(admitted_mute(&room, DebateParticipantId::new()), None);
    }

    #[test]
    fn queue_move_keeps_other_members_in_order() {
        let first = DebateMember::Participant(DebateParticipantId::new());
        let second = DebateMember::Participant(DebateParticipantId::new());
        let third = DebateMember::Participant(DebateParticipantId::new());
        let queue = vec![first.clone(), second.clone(), third.clone()];
        assert_eq!(move_queue_entry(&queue, 0, 2), Some(vec![second, third, first]));
        assert_eq!(move_queue_entry(&queue, 0, 3), None);
        assert_eq!(move_queue_entry(&queue, 1, 1), None);
        let ids: Vec<_> = queue
            .iter()
            .map(|member| match member {
                DebateMember::Participant(id) => *id,
                DebateMember::User => unreachable!(),
            })
            .collect();
        assert_eq!(
            reorder_action(&queue, 1, 0),
            Some(OperatorAction::Reorder(vec![ids[1], ids[0], ids[2]]))
        );
        assert_eq!(reorder_action(&queue, 0, 3), None);
    }

    #[test]
    fn user_vote_requires_a_counted_role_and_live_room_and_proposal() {
        let policy = DebateRolePolicy {
            roles: vec![DebateRole {
                name: "reviewer".into(),
                includes_user: true,
            }],
            rules: vec![],
            combinator: DebatePolicyCombinator::All,
        };
        let mut room = DebateOperatorRoomView {
            id: DebateRoomId::new(),
            question: String::new(),
            config: DebateRoomConfig::new(1, policy),
            status: DebateRoomStatus::Active,
            archived: false,
            participants: vec![],
            ledger: vec![],
            proposals: vec![],
            queue: vec![],
            mic_holder: None,
            mic_remaining_secs: None,
            outcome: None,
        };
        let mut proposal = DebateProposalView {
            id: DebateProposalId::new(),
            title: String::new(),
            author: DebateMember::User,
            answer: String::new(),
            argument: String::new(),
            active: true,
            agree: vec![],
            disagree: vec![],
            undecided: vec![],
        };
        room.proposals.push(proposal.clone());
        assert!(user_can_vote(&room, &proposal));
        assert_eq!(
            admitted_vote(&room, proposal.id, true),
            Some(OperatorAction::Vote(proposal.id, true))
        );
        proposal.active = false;
        room.proposals[0].active = false;
        assert!(!user_can_vote(&room, &proposal));
        assert_eq!(admitted_vote(&room, proposal.id, true), None);
        proposal.active = true;
        room.proposals[0].active = true;
        room.status = DebateRoomStatus::Ended;
        assert!(!user_can_vote(&room, &proposal));
        assert_eq!(admitted_vote(&room, proposal.id, false), None);
        room.status = DebateRoomStatus::Active;
        room.config.agreement.roles[0].includes_user = false;
        room.config.disagreement.roles[0].includes_user = false;
        assert!(!user_can_vote(&room, &proposal));
        assert_eq!(admitted_vote(&room, proposal.id, false), None);
    }
}
