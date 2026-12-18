//! Validation for a debate's selected question and participant roles.

use corv::{
    DebateError, DebateParticipantSelection, DebateParticipantSession, DebatePolicyCombinator, DebateRole,
    DebateRolePolicy, DebateRoleRule, DebateRoomConfig, DiscussSessionId, SetupRoomInput,
};
use gpui::{
    App, AppContext as _, Context, Entity, KeyDownEvent, Render, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputState, Textarea, TextareaState},
    switch::Switch,
};
use hermes::{DebateAvailability, DebateCandidate, DiscussBridge, Store};
use tokio::runtime::Handle;

use super::page::ChatPage;
use crate::components::{Button, WindowExt as _};
use crate::labels::debate as labels;

/// A selected durable session and its editable role.
struct ParticipantRow {
    candidate: hermes::DebateCandidate,
    role: Entity<InputState>,
    originating: bool,
    error: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupStep {
    Participants,
    QuestionAndRules,
}

#[derive(Debug, PartialEq, Eq)]
enum PickerAction {
    Up,
    Down,
    Choose,
    Close,
    Other,
}

fn picker_action(key: &str) -> PickerAction {
    match key {
        "up" => PickerAction::Up,
        "down" => PickerAction::Down,
        "enter" => PickerAction::Choose,
        "escape" => PickerAction::Close,
        _ => PickerAction::Other,
    }
}

/// Retained setup state; no private conversation content is loaded here.
pub(crate) struct DebateSetup {
    page: WeakEntity<ChatPage>,
    store: Store,
    bridge: DiscussBridge,
    runtime: Handle,
    service: Option<std::sync::Arc<dyn corv::DebateOperatorService>>,
    participants: Vec<ParticipantRow>,
    unavailable_origin: Option<(DiscussSessionId, &'static str)>,
    search: Entity<InputState>,
    question: Entity<TextareaState>,
    mic: Entity<InputState>,
    proposals: Entity<InputState>,
    turns: Entity<InputState>,
    agreement: Vec<RuleRow>,
    disagreement: Vec<RuleRow>,
    any_agreement: bool,
    any_disagreement: bool,
    same: bool,
    count_user: bool,
    user_role: Entity<InputState>,
    selected: usize,
    picker_open: bool,
    busy: bool,
    error: Option<&'static str>,
    _watches: Vec<Subscription>,
    step: SetupStep,
}

struct RuleRow {
    role: Entity<InputState>,
    count: Entity<InputState>,
}

struct SetupServices {
    store: Store,
    bridge: DiscussBridge,
    runtime: Handle,
    service: Option<std::sync::Arc<dyn corv::DebateOperatorService>>,
}

/// Creates the retained body once for a host dialog (including New Chat's Debate segment).
pub(crate) fn render_debate_setup_body(
    page: WeakEntity<ChatPage>,
    origin: Option<DiscussSessionId>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<DebateSetup>> {
    let chat = page.upgrade()?;
    let chat = chat.read(cx);
    let domains = chat.workshop_domains.as_ref()?.clone();
    let bridge = chat.bridge.clone();
    let runtime = chat.runtime.clone();
    let services = SetupServices {
        store: domains.store,
        bridge,
        runtime,
        service: domains.debate,
    };
    Some(cx.new(|cx| DebateSetup::new(page, origin, services, window, cx)))
}

/// Opens the same setup body used by New Chat.
pub(crate) fn open_debate_setup(
    page: WeakEntity<ChatPage>,
    origin: Option<DiscussSessionId>,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let Some(body) = render_debate_setup_body(page, origin, window, cx) else {
        return;
    };
    show_setup(body, window, cx);
}

fn show_setup(body: Entity<DebateSetup>, window: &mut Window, cx: &mut App) {
    let weak = body.downgrade();
    window.open_dialog(cx, move |dialog, window, _| {
        let weak = weak.clone();
        dialog
            .centered()
            .width((window.viewport_size().width - px(48.0)).min(px(680.0)))
            .title(labels::LOOP_IN_TITLE)
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| weak.upgrade().is_none_or(|body| !body.read(cx).busy))
            .child(body.clone())
    });
}

impl ChatPage {
    pub(crate) fn open_loop_in(&mut self, session: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let page = cx.weak_entity();
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let services = SetupServices {
            store: domains.store,
            bridge,
            runtime,
            service: domains.debate,
        };
        let body = cx.new(|cx| DebateSetup::new(page, Some(session), services, window, cx));
        show_setup(body, window, cx);
    }
}

impl DebateSetup {
    fn new(
        page: WeakEntity<ChatPage>,
        origin: Option<DiscussSessionId>,
        services: SetupServices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::PARTICIPANT_SEARCH));
        let question = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        let mic = cx.new(|cx| InputState::new(window, cx).default_value("30"));
        let proposals = cx.new(|cx| InputState::new(window, cx));
        let turns = cx.new(|cx| InputState::new(window, cx));
        let user_role = cx.new(|cx| InputState::new(window, cx).placeholder(labels::ROLE));
        let watch = cx.observe(&search, |this, _, cx| {
            this.selected = 0;
            this.picker_open = true;
            cx.notify();
        });
        let mut this = Self {
            page,
            store: services.store,
            bridge: services.bridge,
            runtime: services.runtime,
            service: services.service,
            participants: Vec::new(),
            unavailable_origin: None,
            search,
            question,
            mic,
            proposals,
            turns,
            agreement: Vec::new(),
            disagreement: Vec::new(),
            any_agreement: false,
            any_disagreement: false,
            same: true,
            count_user: false,
            user_role,
            selected: 0,
            picker_open: true,
            busy: false,
            error: None,
            _watches: vec![watch],
            step: SetupStep::Participants,
        };
        if let Some(id) = origin {
            let concluded = this
                .page
                .upgrade()
                .is_some_and(|page| page.read(cx).phase_read_only(id));
            match resolve_origin(id, concluded, this.store.debate_candidates()) {
                Ok(candidate) => {
                    this.add_participant(candidate, true, window, cx);
                    if let Some(row) = this.participants.last_mut() {
                        row.error = participant_refusal(row.candidate.availability);
                    }
                }
                Err(reason) => this.unavailable_origin = Some((id, reason)),
            }
        }
        this
    }

