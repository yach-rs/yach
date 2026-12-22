//! Applying the bus broadcasts: each one marks or re-reads only the unit it names.

use std::collections::HashSet;

use aves::flow::FlowBroadcast;
use corv::DiscussBroadcast;
use hades::documents::DocumentsBroadcast;
use hades::gate::GateBroadcast;
use hades::project::ProjectBroadcast;
use hades::reviews::ReviewBroadcast;
use hades::tasks::TaskBroadcast;
use hades::ticket::{EntryStatus, SequenceDefinition, TicketBroadcast, TicketId, TicketState};
use hades::user::UserBroadcast;
use hades::utils::events::YachBroadcast;
use hades::workshop::WorkshopBroadcast;

use super::queries::{FILE_REVIEW_DETAIL, FILES_DETAIL};
use super::reads::read_orders;
use super::types::{FLOWS_KEY, GlobalUnit, Scope, State, Store, StoreChange, orders};

impl Store {
    /// Re-reads only the unit a broadcast names.
    pub(super) fn apply(&self, event: YachBroadcast) {
        if !matches!(
            event,
            YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged { .. })
                | YachBroadcast::Project(ProjectBroadcast::TicketEvidenceChanged { .. })
        ) && matches!(
            event,
            YachBroadcast::Project(_) | YachBroadcast::Ticket(_) | YachBroadcast::Discuss(_)
        ) {
            Self::mark_queries(&mut self.state(), Scope::Sessions, None);
            self.announce(StoreChange::Sessions);
            self.refresh_recipients();
        }
        self.apply_user(&event);
        self.apply_machine(&event);
        let changed_run = match &event {
            YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged { run_id, .. }) => Some(*run_id),
            _ => None,
        };
        self.apply_event(event);
        // The row is marked stale first, so followers who ask again read the run's current state.
        if let Some(run_id) = changed_run {
            self.inner.live.end(run_id);
        }
    }

    /// Marks the machine-wide units a broadcast concerns. Nothing is read until a view asks again.
    pub(super) fn apply_machine(&self, event: &YachBroadcast) {
        match event {
            YachBroadcast::Machine(_) => self.invalidate_global(GlobalUnit::Machine),
            YachBroadcast::Enclave(_) => self.invalidate_global(GlobalUnit::Enclave),
            // The certified machines are read for the user's public id, which the profile carries.
            YachBroadcast::User(UserBroadcast::StateChanged) => {
                self.invalidate_global(GlobalUnit::Enclave);
                self.invalidate_global(GlobalUnit::PersonalChain);
            }
            YachBroadcast::Coordination(_) => {
                self.invalidate_global(GlobalUnit::PersonalChain);
                self.invalidate_global(GlobalUnit::Sharing);
            }
            YachBroadcast::Project(ProjectBroadcast::ProjectChanged { .. }) => {
                self.invalidate_global(GlobalUnit::Sharing);
            }
            YachBroadcast::Flow(
                FlowBroadcast::ExecutionStatusChanged { .. }
                | FlowBroadcast::Started { .. }
                | FlowBroadcast::Aborted { .. },
            ) => self.invalidate_global(GlobalUnit::Executions),
            YachBroadcast::Discuss(
                DiscussBroadcast::CatalogChanged
                | DiscussBroadcast::ProviderRuntimeChanged { .. }
                | DiscussBroadcast::ProviderRemoved { .. },
            ) => self.invalidate_global(GlobalUnit::DiscussCatalog),
            _ => {}
        }
    }

    /// Marks and re-reads the unit one broadcast names.
    pub(super) fn apply_event(&self, event: YachBroadcast) {
        match event {
            YachBroadcast::Project(ProjectBroadcast::TicketEvidenceChanged { ticket_id }) => {
                {
                    let mut state = self.state();
                    for ((_, scope, id, detail), query) in &mut state.queries {
                        if *scope == Scope::Ticket
                            && *id == ticket_id
                            && (detail == FILES_DETAIL || detail == FILE_REVIEW_DETAIL)
                        {
                            query.stale = true;
                            query.version = query.version.wrapping_add(1);
                        }
                    }
                }
                self.announce(StoreChange::TicketFiles {
                    ticket_id: TicketId(ticket_id),
                });
            }
            YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged {
                ticket_id: Some(ticket_id),
                ..
            }) => {
                let needs_refresh = self.state().tickets.get(&ticket_id).is_none_or(|slot| {
                    slot.ticket.as_ref().is_none_or(|stored| {
                        let ticket = &stored.view.ticket;
                        ticket.state != TicketState::Active
                            || !ticket.entries.iter().any(|entry| {
                                entry.stage_number == ticket.current_stage
                                    && entry.status == EntryStatus::Running
                                    && matches!(entry.definition, SequenceDefinition::Stage { .. })
                            })
                    })
                });
                self.invalidate_ticket_queries(ticket_id.clone());
                if needs_refresh {
                    self.refresh_ticket(ticket_id);
                }
            }
            YachBroadcast::Task(TaskBroadcast::TasksChanged { ticket_id })
            | YachBroadcast::Documents(DocumentsBroadcast::DocumentsChanged { ticket_id })
            | YachBroadcast::Reviews(ReviewBroadcast::ReviewsChanged { ticket_id }) => {
                self.invalidate_ticket_queries(ticket_id);
            }
            YachBroadcast::Workshop(
                WorkshopBroadcast::Trials | WorkshopBroadcast::Suggestions | WorkshopBroadcast::Drafts,
            ) => {
                self.invalidate_global(GlobalUnit::Workshop);
            }
            YachBroadcast::Gate(GateBroadcast::PoliciesChanged) => self.invalidate_global(GlobalUnit::Policies),
            YachBroadcast::Workshop(WorkshopBroadcast::Permissions) => self.invalidate_global(GlobalUnit::Permissions),
            YachBroadcast::Task(TaskBroadcast::SchemasChanged) => self.invalidate_global(GlobalUnit::TaskSchemas),
            YachBroadcast::Reviews(ReviewBroadcast::SchemasChanged) => {
                self.invalidate_global(GlobalUnit::ReviewSchemas)
            }
            YachBroadcast::Workshop(WorkshopBroadcast::Work | WorkshopBroadcast::Links) => {
                self.invalidate_global(GlobalUnit::Workshop);
                let projects = {
                    let mut state = self.state();
                    let projects = state
                        .queries
                        .keys()
                        .filter_map(|(_, scope, id, _)| (*scope == Scope::Project).then_some(id.clone()))
                        .collect::<HashSet<_>>();
                    Self::mark_queries(&mut state, Scope::Project, None);
                    projects
                };
                for project in projects {
                    self.announce(StoreChange::Project(project));
                }
            }
            // These name no project or ticket, so every held answer may be stale.
            YachBroadcast::Documents(DocumentsBroadcast::WorkbookCatalogChanged) | YachBroadcast::Coordination(_) => {
                self.mark_all_queries();
            }
            // Only the flow lists depend on the definitions, so nothing else is touched.
            YachBroadcast::Flow(FlowBroadcast::DefinitionChanged { .. }) => self.mark_key(FLOWS_KEY),
            YachBroadcast::Project(ProjectBroadcast::ProjectCreated { .. }) => self.refresh(),
            YachBroadcast::Project(
                ProjectBroadcast::ProjectChanged { project_id } | ProjectBroadcast::ProjectRenamed { project_id, .. },
            ) => {
                self.refresh();
                // An empty project names what every project shares, such as a global workbook.
                if project_id.is_empty() {
                    self.mark_all_queries();
                }
                self.mark_project_stale(&project_id);
                self.refresh_tickets_where(|ticket| ticket.view.ticket.project_id.0 == project_id);
            }
            YachBroadcast::Project(ProjectBroadcast::MachineTrustConfirmed) => {
                self.invalidate_global(GlobalUnit::Machine);
            }
            YachBroadcast::Project(ProjectBroadcast::MachineRemovalCompleted { .. }) => {
                self.invalidate_global(GlobalUnit::Machine);
                self.mark_projects_stale();
            }
            YachBroadcast::Project(ProjectBroadcast::GlobalCanvasChanged) => self.mark_projects_stale(),
            YachBroadcast::Project(ProjectBroadcast::ReceivedReviewChanged { project_id, .. }) => {
                self.invalidate(Scope::Project, &project_id);
            }
            YachBroadcast::Ticket(TicketBroadcast::TicketCreated { ticket_id, .. }) => {
                self.read_ticket(ticket_id, true)
            }
            YachBroadcast::Ticket(TicketBroadcast::TicketChanged { ticket_id }) => {
                tracing::debug!(ticket_id = %ticket_id.0, "Hermes received TicketChanged");
                self.read_ticket(ticket_id, true);
            }
            YachBroadcast::Project(ProjectBroadcast::TicketOrderChanged { project_id }) => {
                self.read(project_id, orders, read_orders);
            }
            YachBroadcast::Ticket(TicketBroadcast::SessionChanged { session_id }) => {
                self.refresh_tickets_where(|ticket| {
                    ticket
                        .view
                        .ticket
                        .entries
                        .iter()
                        .any(|entry| entry.session_id == Some(session_id))
                });
            }
            // A publication outcome may change any ticket and the publication facts the Workshop shows.
            YachBroadcast::Publishing(_) => {
                self.refresh_tickets_where(|_| true);
                self.invalidate_global(GlobalUnit::Workshop);
            }
            YachBroadcast::Gate(
                GateBroadcast::DecisionRecorded { ticket_id, .. }
                | GateBroadcast::VoteRecorded { ticket_id, .. }
                | GateBroadcast::EvaluationChanged { ticket_id, .. },
            ) => self.read_ticket(TicketId(ticket_id), true),
            _ => {}
        }
    }

    /// Marks one project's context, facts and landings stale and announces it, so the interfaces showing the
    /// project ask for them again; nothing is read for a project nobody asks about.
    pub(super) fn mark_project_stale(&self, project_id: &str) {
        if Self::mark_stale(&mut self.state(), project_id) {
            self.announce(StoreChange::Project(project_id.to_owned()));
        }
    }

    pub(super) fn mark_projects_stale(&self) {
        let ids = {
            let mut state = self.state();
            let ids = state.contexts.keys().cloned().collect::<Vec<_>>();
            for id in &ids {
                Self::mark_stale(&mut state, id);
            }
            ids
        };
        for id in ids {
            self.announce(StoreChange::Project(id));
        }
    }

    /// Returns whether the store holds the project.
    pub(super) fn mark_stale(state: &mut State, project_id: &str) -> bool {
        Self::mark_queries(state, Scope::Project, Some(project_id));
        if let Some(slot) = state.facts.get_mut(project_id) {
            slot.stale = true;
        }
        if let Some(slot) = state.project_logos.get_mut(project_id) {
            slot.stale = true;
        }
        if let Some(slot) = state.landings.get_mut(project_id) {
            slot.stale = true;
        }
        match state.contexts.get_mut(project_id) {
            Some(slot) => {
                slot.stale = true;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;
    use std::sync::{Arc, Mutex};

    use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
    use hades::project::ProjectBroadcast;
    use hades::tasks::TaskBroadcast;
    use hades::ticket::{TicketBroadcast, TicketFileReviewAggregate, TicketFilesAggregate, TicketId};
    use hades::utils::events::YachBroadcast;
    use tokio::sync::{broadcast, oneshot};

    use super::{FILE_REVIEW_DETAIL, FILES_DETAIL, Scope, Store, StoreChange};
    use crate::store::builds::LiveLogs;
    use crate::store::host::Reads;
    use crate::store::types::{Inner, QueryKey, State};

    fn store() -> Store {
        let (sender, _bus) = MockBus::new(8);
        Store {
            inner: Arc::new(Inner {
                reads: Reads {
                    requests: BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
                    remote: None,
                },
                events: broadcast::channel(1).1,
                runtime: tokio::runtime::Handle::current(),
                state: Mutex::new(State::default()),
                changes: broadcast::channel(256).0,
                live: LiveLogs::default(),
                recipients: Default::default(),
            }),
        }
    }

    fn key(id: &str, detail: &str) -> QueryKey {
        (
            TypeId::of::<TicketFilesAggregate>(),
            Scope::Ticket,
            id.to_owned(),
            detail.to_owned(),
        )
    }

    fn review_key(id: &str) -> QueryKey {
        (
            TypeId::of::<TicketFileReviewAggregate>(),
            Scope::Ticket,
            id.to_owned(),
            FILE_REVIEW_DETAIL.to_owned(),
        )
    }

    #[tokio::test]
    async fn evidence_changes_only_the_named_files_answer() {
        let store = store();
        let mut changes = store.subscribe();
        let keys = [
            key("a", FILES_DETAIL),
            review_key("a"),
            key("a", "other"),
            key("b", FILES_DETAIL),
            review_key("b"),
        ];
        for key in &keys {
            store.state().queries.entry(key.clone()).or_default();
        }
        store.apply(YachBroadcast::Project(ProjectBroadcast::TicketEvidenceChanged {
            ticket_id: "a".into(),
        }));
        let state = store.state();
        assert!(state.queries[&keys[0]].stale);
        assert!(state.queries[&keys[1]].stale);
        assert!(!state.queries[&keys[2]].stale);
        assert!(!state.queries[&keys[3]].stale);
        assert!(!state.queries[&keys[4]].stale);
        assert!(state.tickets.is_empty());
        drop(state);
        assert!(matches!(changes.try_recv(), Ok(StoreChange::TicketFiles { ticket_id }) if ticket_id.0 == "a"));
        assert!(changes.try_recv().is_err());
    }

    #[tokio::test]
    async fn ticket_write_invalidation_stales_review_only_for_its_owner() {
        let store = store();
        let own = review_key("a");
        let other = review_key("b");
        store.state().queries.entry(own.clone()).or_default();
        store.state().queries.entry(other.clone()).or_default();
        let mut changes = store.subscribe();
        store.invalidate(Scope::Ticket, "a");
        let state = store.state();
        assert!(state.queries[&own].stale);
        assert!(!state.queries[&other].stale);
        drop(state);
        assert!(matches!(changes.try_recv(), Ok(StoreChange::TicketQueries { ticket_id, .. }) if ticket_id.0 == "a"));
    }

    #[tokio::test]
    async fn invalidated_review_answer_is_read_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::store::queries::Held;

        let store = store();
        let reads = Arc::new(AtomicUsize::new(0));
        let question = || {
            let reads = Arc::clone(&reads);
            Held::read_by(
                (Scope::Ticket, "a".to_owned(), FILE_REVIEW_DETAIL.to_owned()),
                async move { Ok::<_, Option<()>>(reads.fetch_add(1, Ordering::SeqCst) + 1) },
            )
        };
        assert_eq!(*question().ask(&store).await.unwrap(), 1);
        assert_eq!(*question().ask(&store).await.unwrap(), 1);
        store.invalidate(Scope::Ticket, "a");
        assert_eq!(*question().ask(&store).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn received_review_is_held_until_registration_or_local_write() {
        use crate::store::queries::Held;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let store = store();
        let reads = Arc::new(AtomicUsize::new(0));
        let question = || {
            let reads = Arc::clone(&reads);
            Held::read_by(
                (
                    Scope::Project,
                    "project".to_owned(),
                    "received-file-review:chain:change".to_owned(),
                ),
                async move { Ok::<_, Option<()>>(reads.fetch_add(1, Ordering::SeqCst) + 1) },
            )
        };
        assert_eq!(*question().ask(&store).await.unwrap(), 1);
        assert_eq!(*question().ask(&store).await.unwrap(), 1);
        let mut changes = store.subscribe();
        store.apply_event(YachBroadcast::Project(ProjectBroadcast::ReceivedReviewChanged {
            project_id: "project".into(),
            change_id: uuid::Uuid::nil(),
        }));
        assert!(matches!(changes.try_recv(), Ok(StoreChange::Project(id)) if id == "project"));
        assert_eq!(*question().ask(&store).await.unwrap(), 2);
        store.invalidate(Scope::Project, "project");
        assert_eq!(*question().ask(&store).await.unwrap(), 3);
    }

    #[tokio::test]
    async fn task_and_ticket_changes_stale_files() {
        let store = store();
        let ticket_id = TicketId("a".into());
        let key = key("a", FILES_DETAIL);
        store.state().queries.entry(key.clone()).or_default();
        store.apply_event(YachBroadcast::Task(TaskBroadcast::TasksChanged {
            ticket_id: ticket_id.clone(),
        }));
        assert!(store.state().queries[&key].stale);
        store.state().queries.get_mut(&key).unwrap().stale = false;
        let mut changes = store.subscribe();
        store.apply_event(YachBroadcast::Ticket(TicketBroadcast::TicketChanged { ticket_id }));
        while !matches!(changes.recv().await, Ok(StoreChange::Ticket { .. })) {}
        assert!(store.state().queries[&key].stale);
    }

    #[tokio::test]
    async fn reload_wakes_files_answers() {
        let store = store();
        let key = key("a", FILES_DETAIL);
        store.state().queries.entry(key.clone()).or_default();
        let mut changes = store.subscribe();
        store.reload();
        assert!(store.state().queries[&key].stale);
        while !matches!(changes.recv().await, Ok(StoreChange::TicketFiles { ticket_id }) if ticket_id.0 == "a") {}
    }

    #[tokio::test]
    async fn evidence_during_read_leaves_answer_stale() {
        let store = store();
        let reader = store.clone();
        let (started_tx, started_rx) = oneshot::channel();
        let (finish_tx, finish_rx) = oneshot::channel();
        let read = tokio::spawn(async move {
            reader
                .query(Scope::Ticket, "a", FILES_DETAIL, |_| async move {
                    started_tx.send(()).unwrap();
                    finish_rx.await.unwrap();
                    Ok::<_, ()>(TicketFilesAggregate {
                        files: vec![],
                        notes: vec![],
                    })
                })
                .await
                .unwrap();
        });
        started_rx.await.unwrap();
        store.apply_event(YachBroadcast::Project(ProjectBroadcast::TicketEvidenceChanged {
            ticket_id: "a".into(),
        }));
        finish_tx.send(()).unwrap();
        read.await.unwrap();
        assert!(store.state().queries[&key("a", FILES_DETAIL)].stale);
    }
}
