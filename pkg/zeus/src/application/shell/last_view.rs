//! Saving and reopening the view the shell was on, including the project or ticket it showed.

use std::sync::Arc;

use corv::DiscussSessionId;
use gpui::Context;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use aves::config::{SaveConfigSectionInput, dispatch_save_config_section};

use super::super::overlays::manager::HostEvent;
use super::services::DomainServices;
use super::view::YachUserInterface;
use super::workspace::Workspace;
use crate::commands::CommandContext;
use crate::dashboard::DashboardEvent;
use crate::settings::store::{LastView, ShellStateSettings};
use hades::app::YachBackend;
use hades::project::{GetProjectInput, ProjectError, dispatch_get_project};
use hades::ticket::{GetTicketInput, ProjectId, Ticket, TicketError, dispatch_get_ticket};

const SHELL_STATE_SECTION: &str = "shell_state";

/// Serializes shell-state persistence on the application's existing Tokio runtime.
#[derive(Clone)]
pub(crate) struct UserInterfaceStateWriter {
    sender: mpsc::UnboundedSender<ShellStateSettings>,
}

impl UserInterfaceStateWriter {
    pub(crate) fn new(app: Arc<YachBackend>, runtime: &Handle) -> Self {
        let (sender, mut writes) = mpsc::unbounded_channel::<ShellStateSettings>();
        runtime.spawn(async move {
            while let Some(settings) = writes.recv().await {
                save_shell_state(&app, settings).await;
            }
        });
        Self { sender }
    }

    pub(crate) fn save(&self, settings: ShellStateSettings) {
        let _ = self.sender.send(settings);
    }
}

pub(crate) trait UserInterfaceStatePersistence: Send + Sync {
    fn save(&self, settings: ShellStateSettings);
}

impl UserInterfaceStatePersistence for UserInterfaceStateWriter {
    fn save(&self, settings: ShellStateSettings) {
        UserInterfaceStateWriter::save(self, settings);
    }
}

async fn save_shell_state(app: &YachBackend, settings: ShellStateSettings) -> bool {
    let result = async {
        dispatch_save_config_section(
            &app.harness_connection().bus_requests,
            SaveConfigSectionInput {
                section: SHELL_STATE_SECTION.to_owned(),
                value: serde_json::to_value(settings)?,
            },
        )
        .await?;
        Ok::<(), aves::config::ConfigError>(())
    }
    .await;

    if let Err(error) = result {
        tracing::error!(%error, "Shell state was not saved");
        false
    } else {
        true
    }
}

/// Outcome of looking up the saved project or ticket at launch.
enum Found {
    Project(ProjectId),
    Ticket(Ticket),
    /// The record no longer exists; the saved view is reset to the Dashboard.
    Missing,
    /// The lookup failed for another reason; the Dashboard shows and the saved view is kept.
    Unavailable,
}

impl YachUserInterface {
    /// The view to remember for `workspace`; chat, project and ticket views name their open record.
    pub(crate) fn last_view_for(
        workspace: Workspace,
        context: &CommandContext,
        chat_session: Option<DiscussSessionId>,
    ) -> Option<LastView> {
        match (workspace, context) {
            (Workspace::Welcome, _) => None,
            (Workspace::Reports, _) => None,
            (Workspace::Chat, _) => Some(LastView::Chat(chat_session)),
            (Workspace::Terminal, _) => Some(LastView::Terminal),
            (Workspace::Workshop, _) => Some(LastView::Workshop),
            (Workspace::Project, CommandContext::Project(id)) => Some(LastView::Project(id.clone())),
            (Workspace::Ticket, CommandContext::Ticket { ticket_id, .. }) => Some(LastView::Ticket(ticket_id.clone())),
            _ => Some(LastView::Dashboard),
        }
    }

    pub(crate) fn save_last_view(&mut self, view: LastView) {
        if self.shell_state.last_view != view {
            self.shell_state.last_view = view;
            self.runtime_services
                .shell_state_writer
                .save(self.shell_state.clone());
        }
    }

