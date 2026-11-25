//! Finished work gathered from the owning domains.

use async_trait::async_trait;
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use serde::{Deserialize, Serialize};

use crate::project::{
    ListExecutionRecordsInput, ListProjectTasksInput, ListProjectsInput, ProjectExecutionRecord, ProjectTaskView,
    dispatch_list_execution_records, dispatch_list_project_routines, dispatch_list_projects,
};
use crate::ticket::{
    GetTicketDetailInput, ListTicketViewsInput, TicketDetail, TicketId, TicketReadView, TicketState,
    dispatch_get_ticket_detail, dispatch_list_ticket_views,
};

use super::types::WorkshopError;

/// Finished tickets and task executions for one registered project.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FinishedProjectWork {
    pub project_id: String,
    pub tickets: Vec<TicketDetail>,
    pub task_jobs: Vec<ProjectExecutionRecord>,
    #[schemars(with = "Vec<String>")]
    pub unavailable_peers: Vec<MachineIssuerId>,
    pub truncated: bool,
}

pub(super) struct Machines {
    pub(super) local: MachineIssuerId,
    pub(super) peers: Vec<String>,
}

pub(super) struct ExecutionRecords {
    pub(super) records: Vec<ProjectExecutionRecord>,
    pub(super) unavailable_peers: Vec<MachineIssuerId>,
    pub(super) truncated: bool,
}

#[async_trait]
pub(super) trait FinishedWorkSource: Send + Sync {
    async fn projects(&self) -> Result<Vec<String>, WorkshopError>;
    async fn machines(&self) -> Result<Machines, WorkshopError>;
    async fn tickets(&self, project_id: &str) -> Result<Vec<TicketReadView>, WorkshopError>;
    async fn ticket_detail(&self, ticket_id: TicketId) -> Result<TicketDetail, WorkshopError>;
    async fn tasks(&self, project_id: &str) -> Result<Vec<ProjectTaskView>, WorkshopError>;
    async fn executions(&self, project_id: &str) -> Result<ExecutionRecords, WorkshopError>;
}

pub(super) struct BusFinishedWorkSource<'a>(pub(super) &'a BusRpcContext);

#[async_trait]
impl FinishedWorkSource for BusFinishedWorkSource<'_> {
    async fn projects(&self) -> Result<Vec<String>, WorkshopError> {
        Ok(dispatch_list_projects(self.0, ListProjectsInput {})
            .await?
            .projects
            .into_iter()
            .map(|p| p.id)
            .collect())
    }

    async fn machines(&self) -> Result<Machines, WorkshopError> {
        let status = dispatch_read_machine_status(self.0, ReadMachineStatusInput {})
            .await?
            .status;
        Ok(Machines {
            local: status.transport_identity,
            peers: status.peers.admitted_remote_machines,
        })
    }

    async fn tickets(&self, project_id: &str) -> Result<Vec<TicketReadView>, WorkshopError> {
        Ok(dispatch_list_ticket_views(
            self.0,
            ListTicketViewsInput {
                project_id: Some(project_id.to_owned()),
            },
        )
        .await?
        .tickets)
    }

    async fn ticket_detail(&self, ticket_id: TicketId) -> Result<TicketDetail, WorkshopError> {
        Ok(dispatch_get_ticket_detail(self.0, GetTicketDetailInput { ticket_id })
            .await?
            .detail)
    }

    async fn tasks(&self, project_id: &str) -> Result<Vec<ProjectTaskView>, WorkshopError> {
        Ok(dispatch_list_project_routines(
            self.0,
            ListProjectTasksInput {
                project_id: project_id.to_owned(),
            },
        )
        .await?
        .tasks)
    }

    async fn executions(&self, project_id: &str) -> Result<ExecutionRecords, WorkshopError> {
        let result = dispatch_list_execution_records(
            self.0,
            ListExecutionRecordsInput {
                project_id: project_id.to_owned(),
            },
        )
        .await?;
        Ok(ExecutionRecords {
            records: result.records,
            unavailable_peers: result.unavailable_peers,
            truncated: result.truncated,
        })
    }
}

/// This build accepts local writers and machines admitted under the user's root, not locality
/// alone. Project sharing with teammates (PRD 1018) is unbuilt, so teammate records cannot yet
/// enter local storage; once representable they must also be rejected by user/root provenance.
pub(super) fn is_own_record(registered: bool, executor: Option<&MachineIssuerId>, machines: &Machines) -> bool {
    registered
        && executor.is_none_or(|machine| machine == &machines.local || machines.peers.contains(&machine.to_string()))
}

pub(super) async fn list_finished_work(
    source: &dyn FinishedWorkSource,
    filter: Option<&str>,
) -> Result<Vec<FinishedProjectWork>, WorkshopError> {
    let projects = source.projects().await?;
    let machines = source.machines().await?;
    let mut result = Vec::new();
    for project_id in projects
        .into_iter()
        .filter(|id| filter.is_none_or(|filter| filter == id))
    {
        let mut tickets = Vec::new();
        for view in source.tickets(&project_id).await? {
            if view.ticket.project_id.0 != project_id
                || !matches!(view.ticket.state, TicketState::Closed { .. })
                || !is_own_record(true, None, &machines)
            {
                continue;
            }
            let detail = source.ticket_detail(view.ticket.id).await?;
            if detail.view.ticket.project_id.0 == project_id
                && matches!(detail.view.ticket.state, TicketState::Closed { .. })
            {
                tickets.push(detail);
            }
        }
        let tasks = source.tasks(&project_id).await?;
        let executions = source.executions(&project_id).await?;
        let task_jobs = executions
            .records
            .into_iter()
            .filter(|record| {
                record.complete
                    && record.ticket_id.is_none()
                    && tasks.iter().any(|task| task.flow_id == record.flow_id)
                    && is_own_record(true, record.executor.as_ref(), &machines)
            })
            .collect();
        result.push(FinishedProjectWork {
            project_id,
            tickets,
            task_jobs,
            unavailable_peers: executions.unavailable_peers,
            truncated: executions.truncated,
        });
    }
    Ok(result)
}