    fn add_participant(
        &mut self,
        candidate: DebateCandidate,
        originating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .participants
            .iter()
            .any(|row| row.candidate.session == candidate.session)
        {
            return;
        }
        let role = cx.new(|cx| InputState::new(window, cx).placeholder(labels::ROLE));
        self.participants.push(ParticipantRow {
            candidate,
            role,
            originating,
            error: None,
        });
        self.picker_open = false;
        cx.notify();
    }

    fn matches(&self, cx: &Context<Self>) -> Vec<DebateCandidate> {
        let query = self.search.read(cx).value().to_lowercase();
        self.store
            .debate_candidates()
            .into_iter()
            .filter(|candidate| {
                self.unavailable_origin
                    .is_none_or(|(id, _)| id != candidate.session)
                    && !self
                        .participants
                        .iter()
                        .any(|row| row.candidate.session == candidate.session)
                    && (candidate.label.to_lowercase().contains(&query)
                        || candidate.source.to_lowercase().contains(&query))
            })
            .collect()
    }

    fn add_rule(&mut self, agreement: bool, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self.roles(cx).into_iter().next().unwrap_or_default();
        let row = RuleRow {
            role: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(labels::ROLE)
                    .default_value(initial)
            }),
            count: cx.new(|cx| InputState::new(window, cx).default_value("1")),
        };
        if agreement {
            self.agreement.push(row);
        } else {
            self.disagreement.push(row);
        }
        cx.notify();
    }

    fn roles(&self, cx: &Context<Self>) -> Vec<String> {
        let mut roles = Vec::new();
        for row in &self.participants {
            let role = row.role.read(cx).value().trim().to_owned();
            if !role.is_empty() && !roles.contains(&role) {
                roles.push(role);
            }
        }
        roles
    }

    fn policy(
        &self,
        rows: &[RuleRow],
        any: bool,
        participants: &[DebateParticipantSelection],
        cx: &Context<Self>,
    ) -> Option<DebateRolePolicy> {
        let user_role = self.user_role.read(cx).value().trim().to_owned();
        let rules = rows
            .iter()
            .map(|row| {
                Some(DebateRoleRule {
                    role: row.role.read(cx).value().trim().to_owned(),
                    required: row
                        .count
                        .read(cx)
                        .value()
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        build_policy(participants, rules, any, self.count_user.then_some(user_role.as_str()))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.unavailable_origin.is_some() {
            return;
        }
        self.error = None;
        let candidates = self.store.debate_candidates();
        for row in &mut self.participants {
            let concluded = self
                .page
                .upgrade()
                .is_some_and(|page| page.read(cx).phase_read_only(row.candidate.session));
            row.error = if concluded {
                Some(labels::CONCLUDED_SESSION)
            } else {
                candidates
                    .iter()
                    .find(|c| c.session == row.candidate.session)
                    .map_or(Some(labels::PARTICIPANT_REFUSED), |c| {
                        row.candidate.availability = c.availability;
                        participant_refusal(c.availability)
                    })
            };
        }
        if self.participants.is_empty() || self.participants.iter().any(|row| row.error.is_some()) {
            self.step = SetupStep::Participants;
            cx.notify();
            return;
        }
        let participants: Vec<_> = self
            .participants
            .iter()
            .map(|row| reuse_selection(&row.candidate, row.role.read(cx).value().trim()))
            .collect();
        let Some(agreement) = self.policy(&self.agreement, self.any_agreement, &participants, cx) else {
            self.error = Some(labels::START_FAILED);
            cx.notify();
            return;
        };
        let disagreement = if self.same {
            None
        } else {
            let Some(policy) = self.policy(&self.disagreement, self.any_disagreement, &participants, cx) else {
                self.error = Some(labels::START_FAILED);
                cx.notify();
                return;
            };
            Some(policy)
        };
        let disagreement = disagreement_policy(&agreement, disagreement);
        let question = self.question.read(cx).value().trim().to_owned();
        if participants.iter().any(|p| p.roles[0].is_empty()) {
            self.error = Some(labels::START_FAILED);
            cx.notify();
            return;
        }
        if let Some(error) = validation_error(&question, &participants, &[&agreement, &disagreement]) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let count = participants.len() as u32;
        let mut config = room_config(count, agreement, disagreement);
        let parse = |input: &Entity<InputState>, fallback: u32| {
            let value = input.read(cx).value();
            if value.trim().is_empty() {
                Some(fallback)
            } else {
                value.trim().parse().ok()
            }
        };
        let (Some(mic), Some(proposals), Some(turns)) = (
            parse(&self.mic, 30),
            parse(&self.proposals, count),
            parse(&self.turns, count),
        ) else {
            self.error = Some(labels::START_FAILED);
            cx.notify();
            return;
        };
        if mic == 0 || proposals == 0 {
            self.error = Some(labels::START_FAILED);
            cx.notify();
            return;
        }
        config.mic_timeout_secs = u64::from(mic);
        config.max_live_proposals = proposals;
        config.min_completed_speaks = turns;
        let Some(service) = self.service.clone() else {
            self.error = Some(labels::START_FAILED);
            cx.notify();
            return;
        };
        let reconnect: Vec<_> = self
            .participants
            .iter()
            .filter_map(|row| needs_reconnect(row.candidate.availability).then_some(row.candidate.session))
            .collect();
        let bridge = self.bridge.clone();
        let store = self.store.clone();
        self.busy = true;
        let task = self.runtime.spawn(async move {
            reconnect_before_setup(
                &reconnect,
                |id| {
                    let bridge = bridge.clone();
                    let store = store.clone();
                    async move {
                        if !store
                            .debate_candidates()
                            .iter()
                            .any(|candidate| candidate.session == id && needs_reconnect(candidate.availability))
                        {
                            return Err(());
                        }
                        bridge
                            .reconnect_debate_participant(id)
                            .await
                            .map_err(|_| ())
                    }
                },
                || async move {
                    service
                        .setup_room(SetupRoomInput {
                            question,
                            config,
                            participants,
                        })
                        .await
                        .map(|output| output.room_id)
                        .map_err(|error| setup_error(&error))
                },
            )
            .await
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await.unwrap_or(Err((None, labels::START_FAILED)));
            let _ = weak.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(id) => {
                        window.close_dialog(cx);
                        let _ = this
                            .page
                            .update(cx, |page, cx| page.open_supervised_debate_room(id, window, cx));
                    }
                    Err((Some(id), error)) => {
                        if let Some(row) = this
                            .participants
                            .iter_mut()
                            .find(|row| row.candidate.session == id)
                        {
                            row.error = Some(error);
                        }
                        this.step = SetupStep::Participants;
                    }
                    Err((None, error)) => {
                        if setup_error_returns_to_participants(error) {
                            this.step = SetupStep::Participants;
                        }
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl DebateSetup {
    fn render_participants(&self, mut body: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        body = body.child(labels::PARTICIPANTS);
        if let Some((id, error)) = self.unavailable_origin {
            body = body.child(
                div()
                    .flex()
                    .gap_3()
                    .child(labels::CHAT)
                    .child(id.to_string())
                    .child(labels::THIS_CHAT)
                    .child(error)
                    .child(
                        Button::new("debate-remove-origin")
                            .ghost()
                            .label("×")
                            .accessibility_label(labels::REMOVE_PARTICIPANT)
                            .tooltip(labels::REMOVE_PARTICIPANT)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.unavailable_origin = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        for (index, row) in self.participants.iter().enumerate() {
            let mut participant = div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(row.candidate.label.clone())
                        .child(row.candidate.source.clone()),
                )
                .child(Input::new(&row.role))
                .when(row.originating, |row| row.child(labels::THIS_CHAT))
                .child(
                    Button::new(("debate-remove", index))
                        .ghost()
                        .label("×")
                        .accessibility_label(labels::REMOVE_PARTICIPANT)
                        .tooltip(labels::REMOVE_PARTICIPANT)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.participants.remove(index);
                            cx.notify();
                        })),
                );
            if let Some(error) = row.error {
                participant = participant.child(error);
            }
            body = body.child(participant);
        }
        let matches = self.matches(cx);
        body = body.child(
            Button::new("debate-search-open")
                .ghost()
                .label(labels::PARTICIPANT_SEARCH)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.picker_open = true;
                    cx.notify();
                })),
        );
        body = body.child(
            div()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if !this.picker_open {
                        return;
                    }
                    let matches = this.matches(cx);
                    match picker_action(&event.keystroke.key) {
                        PickerAction::Down => this.selected = (this.selected + 1).min(matches.len().saturating_sub(1)),
                        PickerAction::Up => this.selected = this.selected.saturating_sub(1),
                        PickerAction::Close => this.picker_open = false,
                        PickerAction::Choose => {
                            if let Some(candidate) = matches.get(this.selected).cloned() {
                                this.add_participant(candidate, false, window, cx);
                            }
                        }
                        PickerAction::Other => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(Input::new(&self.search)),
        );
        if self.picker_open {
            for (index, candidate) in matches.into_iter().enumerate() {
                let label = [candidate.label.as_str(), candidate.source.as_str()].join(" · ");
                let button = Button::new(("debate-candidate", index)).label(label);
                let button = if index == self.selected {
                    button.primary()
                } else {
                    button.ghost()
                };
                body =
                    body.child(button.on_click(cx.listener(move |this, _, window, cx| {
                        this.add_participant(candidate.clone(), false, window, cx)
                    })));
            }
            body = body.child(labels::PICKER_KEYS);
        }
        body
    }

    fn render_question_and_rules(&self, mut body: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        body = body
            .child(labels::QUESTION)
            .child(Textarea::new(&self.question))
            .child(labels::AGREEMENT)
            .child(
                Button::new("debate-agreement-mode")
                    .outline()
                    .label(if self.any_agreement {
                        labels::ANY_RULE
                    } else {
                        labels::ALL_RULES
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.any_agreement = !this.any_agreement;
                        cx.notify();
                    })),
            );
        let roles = self.roles(cx);
        for (index, row) in self.agreement.iter().enumerate() {
            let role_choices = Self::render_rule_choices(row, &roles, index, true);
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(Input::new(&row.count))
                    .child(Input::new(&row.role))
                    .child(role_choices)
                    .child(
                        Button::new(("debate-agreement-remove", index))
                            .ghost()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.agreement.remove(index);
                                cx.notify();
                            })),
                    ),
            );
        }
        body = body
            .child(
                Button::new("debate-add-agreement")
                    .outline()
                    .label(labels::ADD_RULE)
                    .on_click(cx.listener(|this, _, window, cx| this.add_rule(true, window, cx))),
            )
            .child(labels::DISAGREEMENT)
            .child(
                Switch::new("debate-same")
                    .label(labels::SAME_AS_AGREEMENT)
                    .checked(self.same)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.same = *value;
                        cx.notify();
                    })),
            );
        if !self.same {
            body = body.child(
                Button::new("debate-disagreement-mode")
                    .outline()
                    .label(if self.any_disagreement {
                        labels::ANY_RULE
                    } else {
                        labels::ALL_RULES
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.any_disagreement = !this.any_disagreement;
                        cx.notify();
                    })),
            );
            for (index, row) in self.disagreement.iter().enumerate() {
                let role_choices = Self::render_rule_choices(row, &roles, index, false);
                body = body.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Input::new(&row.count))
                        .child(Input::new(&row.role))
                        .child(role_choices)
                        .child(
                            Button::new(("debate-disagreement-remove", index))
                                .ghost()
                                .label("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.disagreement.remove(index);
                                    cx.notify();
                                })),
                        ),
                );
            }
            body = body.child(
                Button::new("debate-add-disagreement")
                    .outline()
                    .label(labels::ADD_RULE)
                    .on_click(cx.listener(|this, _, window, cx| this.add_rule(false, window, cx))),
            );
        }
        body = body
            .child(labels::LIMITS)
            .child(labels::MIC_TIME)
            .child(Input::new(&self.mic))
            .child(labels::LIVE_PROPOSALS)
            .child(Input::new(&self.proposals))
            .child(labels::TURNS_BEFORE_PROPOSALS)
            .child(Input::new(&self.turns))
            .child(labels::YOU)
            .child(
                Switch::new("debate-count-user")
                    .label(labels::COUNT_MY_VOTE)
                    .checked(self.count_user)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.count_user = *value;
                        cx.notify();
                    })),
            )
            .when(self.count_user, |body| body.child(Input::new(&self.user_role)));
        body
    }

    fn render_rule_choices(row: &RuleRow, roles: &[String], index: usize, agreement: bool) -> gpui::Div {
        let mut choices = div().flex().gap_2();
        for (choice, role) in roles.iter().enumerate() {
            let input = row.role.clone();
            let value = role.clone();
            let id = if agreement {
                "debate-agree-role"
            } else {
                "debate-disagree-role"
            };
            choices = choices.child(
                Button::new((id, index * 1000 + choice))
                    .outline()
                    .label(role.clone())
                    .on_click(move |_, window, cx| {
                        input.update(cx, |input, cx| input.set_value(value.clone(), window, cx))
                    }),
            );
        }
        choices
    }
}