    /// Keeps the saved chat view naming the conversation on screen as the user switches between them.
    pub(crate) fn save_chat_view(&mut self, cx: &Context<Self>) {
        if self.workspace != Workspace::Chat {
            return;
        }
        let session = self
            .chat
            .as_ref()
            .and_then(|chat| chat.read(cx).current_session());
        self.save_last_view(LastView::Chat(session));
    }

    /// Reopens the saved project or ticket once launch finishes, unless the user already moved on.
    pub(crate) fn restore_last_view(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.restore_view.take() else { return };
        if matches!(view, LastView::Terminal) {
            if self.workspace == Workspace::Dashboard {
                self.select_terminal(cx);
            }
            return;
        }
        if matches!(view, LastView::Workshop) {
            if self.workspace == Workspace::Dashboard {
                self.select_workshop(cx);
            }
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { find(&domains, view).await });
        cx.spawn(async move |shell, cx| {
            let found = task.await.unwrap_or(Found::Unavailable);
            let _ = shell.update(cx, |shell, cx| {
                if shell.workspace != Workspace::Dashboard {
                    return;
                }
                match found {
                    Found::Project(id) => shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenProject(id)),
                    Found::Ticket(ticket) => shell
                        .pending_host_events
                        .push(HostEvent::OpenTicket(ticket)),
                    Found::Missing => shell.save_last_view(LastView::Dashboard),
                    Found::Unavailable => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

async fn find(domains: &DomainServices, view: LastView) -> Found {
    match view {
        LastView::Project(id) => {
            let input = GetProjectInput {
                project_id: id.0.clone(),
            };
            match dispatch_get_project(&domains.requests, input).await {
                Ok(_) => Found::Project(id),
                Err(ProjectError::NotFound) => Found::Missing,
                Err(_) => Found::Unavailable,
            }
        }
        LastView::Ticket(ticket_id) => match dispatch_get_ticket(&domains.requests, GetTicketInput { ticket_id }).await
        {
            Ok(output) => Found::Ticket(output.ticket),
            Err(TicketError::NotFound) => Found::Missing,
            Err(_) => Found::Unavailable,
        },
        LastView::Dashboard | LastView::Chat(_) | LastView::Terminal | LastView::Workshop => Found::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::super::view::YachUserInterface;
    use super::super::workspace::Workspace;
    use crate::commands::CommandContext;
    use crate::settings::store::LastView;
    use hades::ticket::{ProjectId, TicketId};

    #[test]
    fn project_and_ticket_views_remember_their_record() {
        let project = ProjectId("project-1".to_owned());
        let ticket = TicketId("ticket-1".to_owned());
        let ticket_context = CommandContext::Ticket {
            ticket_id: ticket.clone(),
            project_id: project.clone(),
            gate_controls: None,
        };

        assert_eq!(
            YachUserInterface::last_view_for(Workspace::Project, &CommandContext::Project(project.clone()), None),
            Some(LastView::Project(project))
        );
        assert_eq!(
            YachUserInterface::last_view_for(Workspace::Ticket, &ticket_context, None),
            Some(LastView::Ticket(ticket))
        );
    }

    #[test]
    fn welcome_is_never_remembered_chat_names_its_conversation_and_dashboard_saves_alone() {
        let session = corv::DiscussSessionId::new();
        assert_eq!(
            YachUserInterface::last_view_for(Workspace::Welcome, &CommandContext::None, Some(session)),
            None
        );
        assert_eq!(
            YachUserInterface::last_view_for(Workspace::Chat, &CommandContext::None, Some(session)),
            Some(LastView::Chat(Some(session)))
        );
        assert_eq!(
            YachUserInterface::last_view_for(Workspace::Dashboard, &CommandContext::None, Some(session)),
            Some(LastView::Dashboard)
        );
        assert_eq!(
            YachUserInterface::last_view_for(Workspace::Terminal, &CommandContext::None, None),
            Some(LastView::Terminal)
        );
    }
}
