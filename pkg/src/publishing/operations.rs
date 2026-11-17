use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::flow::{
    BoundOutputs, FlowExecutionId, FlowId, LifecycleCorrelation, NodeExecutionId, NodeLifecycleDispatchError,
    NodeLifecycleResult,
};
use aves::runtime::ServiceReader;
use aves::utils::database::{DatabaseError, connect_database};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use turso::Row;
use uuid::Uuid;

use super::actor::{ActiveNode, Actor};
use super::flow_nodes::{NodeEvent, NodeStart};
use super::messages::PublishingResponse;
use super::providers::{ConfiguredPusher, PushContext, PushOutcome};
use super::types::{ItemCategory, ItemResult, OperationRecord, OperationResult, OperationStatus, PublishingError};
use crate::application_ui::labels::publishing as labels;
use crate::enclave::{EnclavePublishingCredentialsService, ListPublishingCredentialsInput};
use crate::project::{ProjectSudoService, ReadPublicationContextInput as ProjectContextInput};
use crate::ticket::{ProjectId, ReadPublicationContextInput as TicketContextInput, TicketId, TicketSudoService};
use crate::utils::database::open_local_db;

const SWEEP_OPERATIONS_SQL: &str = include_str!("queries/sweep_operations.sql");
const INSERT_OPERATION_SQL: &str = include_str!("queries/insert_operation.sql");
const ASSOCIATE_OPERATION_SQL: &str = include_str!("queries/associate_operation.sql");
const FINISH_OPERATION_SQL: &str = include_str!("queries/finish_operation.sql");
const LOAD_OPERATION_SQL: &str = include_str!("queries/load_operation.sql");
const LIST_OUTCOMES_SQL: &str = include_str!("queries/list_outcomes.sql");
const FIND_GRANT_SQL: &str = include_str!("queries/list_credential_grants.sql");

impl Actor {
    /// Marks interrupted operations uncertain before admitting new work.
    async fn initialize_operations(&mut self) -> Result<(), PublishingError> {
        if !self.initialized {
            let database = open_local_db(&self.config_dir).await?;
            connect_database(&database)
                .await?
                .execute(SWEEP_OPERATIONS_SQL, ())
                .await
                .map_err(DatabaseError::from)?;
            self.initialized = true;
        }
        Ok(())
    }

    pub(super) async fn start_node(
        &mut self,
        start: NodeStart,
        reply: oneshot::Sender<Result<NodeLifecycleResult, NodeLifecycleDispatchError>>,
    ) {
        let id = start.correlation.node_execution_id;
        if let Some(active) = self.active.get(&id) {
            let _ = reply.send(Ok(active_result(id, active)));
            return;
        }
        match self.insert_operation(&start).await {
            Err(error) => {
                let _ = reply.send(Err(NodeLifecycleDispatchError::Owner(Box::new(error))));
                return;
            }
            Ok(Some(record)) => {
                let _ = reply.send(Ok(record_result(&record)));
                return;
            }
            Ok(None) => {}
        }
        let (cancel, receiver) = watch::channel(false);
        self.active.insert(
            id,
            ActiveNode {
                cancel,
                cancelled: false,
                done: None,
            },
        );
        let worker = Worker {
            config_dir: self.config_dir.clone(),
            ticket: self.ticket.clone(),
            project: self.project.clone(),
            credentials: self.credentials.clone(),
            sender: self.node_sender.clone(),
            start,
            cancel: receiver,
        };
        let _ = reply.send(Ok(NodeLifecycleResult::Running));
        tokio::spawn(worker.run());
    }