impl Render for DebateSetup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div().flex().flex_col().gap_3().w_full().child(
            div()
                .flex()
                .gap_3()
                .child(labels::PARTICIPANTS)
                .child(labels::QUESTION_AND_RULES),
        );
        let body = if self.step == SetupStep::Participants {
            self.render_participants(body, cx)
        } else {
            self.render_question_and_rules(body, cx)
        };
        body.children(self.error).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .when(self.step == SetupStep::QuestionAndRules, |footer| {
                    footer.child(
                        Button::new("debate-back")
                            .outline()
                            .label(labels::BACK)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::Participants;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    Button::new("debate-cancel")
                        .ghost()
                        .label(labels::CANCEL)
                        .disabled(self.busy)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .when(self.step == SetupStep::Participants, |footer| {
                    footer.child(
                        Button::new("debate-next")
                            .primary()
                            .label(labels::NEXT)
                            .disabled(
                                self.unavailable_origin.is_some()
                                    || self
                                        .participants
                                        .iter()
                                        .any(|row| row.originating && row.error.is_some()),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.agreement.is_empty() {
                                    this.add_rule(true, window, cx);
                                }
                                this.step = SetupStep::QuestionAndRules;
                                cx.notify();
                            })),
                    )
                })
                .when(self.step == SetupStep::QuestionAndRules, |footer| {
                    footer.child(
                        Button::new("debate-start")
                            .primary()
                            .label(labels::START)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    )
                }),
        )
    }
}

