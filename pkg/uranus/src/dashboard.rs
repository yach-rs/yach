//! The Dashboard: the host's own repositories, each with its live tickets in the saved order.

use std::collections::HashMap;
use std::rc::Rc;

use hades::project::{Project, ProjectMachineKind};
use hermes::{ChatMark, ConnectionPhase, Snapshot, Store, StoredTicket, merge_ticket_order};
use slint::{ModelRc, VecModel};

use crate::common::{Nested, avatar_image, cached, chat_mark, stage_line};
use crate::shell::live;
use crate::{LoadStatus, MobileApp};

/// Each listed repository with its live tickets; `None` until the store's first reads
/// finish, `Err` when they failed.
type TicketGroups = Vec<(Project, Vec<StoredTicket>)>;

fn groups(store: &Store) -> Option<Result<TicketGroups, ()>> {
    let (Ok(projects), Ok(tickets)) = (store.projects()?, store.tickets()?) else {
        return Some(Err(()));
    };
    let groups = projects
        .into_iter()
        .filter(|project| !project.archived && matches!(project.machine_kind, ProjectMachineKind::UserRepository))
        .map(|project| {
            let mut rows = tickets
                .iter()
                .filter(|ticket| live(&ticket.view) && ticket.view.ticket.project_id.0 == project.id)
                .cloned()
                .collect::<Vec<_>>();
            if let Some(Ok(saved)) = store.ticket_order(&project.id) {
                let listed = rows
                    .iter()
                    .map(|row| row.view.ticket.id.clone())
                    .collect::<Vec<_>>();
                let order = merge_ticket_order(&saved, &listed);
                rows.sort_by_key(|row| order.iter().position(|id| id == &row.view.ticket.id));
            }
            (project, rows)
        })
        .collect();
    Some(Ok(groups))
}

/// The Dashboard's retained row models.
#[derive(Default)]
pub(crate) struct Dashboard {
    groups: Rc<VecModel<crate::DashboardGroup>>,
    stages: Nested<crate::StageItem>,
    tickets: Nested<crate::DashboardTicket>,
}

impl Dashboard {
    pub(crate) fn show(
        &self,
        app: &MobileApp,
        snapshot: &Snapshot,
        store: Option<&Store>,
        marks: &HashMap<String, ChatMark>,
    ) {
        let loaded = store.and_then(groups);
        app.set_dashboard_can_refresh(snapshot.selected_host.is_some());
        app.set_dashboard_refreshing(
            snapshot.selected_host.is_some()
                && matches!(
                    snapshot.connection,
                    ConnectionPhase::CheckingBus | ConnectionPhase::WaitingForPipe | ConnectionPhase::WaitingForHost
                ),
        );
        app.set_dashboard_refresh_failed(matches!(
            snapshot.connection,
            ConnectionPhase::Failed | ConnectionPhase::TransportUnavailable
        ));
        app.set_dashboard_status(match &loaded {
            None if snapshot.selected_host.is_none() => LoadStatus::Idle,
            None => LoadStatus::Loading,
            Some(Err(())) => LoadStatus::ErrorWithRetry,
            Some(Ok(_)) => LoadStatus::Populated,
        });
        let rows = loaded
            .and_then(Result::ok)
            .unwrap_or_default()
            .iter()
            .map(|(project, tickets)| {
                let logo = store
                    .and_then(|store| store.project_logo(&project.id))
                    .and_then(Result::ok)
                    .and_then(|png| avatar_image(&png));
                crate::DashboardGroup {
                    id: project.id.clone().into(),
                    name: project.name.clone().into(),
                    logo: logo.unwrap_or_default(),
                    logo_initial: crate::project::project_initial(&project.name).into(),
                    status: LoadStatus::Populated,
                    tickets: cached(
                        &self.tickets,
                        &project.id,
                        tickets
                            .iter()
                            .map(|ticket| self.ticket(marks, ticket))
                            .collect(),
                    ),
                }
            })
            .collect::<Vec<_>>();
        self.groups.set_vec(rows);
        app.set_dashboard_groups(ModelRc::from(self.groups.clone()));
        let avatar = store
            .and_then(Store::avatar)
            .and_then(Result::ok)
            .and_then(|avatar| avatar_image(&avatar));
        app.set_dashboard_avatar(avatar.unwrap_or_default());
    }

    fn ticket(&self, marks: &HashMap<String, ChatMark>, stored: &StoredTicket) -> crate::DashboardTicket {
        let ticket = &stored.view.ticket;
        let session = ticket.current_interactive_session();
        let fallback = match session {
            Some(_) => ChatMark::Unknown,
            None => ChatMark::NoChat,
        };
        let (chat_mark, chat_reason, subagent_count) = chat_mark(marks.get(&ticket.id.0).unwrap_or(&fallback));
        let mut stages = stage_line(&stored.view, ticket.current_stage);
        let current = stages.iter().position(|stage| stage.current);
        let stages_before = current.is_some_and(|index| index > 0);
        let stages_after = current.is_some_and(|index| index + 1 < stages.len());
        let stage = current.map(|index| stages.swap_remove(index));
        crate::DashboardTicket {
            id: ticket.id.0.clone().into(),
            title: ticket.title.clone().into(),
            has_chat: session.is_some(),
            session_id: session
                .map(|session| session.to_string())
                .unwrap_or_default()
                .into(),
            stages: cached(
                &self.stages,
                &["dashboard", &ticket.project_id.0, &ticket.id.0].join(":"),
                stage.into_iter().collect(),
            ),
            stages_before,
            stages_after,
            chat_mark,
            chat_reason,
            subagent_count,
        }
    }
}