    pub(super) async fn tick_node(
        &mut self,
        correlation: LifecycleCorrelation,
        reply: oneshot::Sender<Result<NodeLifecycleResult, NodeLifecycleDispatchError>>,
    ) {
        let id = correlation.node_execution_id;
        let result = if let Some(active) = self.active.get(&id) {
            Ok(active_result(id, active))
        } else {
            self.load_operation(id)
                .await
                .map(|record| record.as_ref().map_or_else(uncertain_result, record_result))
                .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))
        };
        let _ = reply.send(result);
    }

    pub(super) async fn cancel_node(
        &mut self,
        correlation: LifecycleCorrelation,
        reply: oneshot::Sender<Result<NodeLifecycleResult, NodeLifecycleDispatchError>>,
    ) {
        if let Some(active) = self.active.get_mut(&correlation.node_execution_id) {
            active.cancelled = true;
            let _ = active.cancel.send(true);
        }
        let _ = reply.send(Ok(NodeLifecycleResult::Cancelled));
    }

    pub(super) async fn complete_node(&mut self, id: NodeExecutionId, mut outcome: PushOutcome) {
        let Some(active) = self.active.get(&id) else { return };
        if active.done.is_some() {
            return;
        }
        if active.cancelled {
            outcome.status = if outcome
                .result
                .items
                .iter()
                .any(|item| item.category == ItemCategory::Applied)
            {
                OperationStatus::Uncertain
            } else {
                OperationStatus::Cancelled
            };
        }
        if let Err(error) = self
            .finish_operation(id, outcome.status, &outcome.result)
            .await
        {
            tracing::error!(error = %error, "publishing outcome persistence failed");
            outcome.status = OperationStatus::Uncertain;
            if let Some(active) = self.active.get_mut(&id) {
                active.done = Some(outcome);
            }
            return;
        }
        let status = outcome.status;
        if let Some(active) = self.active.get_mut(&id) {
            active.done = Some(outcome);
        }
        match self.load_operation(id).await {
            Ok(Some(record)) => {
                let _ = self
                    .broadcasts
                    .send(PublishingResponse::OutcomeRecorded {
                        ticket_id: record.ticket_id,
                        operation_id: record.id,
                        status,
                    })
                    .await;
            }
            Ok(None) => tracing::error!("publishing outcome disappeared after persistence"),
            Err(error) => tracing::error!(error = %error, "publishing outcome could not be loaded"),
        }
    }

    async fn insert_operation(&mut self, start: &NodeStart) -> Result<Option<OperationRecord>, PublishingError> {
        self.initialize_operations().await?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let correlation = &start.correlation;
        let changed = connection
            .execute(
                INSERT_OPERATION_SQL,
                (
                    correlation.node_execution_id.to_string(),
                    correlation.flow_id.to_string(),
                    correlation.flow_node_id.to_string(),
                    correlation.flow_execution_id.to_string(),
                    start.job.provider(),
                    start.job.destination(),
                ),
            )
            .await?;
        if changed == 0 {
            return self
                .load_operation(correlation.node_execution_id)
                .await?
                .map(Some)
                .ok_or(PublishingError::OperationRecordMissing);
        }
        Ok(None)
    }

    async fn associate_operation(
        config_dir: &Path,
        id: NodeExecutionId,
        project_id: &ProjectId,
        ticket_id: &TicketId,
    ) -> Result<(), PublishingError> {
        let database = open_local_db(config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                ASSOCIATE_OPERATION_SQL,
                (project_id.0.as_str(), ticket_id.0.as_str(), id.to_string()),
            )
            .await?;
        Ok(())
    }

    async fn finish_operation(
        &mut self,
        id: NodeExecutionId,
        status: OperationStatus,
        result: &OperationResult,
    ) -> Result<(), PublishingError> {
        self.initialize_operations().await?;
        let result = serde_json::to_string(result)?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(FINISH_OPERATION_SQL, (status_to_str(status), result, id.to_string()))
            .await?;
        Ok(())
    }

    async fn load_operation(&mut self, id: NodeExecutionId) -> Result<Option<OperationRecord>, PublishingError> {
        self.initialize_operations().await?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LOAD_OPERATION_SQL, (id.to_string(),))
            .await?;
        rows.next()
            .await?
            .map(|row| read_operation(&row))
            .transpose()
    }

    pub(super) async fn list_outcomes(&mut self, ticket_id: TicketId) -> Result<Vec<OperationRecord>, PublishingError> {
        self.initialize_operations().await?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_OUTCOMES_SQL, (ticket_id.0.as_str(),))
            .await?;
        let mut operations = Vec::new();
        while let Some(row) = rows.next().await? {
            operations.push(read_operation(&row)?);
        }
        Ok(operations)
    }
}

fn lifecycle_result(id: NodeExecutionId, status: OperationStatus) -> NodeLifecycleResult {
    match status {
        OperationStatus::Succeeded => NodeLifecycleResult::Succeeded {
            outputs: BoundOutputs::new(BTreeMap::from([
                ("operation_id".to_owned(), json!(id.to_string())),
                ("status".to_owned(), json!(status_to_str(status))),
            ])),
            state: Value::Null,
        },
        OperationStatus::Running | OperationStatus::Uncertain => uncertain_result(),
        OperationStatus::Cancelled => NodeLifecycleResult::Failed {
            message: labels::OPERATION_CANCELLED.to_owned(),
            state: Value::Null,
        },
        OperationStatus::Failed => NodeLifecycleResult::Failed {
            message: labels::OPERATION_FAILED.to_owned(),
            state: Value::Null,
        },
    }
}

