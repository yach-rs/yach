//! The Chat screen: stage strip, transcript, queue, decision cards and the pickers. The
//! conversation's events and pending requests are the Discuss bridge's; its saved turns and
//! picker contents are answers the store holds.

use std::collections::HashMap;
use std::rc::Rc;

use corv::{DiscussChatTurnRecord, DiscussSessionId, DiscussTranscriptCursor};
use hades::ticket::TicketId;
use hermes::{ChatLive, ChatMark, PipeClient, Snapshot, Store};
use slint::{ModelRc, VecModel};
use uuid::Uuid;

use crate::chat_pickers::Pickers;
use crate::chat_questions::{decision, request_id};
use crate::chat_transcript::{LiveTurns, Part, Role, Status, Turn, TurnId, saved_turn};
use crate::common::{
    Eligibility, HostStatus, Nested, Rows, cached, chat_mark, eligibility_reason, eligible, load_status, relative_time,
    stage_line,
};
use crate::me::Preferences;
use crate::store;
use crate::{ChatPickerKind, MobileApp};

/// What a Chat tab's drill-in shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Detail {
    Task(Uuid),
    Review(Uuid),
    Run(Uuid),
}

/// The conversation the Chat screen has open, and what the user has done there.
pub(crate) struct OpenChat {
    pub(crate) session: DiscussSessionId,
    pub(crate) project: String,
    pub(crate) ticket: Option<TicketId>,
    /// The stage it was opened for; `None` follows the ticket's current stage.
    pub(crate) stage: Option<u32>,
    /// Earlier saved pages loaded on request, oldest first, and the cursor before them.
    pub(crate) earlier: Vec<DiscussChatTurnRecord>,
    pub(crate) earlier_cursor: Option<Option<DiscussTranscriptCursor>>,
    /// Images staged in the draft: ID and image.
    pub(crate) staged: Vec<(String, corv::DiscussImageAttachment)>,
    /// How the last action on the conversation, and on its tabs, went.
    pub(crate) outcome: HostStatus,
    pub(crate) page_outcome: HostStatus,
    pub(crate) detail: Option<Detail>,
    /// The step each open question card is on.
    pub(crate) steps: HashMap<String, usize>,
    live: LiveTurns,
}

impl OpenChat {
    pub(crate) fn new(
        session: DiscussSessionId,
        project: String,
        ticket: Option<TicketId>,
        stage: Option<u32>,
    ) -> Self {
        Self {
            session,
            project,
            ticket,
            stage,
            earlier: Vec::new(),
            earlier_cursor: None,
            staged: Vec::new(),
            outcome: HostStatus::Idle,
            page_outcome: HostStatus::Idle,
            detail: None,
            steps: HashMap::new(),
            live: LiveTurns::default(),
        }
    }

    /// The ticket and stage the conversation belongs to, once the store holds the ticket.
    pub(crate) fn ticket_stage(&self, store: &Store) -> Option<(TicketId, u32)> {
        let ticket = self.ticket.clone()?;
        let stage = match self.stage {
            Some(stage) => stage,
            None => store.ticket(&ticket)?.view.ticket.current_stage,
        };
        Some((ticket, stage))
    }

    /// The cursor before the oldest saved turn shown; `None` when nothing is earlier.
    pub(crate) fn before(&self, store: &Store) -> Option<DiscussTranscriptCursor> {
        match self.earlier_cursor {
            Some(cursor) => cursor,
            None => store::session_page(self.session, None).held(store)?.earlier,
        }
    }

    /// Every turn shown, oldest first: earlier pages, the latest saved page, then live turns.
    pub(crate) fn turns(&self, store: Option<&Store>) -> Vec<Turn> {
        let page = store.and_then(|store| store::session_page(self.session, None).held(store));
        self.earlier
            .iter()
            .chain(page.iter().flat_map(|page| &page.turns))
            .map(saved_turn)
            .chain(self.live.turns.iter().cloned())
            .collect()
    }

    /// The approval the conversation offers: it is its ticket's current stage and approval is due.
    pub(crate) fn approval(&self, store: &Store) -> Option<hermes::Approval> {
        let (ticket, stage) = self.ticket_stage(store)?;
        let detail = store.ticket(&ticket)?.detail?;
        let current = &detail.view.ticket;
        (current.current_stage == stage && current.current_interactive_session() == Some(self.session))
            .then(|| hermes::approval(&detail))?
    }
}

fn preference(preference: crate::MeDisplayChoice) -> crate::ChatDisplayPreference {
    match preference {
        crate::MeDisplayChoice::Default => crate::ChatDisplayPreference::Default,
        crate::MeDisplayChoice::AlwaysShow => crate::ChatDisplayPreference::AlwaysShow,
        crate::MeDisplayChoice::AlwaysHide => crate::ChatDisplayPreference::AlwaysHide,
    }
}