fn reuse_selection(candidate: &DebateCandidate, role: &str) -> DebateParticipantSelection {
    DebateParticipantSelection {
        label: candidate.label.clone(),
        roles: vec![role.to_owned()],
        session: DebateParticipantSession::Reuse {
            session_id: candidate.session,
        },
    }
}

fn build_policy(
    participants: &[DebateParticipantSelection],
    rules: Vec<DebateRoleRule>,
    any: bool,
    user_role: Option<&str>,
) -> Option<DebateRolePolicy> {
    if rules.is_empty()
        || user_role.is_some_and(|role| {
            !participants
                .iter()
                .any(|p| p.roles.iter().any(|r| r == role))
        })
    {
        return None;
    }
    let mut names = Vec::new();
    for name in participants
        .iter()
        .flat_map(|participant| &participant.roles)
    {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    Some(DebateRolePolicy {
        roles: names
            .into_iter()
            .map(|name| DebateRole {
                includes_user: user_role == Some(name.as_str()),
                name,
            })
            .collect(),
        rules,
        combinator: if any {
            DebatePolicyCombinator::Any
        } else {
            DebatePolicyCombinator::All
        },
    })
}

fn disagreement_policy(agreement: &DebateRolePolicy, disagreement: Option<DebateRolePolicy>) -> DebateRolePolicy {
    disagreement.unwrap_or_else(|| agreement.clone())
}

fn room_config(count: u32, agreement: DebateRolePolicy, disagreement: DebateRolePolicy) -> DebateRoomConfig {
    let mut config = DebateRoomConfig::new(count, agreement);
    config.disagreement = disagreement;
    config
}

fn needs_reconnect(availability: DebateAvailability) -> bool {
    availability == DebateAvailability::Disconnected
}

fn origin_refusal(concluded: bool) -> &'static str {
    if concluded {
        labels::CONCLUDED_SESSION
    } else {
        labels::ORIGIN_NOT_ELIGIBLE
    }
}

