mod builtin;
mod editor;
mod import;
mod intake;
mod library;
mod markdown;
mod responses;

use aves::bus::BusRpcContext;
use gpui::{AppContext as _, Context, Div};
use serde_json::{Error as JsonError, Value};
use tokio::task::JoinError;

use crate::workshop::WorkshopPage;
use crate::workshop::permissions::AgentPermissions;
use hades::app::discuss_context_operation;
use hades::utils::error::YachError;

pub(in crate::workshop) use library::TeamState;

#[derive(Debug, thiserror::Error)]
enum TeamError {
    #[error("unknown Discuss operation: {0}")]
    UnknownOperation(&'static str),
    #[error(transparent)]
    Bus(#[from] YachError),
    #[error(transparent)]
    Decode(#[from] JsonError),
    #[error(transparent)]
    Task(#[from] JoinError),
}

async fn dispatch(context: BusRpcContext, name: &'static str, input: Value) -> Result<Value, TeamError> {
    let operation = discuss_context_operation(name).ok_or(TeamError::UnknownOperation(name))?;
    Ok((operation.dispatch)(context, input).await?)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TeamSegment {
    #[default]
    Teams,
    Agents,
    Skills,
    Responses,
}

pub(super) fn render(segment: TeamSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    library::render(segment, page, cx)
}

impl WorkshopPage {
    pub(in crate::workshop) fn sync_agent_permissions(&mut self, cx: &mut Context<Self>) {
        let (Some(agent), Some(domains), Some(Ok(data))) = (
            self.team.selected.as_ref(),
            self.data.domains.clone(),
            self.data.data.as_ref(),
        ) else {
            self.agent_permissions = None;
            return;
        };
        let projects: Vec<_> = data
            .projects
            .iter()
            .filter(|project| project.machine_kind == hades::project::ProjectMachineKind::UserRepository)
            .map(|project| (project.id.clone(), project.name.clone()))
            .collect();
        if self
            .agent_permissions
            .as_ref()
            .is_some_and(|view| view.read(cx).matches(&agent.id, &projects))
        {
            return;
        }
        let id = agent.id.clone();
        self.agent_permissions = Some(cx.new(|cx| AgentPermissions::new(domains, id, projects, cx)));
    }
}
