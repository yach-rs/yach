//! Resolved, sender-scoped session message suggestions.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use corv::DiscussSessionId;
use hades::project::{ListSonyaScopeSessionsInput, SonyaScope, dispatch_list_sonya_scope_sessions};
use hades::ticket::{ChildSource, SequenceDefinition, Ticket, TicketReadView, TicketState};
use hades::utils::session_enqueue::SessionEnqueue;
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{Atom, AtomKind, CaseMatching, Normalization},
};
use tokio::sync::watch;
use uuid::Uuid;

use super::{Store, StoreChange};

/// Rank mention suggestions by exact, prefix, substring, then fuzzy match.
pub fn rank_mention_matches<'a, T, const N: usize>(
    items: &'a [T],
    query: &str,
    keys: impl Fn(&'a T) -> [Option<&'a str>; N],
) -> Vec<usize> {
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let query = query.to_lowercase();
    let fuzzy = Atom::new(
        &query,
        CaseMatching::Ignore,
        Normalization::Never,
        AtomKind::Fuzzy,
        false,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buffer = Vec::new();
    let mut matches: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let rank = keys(item)
                .into_iter()
                .flatten()
                .filter_map(|key| {
                    let key = key.to_lowercase();
                    let (tier, score) = if key == query {
                        (0, 0)
                    } else if key.starts_with(&query) {
                        (1, 0)
                    } else if key.contains(&query) {
                        (2, 0)
                    } else {
                        (
                            3,
                            u16::MAX - fuzzy.score(Utf32Str::new(&key, &mut buffer), &mut matcher)?,
                        )
                    };
                    Some((tier, score))
                })
                .min()?;
            Some((rank, index))
        })
        .collect();
    matches.sort_unstable();
    matches.into_iter().map(|(_, index)| index).collect()
}

/// Builds a file reference using its workspace-relative path.
pub fn file_reference_token(name: &str, path: &str) -> String {
    reference_token(name, "path", path)
}

/// Builds a workbook reference using its durable identity.
pub fn workbook_reference_token(name: &str, id: Uuid) -> String {
    reference_token(name, "workbookId", &id.to_string())
}

fn reference_token(name: &str, key: &str, value: &str) -> String {
    let mut token = ["@", name, " [", key, "="].concat();
    for character in value.chars() {
        if matches!(character, '\\' | ']') {
            token.push('\\');
        }
        token.push(character);
    }
    token.push(']');
    token
}

/// Stable destination inserted into a message, not a session identity.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MessageRecipientAddress {
    /// The project's Sonya conversation.
    ProjectSonya,
    /// The current interactive conversation of a ticket.
    Ticket { ticket_id: String },
}

/// One currently messageable destination.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageRecipient {
    pub address: MessageRecipientAddress,
    pub label: String,
    pub identifier: String,
    pub busy: bool,
}

#[derive(Default)]
pub(super) struct Recipients {
    state: Mutex<RecipientState>,
}

#[derive(Default)]
struct RecipientState {
    cache: HashMap<DiscussSessionId, Vec<MessageRecipient>>,
    debate_candidates: Vec<super::DebateCandidate>,
    wake: Option<watch::Sender<u64>>,
}

#[derive(Clone)]
struct Candidate {
    session: DiscussSessionId,
    project: String,
    recipient: MessageRecipient,
}

fn ticket_candidate(view: &TicketReadView, source: &dyn SessionEnqueue) -> Option<Candidate> {
    let ticket = &view.ticket;
    let remote = view
        .placements
        .iter()
        .any(|placement| placement.stage_number == ticket.current_stage && placement.machine.is_some());
    eligible_ticket(ticket, remote, source)
}