fn resolve_origin(
    id: DiscussSessionId,
    concluded: bool,
    candidates: Vec<DebateCandidate>,
) -> Result<DebateCandidate, &'static str> {
    if concluded {
        return Err(origin_refusal(true));
    }
    candidates
        .into_iter()
        .find(|candidate| candidate.session == id)
        .ok_or(origin_refusal(false))
}

fn setup_error_returns_to_participants(error: &'static str) -> bool {
    error == labels::SESSION_ALREADY_ACTIVE || error == labels::PARTICIPANT_REFUSED
}

async fn reconnect_before_setup<T, R, RF, S, SF>(
    ids: &[DiscussSessionId],
    mut reconnect: R,
    setup: S,
) -> Result<T, (Option<DiscussSessionId>, &'static str)>
where
    R: FnMut(DiscussSessionId) -> RF,
    RF: std::future::Future<Output = Result<(), ()>>,
    S: FnOnce() -> SF,
    SF: std::future::Future<Output = Result<T, &'static str>>,
{
    for &id in ids {
        reconnect(id)
            .await
            .map_err(|_| (Some(id), labels::RECONNECT_FAILED))?;
    }
    setup().await.map_err(|error| (None, error))
}

/// Availability is advisory; the operator service checks active debate membership at setup.
fn participant_refusal(availability: DebateAvailability) -> Option<&'static str> {
    match availability {
        DebateAvailability::Concluded => Some(labels::CONCLUDED_SESSION),
        DebateAvailability::Busy => Some(labels::PARTICIPANT_REFUSED),
        DebateAvailability::Ready | DebateAvailability::Disconnected => None,
    }
}

