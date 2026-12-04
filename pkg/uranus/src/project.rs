//! The Project screen: its tickets by who must act, its folder, next routine and conversations.

use std::collections::HashMap;
use std::rc::Rc;

use hades::project::{ProjectDirtyCount, SonyaScope};
use hades::ticket::CurrentFactKind;
use hermes::{ChatMark, Store, StoredTicket};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::common::{Eligibility, HostReason, HostStatus, avatar_image, chat_mark, eligibility_reason, load_status};
use crate::shell::{Interaction, SCREENS, host_call, live, reshow, ticket_operations};
use crate::{MobileApp, store};

/// The project's own conversations that still exist on the host.
fn chats(store: &Store, project_id: &str) -> Vec<corv::DiscussSessionInfo> {
    let (Some(scopes), Some(sessions)) = (store::scopes().held(store), store::sessions().held(store)) else {
        return Vec::new();
    };
    scopes
        .sessions
        .iter()
        .filter(|scope| matches!(&scope.scope, SonyaScope::Project { project_id: id } if id.0 == project_id))
        .filter_map(|scope| {
            sessions
                .sessions
                .iter()
                .find(|session| session.discuss_session_id == scope.session_id)
                .cloned()
        })
        .collect()
}

fn section(status: &HostStatus) -> crate::ProjectSectionState {
    crate::ProjectSectionState {
        status: load_status(status),
        ..Default::default()
    }
}

fn row(title: &str, detail: &str, opens: bool) -> crate::MobileRow {
    crate::MobileRow {
        title: title.into(),
        detail: detail.into(),
        opens,
        ..Default::default()
    }
}

/// The Project screen's open project, how creating a ticket in a project last went, and
/// its retained row models.
#[derive(Default)]
pub(crate) struct Project {
    pub(crate) open: Option<String>,
    pub(crate) created: (String, HostStatus),
    needs: Rc<VecModel<crate::ProjectTicketRow>>,
    flight: Rc<VecModel<crate::ProjectTicketRow>>,
    folder: Rc<VecModel<crate::MobileRow>>,
    routine: Rc<VecModel<crate::MobileRow>>,
    chats: Rc<VecModel<crate::ProjectChatRow>>,
}