fn eligible_ticket(ticket: &Ticket, remote: bool, source: &dyn SessionEnqueue) -> Option<Candidate> {
    if ticket.state != TicketState::Active || remote {
        return None;
    }
    if ticket.entries.iter().any(|entry| {
        entry.stage_number == ticket.current_stage
            && matches!(&entry.definition, SequenceDefinition::Stage { stage } if matches!(&stage.child, ChildSource::Agent { .. }))
    }) {
        return None;
    }
    let session = ticket.current_interactive_session()?;
    let eligibility = source.eligibility(session);
    if !eligibility.eligible() {
        return None;
    }
    Some(Candidate {
        session,
        project: ticket.project_id.0.clone(),
        recipient: MessageRecipient {
            address: MessageRecipientAddress::Ticket {
                ticket_id: ticket.id.0.clone(),
            },
            label: ticket.title.clone(),
            identifier: ticket.id.0.clone(),
            busy: eligibility.busy,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;

    use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
    use corv::DiscussSessionId;
    use hades::project::{
        ProjectDomain, ProjectRequest, ProjectRequestPayload, ProjectResponse, ResearcherSession, SonyaScope,
        SonyaScopeSession,
    };
    use hades::ticket::{EntryStatus, ProjectId, SequenceDefinition, Ticket, TicketReadView};
    use hades::utils::session_enqueue::{EnqueueOutcome, SessionEligibility, SessionEnqueue};
    use serde_json::json;

    use super::super::builds::LiveLogs;
    use super::super::types::{Inner, State, TicketSlot};
    use super::super::{Store, StoreChange, StoredTicket};
    use super::{Candidate, MessageRecipient, MessageRecipientAddress, eligible_ticket, resolve};

    #[test]
    fn reference_tokens_preserve_spelling_and_escape_values() {
        let id = "00000000-0000-4000-8000-000000000001".parse().unwrap();
        assert_eq!(super::file_reference_token("a.rs", "src/a.rs"), "@a.rs [path=src/a.rs]");
        assert_eq!(super::file_reference_token("a]b", "a\\b]c"), "@a]b [path=a\\\\b\\]c]");
        assert_eq!(
            super::workbook_reference_token("Plan", id),
            "@Plan [workbookId=00000000-0000-4000-8000-000000000001]"
        );
    }

    #[derive(Default)]
    struct FakeSource(Mutex<HashMap<DiscussSessionId, SessionEligibility>>);

    impl FakeSource {
        fn set(&self, session: DiscussSessionId, ready: bool, admitted: bool, busy: bool) {
            self.0
                .lock()
                .unwrap()
                .insert(session, SessionEligibility { ready, admitted, busy });
        }
    }

    #[async_trait::async_trait]
    impl SessionEnqueue for FakeSource {
        fn eligibility(&self, session: DiscussSessionId) -> SessionEligibility {
            self.0
                .lock()
                .unwrap()
                .get(&session)
                .copied()
                .unwrap_or(SessionEligibility {
                    ready: false,
                    admitted: false,
                    busy: false,
                })
        }

        async fn enqueue(&self, _session: DiscussSessionId, _text: String) -> EnqueueOutcome {
            EnqueueOutcome::Queued
        }
    }

    fn ticket(session: DiscussSessionId) -> Ticket {
        serde_json::from_value(json!({
            "id": "t1", "projectId": "project", "title": "Ticket one",
            "state": "active", "currentStage": 1,
            "entries": [{
                "stageNumber": 1,
                "definition": {"stage": {"stage": {
                    "child": {"interactive": {"config": {"provider": "test"}}},
                    "gate": "userOpen"
                }}},
                "status": "running", "childFlowId": null,
                "executionId": "00000000-0000-0000-0000-000000000001",
                "sessionId": session
            }]
        }))
        .unwrap()
    }

    fn view(ticket: Ticket) -> TicketReadView {
        serde_json::from_value(json!({
            "ticket": ticket, "projectName": "Project", "gates": [],
            "currentFact": {"kind": "activeWork", "text": "working"},
            "record": {"level": "full", "reason": null, "shape": null,
                "files": [], "commits": [], "scripts": null},
            "placements": []
        }))
        .unwrap()
    }

    fn store(ticket: Ticket, sonya: DiscussSessionId) -> (Store, Arc<Mutex<Vec<SonyaScopeSession>>>) {
        let associations = Arc::new(Mutex::new(vec![SonyaScopeSession {
            scope: SonyaScope::Project {
                project_id: ProjectId("project".into()),
            },
            provider: "test".into(),
            session_id: sonya,
        }]));
        let responses = Arc::clone(&associations);
        let (sender, mut bus) = MockBus::new(8);
        tokio::spawn(async move {
            loop {
                let request = bus
                    .expect_request::<ProjectDomain, ProjectRequest>(Duration::from_secs(3600))
                    .await;
                let response = match request.payload {
                    ProjectRequestPayload::ListSonyaScopeSessions {} => ProjectResponse::SonyaScopeSessionsListed {
                        sessions: responses.lock().unwrap().clone(),
                    },
                    ProjectRequestPayload::ListResearcherSessions {} => ProjectResponse::ResearcherSessionsListed {
                        sessions: vec![ResearcherSession {
                            researcher_id: "context".into(),
                            name: "Vera".into(),
                            session_id: "00000000-0000-4000-8000-000000000012".parse().unwrap(),
                            provider: "test".into(),
                        }],
                    },
                    _ => panic!("unexpected project read"),
                };
                let _ = request.reply_to.send(Ok(response));
            }
        });
        let (changes, _) = tokio::sync::broadcast::channel(32);
        let id = ticket.id.clone();
        let mut state = State::default();
        state.tickets.insert(
            id.clone(),
            TicketSlot {
                ticket: Some(StoredTicket {
                    view: view(ticket),
                    detail: None,
                }),
                ..Default::default()
            },
        );
        state.ticket_order.push(id);
        state.tickets_loaded = Some(Ok(()));
        let store = Store {
            inner: Arc::new(Inner {
                reads: crate::store::host::Reads {
                    requests: BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
                    remote: None,
                },
                events: tokio::sync::broadcast::channel(1).1,
                runtime: tokio::runtime::Handle::current(),
                state: Mutex::new(state),
                changes,
                live: LiveLogs::default(),
                recipients: Default::default(),
            }),
        };
        (store, associations)
    }

    async fn sessions_changed(changes: &mut tokio::sync::broadcast::Receiver<StoreChange>) {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if matches!(changes.recv().await.unwrap(), StoreChange::Sessions) {
                    break;
                }
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn debate_candidates_include_durable_sessions_across_projects_without_changing_recipients() {
        use super::super::{DebateAvailability, DebateCandidateKind};

        let first = DiscussSessionId::new();
        let second = DiscussSessionId::new();
        let sonya = DiscussSessionId::new();
        let application = DiscussSessionId::new();
        let (store, associations) = store(ticket(first), sonya);
        associations.lock().unwrap().push(SonyaScopeSession {
            scope: SonyaScope::Application,
            provider: "test".into(),
            session_id: application,
        });
        let mut other = ticket(second);
        other.id.0 = "t2".into();
        other.project_id.0 = "other".into();
        {
            let mut state = store.state();
            state.ticket_order.push(other.id.clone());
            state.tickets.insert(
                other.id.clone(),
                TicketSlot {
                    ticket: Some(StoredTicket {
                        view: view(other),
                        detail: None,
                    }),
                    ..Default::default()
                },
            );
        }
        let source = Arc::new(FakeSource::default());
        source.set(first, true, true, false);
        source.set(second, true, true, true);
        source.set(sonya, true, true, false);
        source.set(application, true, true, false);
        let (_wake, readiness) = tokio::sync::watch::channel(0_u64);
        let mut changes = store.subscribe();
        store.bind_recipient_source(source, readiness);
        sessions_changed(&mut changes).await;
        let candidates = store.debate_candidates();
        let find = |id| {
            candidates
                .iter()
                .find(|candidate| candidate.session == id)
                .unwrap()
        };
        assert_eq!(find(first).kind, DebateCandidateKind::Ticket { ticket_id: "t1".into() });
        assert_eq!(
            find(second).kind,
            DebateCandidateKind::Ticket { ticket_id: "t2".into() }
        );
        assert_eq!(find(second).availability, DebateAvailability::Busy);
        assert_eq!(
            find(sonya).kind,
            DebateCandidateKind::ProjectSonya {
                project_id: "project".into()
            }
        );
        assert_eq!(find(application).kind, DebateCandidateKind::WorkshopSonya);
        let vera = "00000000-0000-4000-8000-000000000012".parse().unwrap();
        assert_eq!(
            find(vera).kind,
            DebateCandidateKind::Researcher {
                researcher_id: "context".into()
            }
        );
        assert_eq!(find(vera).availability, DebateAvailability::Disconnected);
        assert_eq!(find(vera).label, "Vera");
        assert_eq!(store.messageable_recipients(first).len(), 1);
        assert_eq!(
            store.messageable_recipients(first)[0].address,
            MessageRecipientAddress::ProjectSonya
        );
        assert!(store.messageable_recipients(second).is_empty());
    }

    #[tokio::test]
    async fn store_watch_recomputes_and_announces_sonya_eligibility() {
        let sender = DiscussSessionId::new();
        let sonya = DiscussSessionId::new();
        let (store, _associations) = store(ticket(sender), sonya);
        let mut changes = store.subscribe();
        assert!(store.messageable_recipients(sender).is_empty());
        let source = Arc::new(FakeSource::default());
        source.set(sender, true, true, false);
        source.set(sonya, false, true, false);
        let (wake, readiness) = tokio::sync::watch::channel(0_u64);
        store.bind_recipient_source(source.clone(), readiness);
        sessions_changed(&mut changes).await;
        assert!(store.messageable_recipients(sender).is_empty());
        source.set(sonya, true, false, false);
        wake.send_replace(1);
        // A non-admitted session remains unavailable; the next change is observable below.
        source.set(sonya, true, true, true);
        wake.send_replace(2);
        sessions_changed(&mut changes).await;
        let recipients = store.messageable_recipients(sender);
        assert_eq!(recipients.len(), 1);
        assert_eq!(recipients[0].address, MessageRecipientAddress::ProjectSonya);
        assert!(recipients[0].busy);
        assert_eq!(store.messageable_recipients(sonya).len(), 1);
        source.set(sonya, false, true, false);
        wake.send_replace(3);
        sessions_changed(&mut changes).await;
        assert!(store.messageable_recipients(sender).is_empty());
        assert!(store.messageable_recipients(sonya).is_empty());
    }

    #[tokio::test]
    async fn sonya_without_project_association_is_not_a_sender_or_target() {
        let sender = DiscussSessionId::new();
        let sonya = DiscussSessionId::new();
        let (store, associations) = store(ticket(sender), sonya);
        associations.lock().unwrap().clear();
        let source = Arc::new(FakeSource::default());
        source.set(sender, true, true, false);
        source.set(sonya, true, true, false);
        let (wake, readiness) = tokio::sync::watch::channel(0_u64);
        let mut changes = store.subscribe();
        store.bind_recipient_source(source, readiness);
        sessions_changed(&mut changes).await;
        assert!(store.messageable_recipients(sender).is_empty());
        assert!(store.messageable_recipients(sonya).is_empty());
        *associations.lock().unwrap() = vec![SonyaScopeSession {
            scope: SonyaScope::Project {
                project_id: ProjectId("project".into()),
            },
            provider: "test".into(),
            session_id: sonya,
        }];
        wake.send_replace(1);
        sessions_changed(&mut changes).await;
        assert_eq!(
            store.messageable_recipients(sender)[0].address,
            MessageRecipientAddress::ProjectSonya
        );
    }

    #[tokio::test]
    async fn historical_ticket_session_does_not_identify_project() {
        let old = DiscussSessionId::new();
        let sonya = DiscussSessionId::new();
        let mut old_ticket = ticket(old);
        old_ticket.current_stage = 2;
        let (store, _associations) = store(old_ticket, sonya);
        let source = Arc::new(FakeSource::default());
        source.set(old, true, true, false);
        source.set(sonya, true, true, false);
        let (_wake, readiness) = tokio::sync::watch::channel(0_u64);
        let mut changes = store.subscribe();
        store.bind_recipient_source(source, readiness);
        sessions_changed(&mut changes).await;
        assert!(store.messageable_recipients(old).is_empty());
        assert!(store.messageable_recipients(sonya).is_empty());
    }

    #[test]
    fn current_local_interactive_session_requires_live_admission() {
        let source = FakeSource::default();
        let session = DiscussSessionId::new();
        let ticket = ticket(session);
        assert!(eligible_ticket(&ticket, false, &source).is_none());
        source.set(session, true, false, false);
        assert!(eligible_ticket(&ticket, false, &source).is_none());
        source.set(session, true, true, true);
        let recipient = eligible_ticket(&ticket, false, &source).unwrap();
        assert_eq!(recipient.project, "project");
        assert_eq!(recipient.session, session);
        assert_eq!(recipient.recipient.identifier, "t1");
        assert_eq!(recipient.recipient.label, "Ticket one");
        assert!(recipient.recipient.busy);
        assert!(eligible_ticket(&ticket, true, &source).is_none());
    }

    #[test]
    fn old_noncurrent_and_nonrunning_stages_do_not_resolve() {
        let source = FakeSource::default();
        let session = DiscussSessionId::new();
        source.set(session, true, true, false);
        let mut ticket = ticket(session);
        ticket.current_stage = 2;
        assert!(eligible_ticket(&ticket, false, &source).is_none());
        ticket.current_stage = 1;
        ticket.entries[0].status = EntryStatus::Upcoming;
        assert!(eligible_ticket(&ticket, false, &source).is_none());
        ticket.entries[0].status = EntryStatus::Running;
        if let SequenceDefinition::Stage { stage } = &mut ticket.entries[0].definition {
            stage.child = serde_json::from_value(json!({"agent": {"config": {
                "provider": "test", "agent": "agent", "prompt": "",
                "maxTurns": null, "maxToolCalls": null, "timeoutSeconds": null,
                "maxTicks": null, "maxDurationMs": null, "sluiceMcpEnabled": false
            }}}))
            .unwrap();
        }
        assert!(eligible_ticket(&ticket, false, &source).is_none());
    }

    #[tokio::test]
    async fn fake_readiness_sender_signals_eligibility_changes() {
        let source = FakeSource::default();
        let session = DiscussSessionId::new();
        let ticket = ticket(session);
        let (wake, mut readiness) = tokio::sync::watch::channel(0_u64);
        source.set(session, true, true, false);
        wake.send_replace(1);
        readiness.changed().await.unwrap();
        assert!(eligible_ticket(&ticket, false, &source).is_some());
        source.set(session, false, true, false);
        wake.send_replace(2);
        readiness.changed().await.unwrap();
        assert!(eligible_ticket(&ticket, false, &source).is_none());
    }

    #[test]
    fn disconnected_or_unadmitted_sonya_is_not_a_candidate() {
        let source = FakeSource::default();
        let sonya = DiscussSessionId::new();
        source.set(sonya, false, true, false);
        assert!(!source.eligibility(sonya).eligible());
        source.set(sonya, true, false, false);
        assert!(!source.eligibility(sonya).eligible());
        source.set(sonya, true, true, false);
        assert!(source.eligibility(sonya).eligible());
    }

    fn candidate(session: DiscussSessionId, project: &str, address: MessageRecipientAddress, busy: bool) -> Candidate {
        Candidate {
            session,
            project: project.to_owned(),
            recipient: MessageRecipient {
                address,
                label: "name".to_owned(),
                identifier: "id".to_owned(),
                busy,
            },
        }
    }

    #[test]
    fn resolution_excludes_self_and_other_projects_but_retains_busy() {
        let sender = DiscussSessionId::new();
        let peer = DiscussSessionId::new();
        let other = DiscussSessionId::new();
        let candidates = vec![
            candidate(sender, "a", MessageRecipientAddress::ProjectSonya, false),
            candidate(
                peer,
                "a",
                MessageRecipientAddress::Ticket {
                    ticket_id: "ticket".into(),
                },
                true,
            ),
            candidate(other, "b", MessageRecipientAddress::ProjectSonya, false),
        ];
        let result = resolve(&candidates);
        assert_eq!(result[&sender], vec![candidates[1].recipient.clone()]);
        assert!(result[&sender][0].busy);
        assert!(!result.contains_key(&DiscussSessionId::new()));
    }

    #[test]
    fn ambiguous_sender_is_not_resolved() {
        let sender = DiscussSessionId::new();
        let candidates = vec![
            candidate(sender, "a", MessageRecipientAddress::ProjectSonya, false),
            candidate(sender, "b", MessageRecipientAddress::ProjectSonya, false),
        ];
        assert!(!resolve(&candidates).contains_key(&sender));
    }
}

fn resolve(candidates: &[Candidate]) -> HashMap<DiscussSessionId, Vec<MessageRecipient>> {
    let mut result = HashMap::new();
    for sender in candidates {
        // Ambiguous durable associations cannot establish a sender's project.
        if candidates
            .iter()
            .filter(|candidate| candidate.session == sender.session)
            .count()
            != 1
        {
            continue;
        }
        let list = candidates
            .iter()
            .filter(|candidate| candidate.project == sender.project && candidate.session != sender.session)
            .map(|candidate| candidate.recipient.clone())
            .collect();
        result.insert(sender.session, list);
    }
    result
}

impl Store {
    /// The durable debate participant candidates from the last resolution.
    pub fn debate_candidates(&self) -> Vec<super::DebateCandidate> {
        self.inner
            .recipients
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .debate_candidates
            .clone()
    }

    /// Returns the held suggestions for a qualified session without reading the bus.
    pub fn messageable_recipients(&self, session: DiscussSessionId) -> Vec<MessageRecipient> {
        self.inner
            .recipients
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cache
            .get(&session)
            .cloned()
            .unwrap_or_default()
    }

    /// Bind live eligibility and follow changes on the store's executor.
    pub fn bind_recipient_source(&self, source: Arc<dyn SessionEnqueue>, mut readiness: watch::Receiver<u64>) {
        let (wake, mut updates) = watch::channel(0u64);
        {
            let mut state = self
                .inner
                .recipients
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.wake.is_some() {
                return;
            }
            state.wake = Some(wake);
        }
        let weak = Arc::downgrade(&self.inner);
        self.inner.runtime.spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else { break };
                let store = Store { inner };
                store.recompute_recipients(source.as_ref()).await;
                drop(store);
                tokio::select! {
                    changed = readiness.changed() => if changed.is_err() { break; },
                    changed = updates.changed() => if changed.is_err() { break; },
                }
            }
        });
    }

    pub(super) fn refresh_recipients(&self) {
        let state = self
            .inner
            .recipients
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(wake) = &state.wake {
            wake.send_modify(|value| *value = value.wrapping_add(1));
        }
    }

    async fn recompute_recipients(&self, source: &dyn SessionEnqueue) {
        let associations =
            dispatch_list_sonya_scope_sessions(&self.inner.reads.requests, ListSonyaScopeSessionsInput {})
                .await
                .ok()
                .map(|output| output.sessions);
        let debate_candidates = self
            .resolve_debate_candidates(associations.as_deref(), source)
            .await;
        let mut candidates = Vec::new();
        if let Some(associations) = associations {
            for association in associations {
                let SonyaScope::Project { project_id } = association.scope else {
                    continue;
                };
                let eligibility = source.eligibility(association.session_id);
                if eligibility.eligible() {
                    candidates.push(Candidate {
                        session: association.session_id,
                        project: project_id.0,
                        recipient: MessageRecipient {
                            address: MessageRecipientAddress::ProjectSonya,
                            label: "Sonya".to_owned(),
                            identifier: "ProjectSonya".to_owned(),
                            busy: eligibility.busy,
                        },
                    });
                }
            }
            if let Some(Ok(tickets)) = self.tickets() {
                candidates.extend(
                    tickets
                        .iter()
                        .filter_map(|ticket| ticket_candidate(&ticket.view, source)),
                );
            }
        }
        let cache = resolve(&candidates);
        let changed = {
            let mut state = self
                .inner
                .recipients
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.cache == cache && state.debate_candidates == debate_candidates {
                false
            } else {
                state.cache = cache;
                state.debate_candidates = debate_candidates;
                true
            }
        };
        if changed {
            self.announce(StoreChange::Sessions);
        }
    }
}