fn uncertain_result() -> NodeLifecycleResult {
    NodeLifecycleResult::Failed {
        message: labels::OPERATION_UNCERTAIN.to_owned(),
        state: Value::Null,
    }
}

fn active_result(id: NodeExecutionId, active: &ActiveNode) -> NodeLifecycleResult {
    match &active.done {
        Some(outcome) if active.cancelled && outcome.status == OperationStatus::Succeeded => {
            lifecycle_result(id, OperationStatus::Uncertain)
        }
        Some(outcome) => lifecycle_result(id, outcome.status),
        None => NodeLifecycleResult::Running,
    }
}

fn record_result(record: &OperationRecord) -> NodeLifecycleResult {
    lifecycle_result(NodeExecutionId(record.id), record.status)
}

struct Worker {
    config_dir: PathBuf,
    ticket: ServiceReader<dyn TicketSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
    credentials: ServiceReader<dyn EnclavePublishingCredentialsService>,
    sender: mpsc::Sender<NodeEvent>,
    start: NodeStart,
    cancel: watch::Receiver<bool>,
}

impl Worker {
    async fn run(self) {
        let id = self.start.correlation.node_execution_id;
        let outcome = match self.execute().await {
            Ok(outcome) => outcome,
            Err((category, message)) => failure(self.start.job.as_ref(), category, message),
        };
        let _ = self
            .sender
            .send(NodeEvent::Completed {
                node_execution_id: id,
                outcome,
            })
            .await;
    }

    async fn execute(&self) -> Result<PushOutcome, (ItemCategory, &'static str)> {
        let unavailable = (ItemCategory::Unavailable, labels::SERVICE_UNAVAILABLE);
        let denied = (ItemCategory::Denied, labels::PROVENANCE_DENIED);
        let ticket = self.ticket.get().ok_or(unavailable)?;
        let project = self.project.get().ok_or(unavailable)?;
        let credentials = self.credentials.get().ok_or(unavailable)?;
        let correlation = &self.start.correlation;
        let context = ticket
            .read_publication_context(TicketContextInput {
                flow_id: correlation.flow_id,
                execution_id: correlation.flow_execution_id,
            })
            .await
            .map_err(|_| denied)?
            .context;
        let project_context = project
            .read_publication_context(ProjectContextInput {
                flow_id: correlation.flow_id,
                execution_id: correlation.flow_execution_id,
                execution_root: self.start.execution_root.clone(),
                project_id: context.project_id.clone(),
            })
            .await
            .map_err(|_| denied)?
            .context;
        Actor::associate_operation(
            &self.config_dir,
            correlation.node_execution_id,
            &context.project_id,
            &context.ticket_id,
        )
        .await
        .map_err(|_| (ItemCategory::Denied, labels::STORAGE))?;
        if let Some((id, _)) = self.start.job.credential() {
            authorize_credential(&self.config_dir, credentials.as_ref(), id, &context.project_id).await?;
        }
        Ok(self
            .start
            .job
            .push(PushContext {
                repository_path: project_context.repository_path,
                credentials,
                cancel: self.cancel.clone(),
            })
            .await)
    }
}

async fn authorize_credential(
    config_dir: &Path,
    credentials: &dyn EnclavePublishingCredentialsService,
    credential_id: Uuid,
    project_id: &ProjectId,
) -> Result<(), (ItemCategory, &'static str)> {
    let database = open_local_db(config_dir)
        .await
        .map_err(|_| (ItemCategory::Denied, labels::STORAGE))?;
    let connection = connect_database(&database)
        .await
        .map_err(|_| (ItemCategory::Denied, labels::STORAGE))?;
    let mut rows = connection
        .query(
            FIND_GRANT_SQL,
            (Some(credential_id.to_string()), Some(project_id.0.as_str())),
        )
        .await
        .map_err(|_| (ItemCategory::Denied, labels::STORAGE))?;
    if rows
        .next()
        .await
        .map_err(|_| (ItemCategory::Denied, labels::STORAGE))?
        .is_none()
    {
        return Err((ItemCategory::Denied, labels::GRANT_MISSING));
    }
    let listed = credentials
        .list_publishing_credentials(ListPublishingCredentialsInput {})
        .await
        .map_err(|_| (ItemCategory::Denied, labels::CREDENTIAL_REFUSED))?;
    if !listed
        .credentials
        .iter()
        .any(|credential| credential.id == credential_id)
    {
        return Err((ItemCategory::Denied, labels::CREDENTIAL_MISSING));
    }
    Ok(())
}