fn turn_row(app: &MobileApp, turn: &Turn, connected: bool) -> crate::ChatTurn {
    let text = turn
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(text) | Part::Thought(text) | Part::Code(text) | Part::Resource(text) => Some(text.as_str()),
            Part::Tool { title, .. } => Some(title.as_str()),
            Part::Image => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let detail = turn
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::Tool {
                detail: Some(detail), ..
            } if !detail.is_empty() => Some(detail.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    crate::ChatTurn {
        id: turn.id.key().into(),
        kind: match turn.role {
            Role::User => crate::ChatTurnKind::User,
            Role::Assistant => crate::ChatTurnKind::Agent,
            Role::Other => crate::ChatTurnKind::Thinking,
        },
        time: turn
            .at_ms
            .map(|time| relative_time(app, time))
            .unwrap_or_default(),
        can_copy: !text.is_empty(),
        text: text.into(),
        can_save: connected && turn.saveable(),
        has_details: !detail.is_empty(),
        detail: detail.into(),
        active: turn.status == Status::Streaming,
        status: match &turn.status {
            Status::Stopped(message) | Status::Failed(message) => message.clone().into(),
            _ => Default::default(),
        },
        ..Default::default()
    }
}

/// The Chat screen's open conversation, open picker and retained row models.
#[derive(Default)]
pub(crate) struct Chat {
    pub(crate) open: Option<OpenChat>,
    pub(crate) picker_kind: ChatPickerKind,
    pub(crate) picker_search: String,
    decisions: Rc<VecModel<crate::ChatDecision>>,
    picker_items: Rc<VecModel<crate::ChatChoice>>,
    turns: Rows<TurnId, crate::ChatTurn>,
    queue: Rows<u64, crate::ChatQueueItem>,
    stages: Nested<crate::StageItem>,
    decision_options: Nested<crate::ChatChoice>,
}

impl Chat {
    fn clear(&mut self, app: &MobileApp) {
        self.turns.set(Vec::new());
        self.queue.set(Vec::new());
        self.picker_items.set_vec(Vec::new());
        self.decisions.set_vec(Vec::new());
        app.set_chat_model(crate::ChatViewModel::default());
    }

    pub(crate) fn show(
        &mut self,
        app: &MobileApp,
        snapshot: &Snapshot,
        preferences: &Preferences,
        store: Option<&Store>,
        client: Option<&PipeClient>,
    ) {
        let Some(open) = self.open.as_mut() else {
            self.clear(app);
            return;
        };
        let connected = snapshot.connection == hermes::ConnectionPhase::ConnectedProof;
        let session = open.session;
        let live: ChatLive = client
            .map(|client| client.chat_live(session))
            .unwrap_or_default();
        let bridge = client.and_then(PipeClient::bridge);
        let pending = bridge
            .and_then(|bridge| {
                bridge
                    .read_session(session, |held| {
                        open.live.follow(held);
                        held.pending.clone()
                    })
                    .ok()
                    .flatten()
            })
            .unwrap_or_default();
        open.steps.retain(|id, _| {
            pending
                .iter()
                .any(|event| request_id(event).as_deref() == Some(id))
        });
        let page = store::session_page(session, None);
        let saved = store.and_then(|store| page.held(store));
        let pickers = Pickers::held(store, session);
        let mark = match (&live.mark, &saved) {
            _ if !pending.is_empty() => ChatMark::NeedsDecision,
            (Some(mark), _) => *mark,
            (None, Some(saved)) if saved.session.active_turn => ChatMark::Working,
            _ => ChatMark::Unknown,
        };
        // The host has reported the session's state, so it is live there.
        let ready = match mark {
            ChatMark::Unknown | ChatMark::NoChat => Eligibility::NotReady,
            _ => Eligibility::Eligible,
        };
        let running = matches!(mark, ChatMark::Working);
        let enabled = eligible(&ready, connected);
        let (state, state_reason, subagent_count) = chat_mark(&mark);
        let project = store
            .and_then(Store::projects)
            .and_then(Result::ok)
            .and_then(|projects| {
                projects
                    .into_iter()
                    .find(|project| project.id == open.project)
            });
        let earlier = store
            .and_then(|store| open.before(store))
            .and_then(|cursor| serde_json::to_string(&cursor).ok());
        let mut view = crate::ChatViewModel {
            session_id: session.to_string().into(),
            project: project
                .map(|project| project.name)
                .unwrap_or_default()
                .into(),
            state,
            state_reason,
            subagent_count,
            transcript_status: match (&saved, live.refused) {
                (None, _) if store.is_some_and(|store| page.failed(store)) => crate::LoadStatus::ErrorWithRetry,
                (_, Some(_)) => crate::LoadStatus::ErrorWithRetry,
                (None, None) => crate::LoadStatus::Loading,
                (Some(_), None) => crate::LoadStatus::Populated,
            },
            tool_preference: preference(preferences.tool_calls),
            subagent_preference: preference(preferences.subagents),
            thinking_preference: preference(preferences.thinking),
            earlier_cursor: earlier.unwrap_or_default().into(),
            queue_failed: live.refused.is_some(),
            agent: pickers
                .option(ChatPickerKind::Agent)
                .map(|option| option.value.clone())
                .or_else(|| {
                    let session = &saved.as_ref()?.session;
                    Some(
                        session
                            .team_leader_id
                            .clone()
                            .unwrap_or_else(|| session.agent_name.clone()),
                    )
                })
                .unwrap_or_default()
                .into(),
            model: pickers
                .option(ChatPickerKind::Model)
                .map(|option| option.value.clone())
                .unwrap_or_default()
                .into(),
            picker_status: match &pickers.options {
                Some(_) => crate::LoadStatus::Populated,
                None if store.is_some_and(|store| store::config_options(session).failed(store)) => {
                    crate::LoadStatus::ErrorWithRetry
                }
                None => crate::LoadStatus::Loading,
            },
            turn_running: running,
            send_enabled: enabled,
            attach_enabled: enabled,
            agent_enabled: enabled,
            model_enabled: enabled,
            command_enabled: enabled,
            mode_enabled: enabled,
            config_enabled: enabled,
            cancel_enabled: connected && running,
            rename_enabled: connected,
            reset_enabled: connected,
            remove_enabled: connected,
            action_status: load_status(&open.outcome),
            ..Default::default()
        };
        if let Some((ticket, stage)) = store.and_then(|store| open.ticket_stage(store))
            && let Some(held) = store.and_then(|store| store.ticket(&ticket))
        {
            let approve = match store.and_then(|store| open.approval(store)) {
                Some(_) => Eligibility::Eligible,
                None => Eligibility::NotReady,
            };
            let line = stage_line(&held.view, stage);
            let at = line
                .iter()
                .position(|item| item.current)
                .unwrap_or_default();
            view.ticket = held.view.ticket.title.clone().into();
            view.ticket_context = true;
            view.stages = cached(
                &self.stages,
                &["chat", &session.to_string()].join(":"),
                line[at.saturating_sub(1)..(at + 2).min(line.len())].to_vec(),
            );
            view.approve_visible = true;
            view.approve_enabled = eligible(&approve, connected);
            view.approve_reason = eligibility_reason(app, &approve, connected);
        }
        let steps = &open.steps;
        self.decisions.set_vec(
            pending
                .iter()
                .filter_map(|event| decision(&self.decision_options, event, steps, connected))
                .collect::<Vec<_>>(),
        );
        view.decisions = ModelRc::from(self.decisions.clone());
        // Saved and live turns cannot be matched, so the first live turn after saved ones is
        // marked: what was saved since the conversation connected may repeat below it.
        let mut saved_above = false;
        view.turns = self.turns.set(
            open.turns(store)
                .iter()
                .map(|turn| {
                    let mut row = turn_row(app, turn, connected);
                    let saved = matches!(turn.id, TurnId::Saved { .. });
                    row.boundary = saved_above && !saved;
                    saved_above = saved;
                    (turn.id.clone(), row)
                })
                .collect(),
        );
        view.queue = self.queue.set(
            live.queue
                .iter()
                .flatten()
                .map(|row| {
                    let item = crate::ChatQueueItem {
                        id: row.id.to_string().into(),
                        text: row.text.clone().into(),
                        claimed: row.claimed,
                    };
                    (row.id, item)
                })
                .collect(),
        );
        let search = &self.picker_search;
        let choices = if self.picker_kind == ChatPickerKind::Config {
            pickers
                .configs()
                .flat_map(|option| {
                    option
                        .options
                        .iter()
                        .filter(move |value| {
                            option.name.to_lowercase().contains(search) || value.label.to_lowercase().contains(search)
                        })
                        .map(move |value| crate::ChatChoice {
                            option_id: option.id.clone().into(),
                            id: value.value.clone().into(),
                            label: value.label.clone().into(),
                            detail: option.name.clone().into(),
                            enabled,
                            ..Default::default()
                        })
                })
                .collect()
        } else {
            pickers
                .choices(self.picker_kind, &open.live.commands)
                .into_iter()
                .filter(|(_, label, detail)| {
                    label.to_lowercase().contains(search) || detail.to_lowercase().contains(search)
                })
                .map(|(id, label, detail)| crate::ChatChoice {
                    id: id.into(),
                    label: label.into(),
                    detail: detail.into(),
                    enabled: connected,
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        };
        self.picker_items.set_vec(choices);
        view.picker_items = ModelRc::from(self.picker_items.clone());
        app.set_chat_model(view);
    }
}