/// Corv does not identify the session responsible for an overlapping room.
fn setup_error(error: &DebateError) -> &'static str {
    match error {
        DebateError::SessionAlreadyActive => labels::SESSION_ALREADY_ACTIVE,
        _ => labels::START_FAILED,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SetupValidationError {
    EmptyQuestion,
    UnknownRuleRole,
}

fn validation_error(
    question: &str,
    participants: &[DebateParticipantSelection],
    policies: &[&DebateRolePolicy],
) -> Option<&'static str> {
    validate_setup(question, participants, policies)
        .err()
        .map(|_| labels::START_FAILED)
}

fn validate_setup(
    question: &str,
    participants: &[DebateParticipantSelection],
    policies: &[&DebateRolePolicy],
) -> Result<(), SetupValidationError> {
    if question.trim().is_empty() {
        return Err(SetupValidationError::EmptyQuestion);
    }
    if policies
        .iter()
        .flat_map(|policy| &policy.rules)
        .any(|rule| {
            !participants
                .iter()
                .any(|participant| participant.roles.iter().any(|role| role == &rule.role))
        })
    {
        return Err(SetupValidationError::UnknownRuleRole);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use corv::{
        DebateParticipantSelection, DebateParticipantSession, DebatePolicyCombinator, DebateRole, DebateRolePolicy,
        DebateRoleRule, DiscussSessionId,
    };

    use hermes::{DebateAvailability, DebateCandidate, DebateCandidateKind};

    use super::{
        PickerAction, SetupValidationError, build_policy, disagreement_policy, needs_reconnect, participant_refusal,
        picker_action, reconnect_before_setup, resolve_origin, reuse_selection, room_config, setup_error,
        setup_error_returns_to_participants, validate_setup, validation_error,
    };
    use crate::labels::debate as labels;

    #[test]
    fn absent_origin_distinguishes_concluded_phase_from_standalone_chat() {
        let origin = DiscussSessionId::new();
        let current = candidate(DiscussSessionId::new(), DebateAvailability::Ready);
        assert_eq!(
            resolve_origin(origin, true, vec![current.clone()]),
            Err(labels::CONCLUDED_SESSION)
        );
        assert_eq!(
            resolve_origin(origin, false, vec![current]),
            Err(labels::ORIGIN_NOT_ELIGIBLE)
        );
        let eligible = candidate(origin, DebateAvailability::Ready);
        assert_eq!(resolve_origin(origin, false, vec![eligible.clone()]), Ok(eligible));
    }

    #[test]
    fn participant_conflicts_return_to_participants_without_discarding_selection() {
        assert!(setup_error_returns_to_participants(labels::SESSION_ALREADY_ACTIVE));
        assert!(setup_error_returns_to_participants(labels::PARTICIPANT_REFUSED));
        assert!(!setup_error_returns_to_participants(labels::START_FAILED));
    }

    #[test]
    fn unavailable_participants_are_refused_without_guessing_a_session() {
        assert_eq!(
            participant_refusal(DebateAvailability::Concluded),
            Some(labels::CONCLUDED_SESSION)
        );
        assert_eq!(
            participant_refusal(DebateAvailability::Busy),
            Some(labels::PARTICIPANT_REFUSED)
        );
        assert_eq!(participant_refusal(DebateAvailability::Disconnected), None);
        assert_eq!(participant_refusal(DebateAvailability::Ready), None);
        assert_eq!(
            setup_error(&corv::DebateError::SessionAlreadyActive),
            labels::SESSION_ALREADY_ACTIVE
        );
        assert_eq!(setup_error(&corv::DebateError::Bus), labels::START_FAILED);
    }

    #[test]
    fn picker_routes_keyboard_without_submitting_the_room() {
        assert_eq!(picker_action("up"), PickerAction::Up);
        assert_eq!(picker_action("down"), PickerAction::Down);
        assert_eq!(picker_action("enter"), PickerAction::Choose);
        assert_eq!(picker_action("escape"), PickerAction::Close);
        assert_eq!(picker_action("tab"), PickerAction::Other);
    }

    #[test]
    fn question_and_rule_roles_are_checked_against_selected_participants() {
        let participant = DebateParticipantSelection {
            label: "Participant".into(),
            roles: vec!["reviewer".into()],
            session: DebateParticipantSession::Reuse {
                session_id: DiscussSessionId::new(),
            },
        };
        let mut policy = DebateRolePolicy {
            roles: vec![DebateRole {
                name: "reviewer".into(),
                includes_user: false,
            }],
            rules: vec![DebateRoleRule {
                role: "reviewer".into(),
                required: 1,
            }],
            combinator: DebatePolicyCombinator::All,
        };
        assert_eq!(
            validate_setup("  ", &[participant.clone()], &[&policy]),
            Err(SetupValidationError::EmptyQuestion)
        );
        assert_eq!(
            validation_error("  ", &[participant.clone()], &[&policy]),
            Some(labels::START_FAILED)
        );
        assert_eq!(validate_setup("Question?", &[participant.clone()], &[&policy]), Ok(()));
        policy.rules[0].role = "author".into();
        assert_eq!(
            validation_error("Question?", &[participant.clone()], &[&policy]),
            Some(labels::START_FAILED)
        );
        assert_eq!(
            validate_setup("Question?", &[participant], &[&policy]),
            Err(SetupValidationError::UnknownRuleRole)
        );
    }

    fn candidate(id: DiscussSessionId, availability: DebateAvailability) -> DebateCandidate {
        DebateCandidate {
            session: id,
            kind: DebateCandidateKind::WorkshopSonya,
            label: "Sonya".into(),
            source: "Workshop".into(),
            availability,
        }
    }

    #[test]
    fn policies_preserve_rules_modes_and_user_vote() {
        let selected = [reuse_selection(
            &candidate(DiscussSessionId::new(), DebateAvailability::Ready),
            "reviewer",
        )];
        let rules = vec![DebateRoleRule {
            role: "reviewer".into(),
            required: 1,
        }];
        let agreement = build_policy(&selected, rules.clone(), true, Some("reviewer")).unwrap();
        assert_eq!(agreement.combinator, DebatePolicyCombinator::Any);
        assert_eq!(agreement.rules, rules);
        assert_eq!(
            agreement.roles,
            [DebateRole {
                name: "reviewer".into(),
                includes_user: true
            }]
        );
        assert_eq!(disagreement_policy(&agreement, None), agreement);
        let other = build_policy(&selected, rules, false, None).unwrap();
        assert_eq!(disagreement_policy(&agreement, Some(other.clone())), other);
        assert_eq!(other.combinator, DebatePolicyCombinator::All);
        assert!(!other.roles[0].includes_user);
        assert!(build_policy(&selected, other.rules.clone(), false, Some("missing")).is_none());
    }

    #[test]
    fn participant_count_defaults_and_reused_identity_are_preserved() {
        let id = DiscussSessionId::new();
        let selection = reuse_selection(&candidate(id, DebateAvailability::Disconnected), "reviewer");
        assert!(matches!(selection.session, DebateParticipantSession::Reuse { session_id } if session_id == id));
        let policy = build_policy(
            &[selection],
            vec![DebateRoleRule {
                role: "reviewer".into(),
                required: 1,
            }],
            false,
            None,
        )
        .unwrap();
        let config = room_config(3, policy.clone(), policy);
        assert_eq!(
            (
                config.mic_timeout_secs,
                config.max_live_proposals,
                config.min_completed_speaks
            ),
            (30, 3, 3)
        );
    }

    #[tokio::test]
    async fn reconnect_precedes_setup_and_failure_keeps_room_uncreated() {
        use std::sync::{Arc, Mutex};
        let id = DiscussSessionId::new();
        assert!(needs_reconnect(DebateAvailability::Disconnected));
        assert!(!needs_reconnect(DebateAvailability::Concluded));
        assert_eq!(
            participant_refusal(DebateAvailability::Concluded),
            Some(labels::CONCLUDED_SESSION)
        );
        let events = Arc::new(Mutex::new(Vec::new()));
        let connected = events.clone();
        let started = events.clone();
        let result = reconnect_before_setup(
            &[id],
            move |actual| {
                let events = connected.clone();
                async move {
                    events.lock().unwrap().push(("reconnect", actual));
                    Ok(())
                }
            },
            move || async move {
                started.lock().unwrap().push(("setup", id));
                Ok(())
            },
        )
        .await;
        assert_eq!(result, Ok(()));
        assert_eq!(*events.lock().unwrap(), [("reconnect", id), ("setup", id)]);
        let result: Result<(), _> =
            reconnect_before_setup(&[id], |_| async { Err(()) }, || async { panic!("setup must not run") }).await;
        assert_eq!(result, Err((Some(id), labels::RECONNECT_FAILED)));
        let missing_researcher = DebateCandidate {
            kind: DebateCandidateKind::Researcher {
                researcher_id: "vera".into(),
            },
            ..candidate(id, DebateAvailability::Disconnected)
        };
        assert!(needs_reconnect(missing_researcher.availability));
        let result: Result<(), _> = reconnect_before_setup(
            &[missing_researcher.session],
            |_| async { Err(()) },
            || async { panic!("missing researcher must not be replaced or start a room") },
        )
        .await;
        assert_eq!(result, Err((Some(id), labels::RECONNECT_FAILED)));
        let result = reconnect_before_setup(
            &[],
            |_| async { Ok(()) },
            || async { Err::<(), _>(setup_error(&corv::DebateError::SessionAlreadyActive)) },
        )
        .await;
        assert_eq!(result, Err((None, labels::SESSION_ALREADY_ACTIVE)));
    }
}