fn failure(job: &dyn ConfiguredPusher, category: ItemCategory, message: &'static str) -> PushOutcome {
    PushOutcome {
        status: OperationStatus::Failed,
        result: OperationResult {
            items: vec![ItemResult {
                item: job.destination(),
                category,
                object_id: None,
                summary: Some(message.to_owned()),
            }],
        },
    }
}

fn status_to_str(status: OperationStatus) -> &'static str {
    match status {
        OperationStatus::Running => "running",
        OperationStatus::Succeeded => "succeeded",
        OperationStatus::Failed => "failed",
        OperationStatus::Cancelled => "cancelled",
        OperationStatus::Uncertain => "uncertain",
    }
}

fn status_from_str(status: &str) -> Result<OperationStatus, PublishingError> {
    match status {
        "running" => Ok(OperationStatus::Running),
        "succeeded" => Ok(OperationStatus::Succeeded),
        "failed" => Ok(OperationStatus::Failed),
        "cancelled" => Ok(OperationStatus::Cancelled),
        "uncertain" => Ok(OperationStatus::Uncertain),
        _ => Err(PublishingError::InvalidOperationStatus),
    }
}

fn read_operation(row: &Row) -> Result<OperationRecord, PublishingError> {
    let id: String = row.get(0)?;
    let flow_id: String = row.get(1)?;
    let flow_execution_id: String = row.get(3)?;
    let result: Option<String> = row.get(9)?;
    Ok(OperationRecord {
        id: Uuid::parse_str(&id)?,
        flow_id: FlowId(Uuid::parse_str(&flow_id)?),
        flow_node_id: row.get(2)?,
        flow_execution_id: FlowExecutionId(Uuid::parse_str(&flow_execution_id)?),
        project_id: row.get::<Option<String>>(4)?.map(ProjectId),
        ticket_id: row.get::<Option<String>>(5)?.map(TicketId),
        provider: row.get(6)?,
        destination: row.get(7)?,
        status: status_from_str(&row.get::<String>(8)?)?,
        result: result
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
        started_at: row.get(10)?,
        finished_at: row.get(11)?,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use aves::utils::database::connect_database;
    use uuid::Uuid;

    use crate::application_ui::labels::publishing as labels;
    use crate::enclave::{CredentialKind, CredentialMetadata, HttpsOrigin, publishing_credentials_test_service};
    use crate::publishing::types::ItemCategory;
    use crate::ticket::ProjectId;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    use super::authorize_credential;

    async fn setup(path: &Path) {
        apply_all_migrations(path).await.unwrap();
        let database = open_local_db(path).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('project', 'project', 0)",
                (),
            )
            .await
            .unwrap();
    }

    async fn grant(path: &Path, credential_id: Uuid) {
        let database = open_local_db(path).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO publishing_credential_projects (credential_id, project_id, granted_at) VALUES (?1, 'project', 0)", (credential_id.to_string(),)).await.unwrap();
    }

    #[tokio::test]
    async fn missing_grant_is_denied() {
        let directory = tempfile::tempdir().unwrap();
        setup(directory.path()).await;
        let result = authorize_credential(
            directory.path(),
            publishing_credentials_test_service(vec![]).as_ref(),
            Uuid::new_v4(),
            &ProjectId("project".into()),
        )
        .await;
        assert_eq!(result, Err((ItemCategory::Denied, labels::GRANT_MISSING)));
    }

    #[tokio::test]
    async fn granted_but_missing_credential_is_denied() {
        let directory = tempfile::tempdir().unwrap();
        setup(directory.path()).await;
        let id = Uuid::new_v4();
        grant(directory.path(), id).await;
        let result = authorize_credential(
            directory.path(),
            publishing_credentials_test_service(vec![]).as_ref(),
            id,
            &ProjectId("project".into()),
        )
        .await;
        assert_eq!(result, Err((ItemCategory::Denied, labels::CREDENTIAL_MISSING)));
    }

    #[tokio::test]
    async fn granted_and_present_credential_is_authorized() {
        let directory = tempfile::tempdir().unwrap();
        setup(directory.path()).await;
        let id = Uuid::new_v4();
        grant(directory.path(), id).await;
        let credential = CredentialMetadata {
            id,
            display_name: "credential".into(),
            kind: CredentialKind::Https,
            origin: HttpsOrigin::parse("https://example.com").unwrap(),
            created_at: 1,
            updated_at: 2,
        };
        let result = authorize_credential(
            directory.path(),
            publishing_credentials_test_service(vec![credential]).as_ref(),
            id,
            &ProjectId("project".into()),
        )
        .await;
        assert_eq!(result, Ok(()));
    }
}