impl Project {
    pub(crate) fn model(
        &self,
        app: &MobileApp,
        project_id: &str,
        store: Option<&Store>,
        marks: &HashMap<String, ChatMark>,
        connected: bool,
    ) -> crate::ProjectViewModel {
        let project = store
            .and_then(Store::projects)
            .and_then(Result::ok)
            .and_then(|projects| {
                projects
                    .into_iter()
                    .find(|project| project.id == project_id)
            });
        let listed = store.and_then(|store| store.project_tickets(project_id));
        let tickets_state = section(&match &listed {
            None => HostStatus::Loading,
            Some(Err(())) => HostStatus::ErrorWithRetry(HostReason::HostError),
            Some(Ok(_)) => HostStatus::Populated,
        });
        let (needs, flight): (Vec<_>, Vec<_>) = listed
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|ticket| live(&ticket.view))
            .partition(|ticket| matches!(ticket.view.current_fact.kind, CurrentFactKind::DecisionDue));
        let ticket = |stored: StoredTicket| {
            let ticket = &stored.view.ticket;
            let stage = ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == ticket.current_stage)
                .map(|entry| entry.definition.step_name(entry.stage_number))
                .unwrap_or_default();
            crate::ProjectTicketRow {
                row: row(&ticket.title, &stage, true),
                id: ticket.id.0.clone().into(),
            }
        };
        self.needs
            .set_vec(needs.into_iter().map(ticket).collect::<Vec<_>>());
        self.flight
            .set_vec(flight.into_iter().map(ticket).collect::<Vec<_>>());

        let context = store.and_then(|store| store.canvas_context(project_id));
        let path = project
            .as_ref()
            .and_then(|project| project.local_binding.as_ref()?.root.as_ref())
            .map(|root| root.display().to_string())
            .unwrap_or_default();
        let branch = match &context {
            Some(Ok(context)) => context.history.checked_out.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let folder_state = section(&match &context {
            None => HostStatus::Loading,
            Some(Ok(context)) if !matches!(context.dirty_count, ProjectDirtyCount::Unavailable) => {
                HostStatus::Populated
            }
            Some(_) => HostStatus::ErrorWithRetry(HostReason::HostError),
        });
        self.folder.set_vec(match &context {
            Some(Ok(_)) if !path.is_empty() => vec![row(&path, "", false)],
            _ => Vec::new(),
        });

        let facts = store.and_then(|store| store.facts(project_id));
        let routines = match &facts {
            Some(Ok(facts)) => facts.routines.as_deref(),
            _ => None,
        };
        let routine_state = section(&match (&facts, routines) {
            (None, _) => HostStatus::Loading,
            (Some(_), Some(_)) => HostStatus::Populated,
            (Some(_), None) => HostStatus::ErrorWithRetry(HostReason::HostError),
        });
        self.routine.set_vec(
            routines
                .and_then(<[_]>::first)
                .map(|task| row(&task.name, "", false))
                .into_iter()
                .collect::<Vec<_>>(),
        );
        self.chats.set_vec(
            store
                .map(|store| chats(store, project_id))
                .unwrap_or_default()
                .iter()
                .map(|session| {
                    let id = session.discuss_session_id.to_string();
                    let fallback = if session.active_turn {
                        ChatMark::Working
                    } else {
                        ChatMark::Unknown
                    };
                    let (mark, reason, subagent_count) = chat_mark(marks.get(&id).unwrap_or(&fallback));
                    crate::ProjectChatRow {
                        session_id: id.into(),
                        name: session.session_name.clone().into(),
                        mark,
                        subagent_count,
                        reason,
                    }
                })
                .collect::<Vec<_>>(),
        );
        let populated = section(&HostStatus::Populated);
        let manage = section(&match store {
            Some(store) if store::scopes().held(store).is_some() && store::sessions().held(store).is_some() => {
                HostStatus::Populated
            }
            Some(store) if store::scopes().failed(store) || store::sessions().failed(store) => {
                HostStatus::ErrorWithRetry(HostReason::HostError)
            }
            _ => HostStatus::Loading,
        });
        let logo = store
            .and_then(|store| store.project_logo(project_id))
            .and_then(Result::ok)
            .and_then(|png| avatar_image(&png));
        let created = match &self.created {
            (id, status) if id == project_id => *status,
            _ => HostStatus::Idle,
        };
        let name = project.map(|project| project.name).unwrap_or_default();
        crate::ProjectViewModel {
            logo_initial: project_initial(&name).into(),
            name: name.into(),
            logo: logo.unwrap_or_default(),
            new_ticket_enabled: connected,
            new_ticket_reason: eligibility_reason(app, &Eligibility::Eligible, connected),
            status: populated.clone(),
            needs_you: tickets_state.clone(),
            needs_you_rows: ModelRc::from(self.needs.clone()),
            in_flight: tickets_state,
            in_flight_rows: ModelRc::from(self.flight.clone()),
            folder: folder_state,
            path: path.into(),
            branch: branch.into(),
            folder_rows: ModelRc::from(self.folder.clone()),
            routine: routine_state,
            routine_rows: ModelRc::from(self.routine.clone()),
            manage,
            chats: ModelRc::from(self.chats.clone()),
            create_status: load_status(&created),
            ..Default::default()
        }
    }
}

pub(crate) fn project_initial(name: &str) -> String {
    name.trim_start()
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect()
}

impl Interaction {
    pub(crate) fn bind_project(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_new_ticket(move |title, instruction| this.new_ticket(&weak, title.to_string(), instruction.to_string()));
    }

    /// Creates a Just do it ticket in the open project and shows how that went.
    fn new_ticket(&self, app: &Weak<MobileApp>, title: String, instruction: String) {
        fn created(app: &MobileApp, project: String, status: HostStatus) {
            SCREENS.with(|screens| screens.borrow_mut().project.created = (project, status));
            reshow(app);
        }
        let (Some(app), Some(client)) = (app.upgrade(), self.client()) else {
            return;
        };
        let project = app.get_current_project_id().to_string();
        created(&app, project.clone(), HostStatus::Loading);
        let weak = app.as_weak();
        self.runtime.spawn(async move {
            let input = hades::ticket::CreateJustDoItInput {
                chat: None,
                project_id: project.clone(),
                title,
                creation_key: None,
                work_instruction: (!instruction.is_empty()).then_some(instruction),
            };
            let status = host_call(&client, ticket_operations(), "createJustDoIt", input).await;
            let _ = weak.upgrade_in_event_loop(move |app| created(&app, project, status));
        });
    }
}
