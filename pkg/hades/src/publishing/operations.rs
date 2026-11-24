use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::coordination::CoordinationSigningService;
use aves::flow::{
    BoundOutputs, FlowExecutionId, FlowId, LifecycleCorrelation, NodeExecutionId, NodeLifecycleDispatchError,
    NodeLifecycleResult,
};
use aves::machine::messages::{UnpinContentInput, dispatch_unpin_content};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use turso::{Database, Row};
use uuid::Uuid;

use super::actor::{ActiveNode, Actor};
use super::flow_nodes::{NodeEvent, NodeStart};
use super::messages::PublishingResponse;
use super::providers::{
    self, ConfiguredPusher, FrozenIntent, PublicationContext, PushContext, PushOutcome, QueryContext, ReconcileInput,
};
use super::types::{
    ItemCategory, ItemResult, ItemSummary, OperationRecord, OperationResult, OperationStatus, PublishingError,
    SharedIntentPhase,
};
use crate::enclave::{EnclavePublishingCredentialsService, ListPublishingCredentialsInput};
use crate::project::{ProjectSudoService, ReadPublicationContextInput as ProjectContextInput};
use crate::ticket::{
    ProjectId, PublicationPin, ReadPublicationContextInput as TicketContextInput, TicketId, TicketSudoService,
};
use crate::utils::database::open_local_db;
use aves::coordination::{CoordinationEventId, DomainId, MachineId, ScopedPublicationKey};

const LIST_INTERRUPTED_OPERATIONS_SQL: &str = include_str!("queries/list_interrupted_operations.sql");
const INSERT_OPERATION_SQL: &str = include_str!("queries/insert_operation.sql");
const ASSOCIATE_OPERATION_SQL: &str = include_str!("queries/associate_operation.sql");
const FINISH_OPERATION_SQL: &str = include_str!("queries/finish_operation.sql");
const CANCEL_OPERATION_SQL: &str = include_str!("queries/cancel_operation.sql");
const LOAD_OPERATION_SQL: &str = include_str!("queries/load_operation.sql");
const LIST_OUTCOMES_SQL: &str = include_str!("queries/list_outcomes.sql");
const FIND_GRANT_SQL: &str = include_str!("queries/list_credential_grants.sql");
const RECORD_WORKSHOP_PIN_SQL: &str = include_str!("queries/record_workshop_pin.sql");
const INSERT_SHARED_INTENT_SQL: &str = include_str!("queries/insert_shared_intent.sql");
const LOAD_SHARED_INTENT_SQL: &str = include_str!("queries/load_shared_intent.sql");
const ADVANCE_SHARED_INTENT_SQL: &str = include_str!("queries/advance_shared_intent.sql");
const SET_SHARED_EVENT_SQL: &str = include_str!("queries/set_shared_event.sql");
const INSERT_SHARED_PIN_SQL: &str = include_str!("queries/insert_shared_pin.sql");
const LIST_SHARED_PINS_SQL: &str = include_str!("queries/list_shared_pins.sql");
const DELETE_SHARED_PIN_SQL: &str = include_str!("queries/delete_shared_pins.sql");
const INSERT_SHARED_WRAP_SQL: &str = include_str!("queries/insert_shared_wrap.sql");
const LOAD_SHARED_WRAP_SQL: &str = include_str!("queries/load_shared_wrap.sql");
const LIST_COMMITTED_SHARED_INTENTS_SQL: &str = include_str!("queries/list_committed_shared_intents.sql");
const LIST_RECOVERABLE_SHARED_INTENTS_SQL: &str = include_str!("queries/list_recoverable_shared_intents.sql");
const RECONCILE_OPERATION_SQL: &str = include_str!("queries/reconcile_operation.sql");

#[derive(Clone)]
pub(super) struct IntentStore {
    operation_id: NodeExecutionId,
    database: Database,
}

pub(super) struct SharedWrapKey {
    pub(super) publication: ScopedPublicationKey,
    pub(super) record_root: String,
    pub(super) target: MachineId,
    pub(super) certificate_revision: i64,
}

pub(super) struct SharedWrap {
    pub(super) envelope_reference: Vec<u8>,
    pub(super) envelope_digest: Vec<u8>,
    pub(super) envelope_bytes: Vec<u8>,
}

pub(super) struct SharedIntent {
    pub(super) key: ScopedPublicationKey,
    pub(super) frozen: Vec<u8>,
    pub(super) phase: SharedIntentPhase,
    pub(super) revision: i64,
    pub(super) event_id: Option<CoordinationEventId>,
    pub(super) signed_bytes: Option<Vec<u8>>,
}

pub(super) struct CommittedSharedIntent {
    pub(super) provider: String,
    pub(super) intent: SharedIntent,
}

impl IntentStore {
    pub(super) async fn new(operation_id: NodeExecutionId, config_dir: &Path) -> Result<Self, PublishingError> {
        Ok(Self {
            operation_id,
            database: open_local_db(config_dir).await?,
        })
    }

    pub(super) async fn list_committed(
        config_dir: &Path,
        domain: Option<DomainId>,
    ) -> Result<Vec<CommittedSharedIntent>, PublishingError> {
        Self::list_shared(config_dir, domain, LIST_COMMITTED_SHARED_INTENTS_SQL).await
    }

    pub(super) async fn list_recoverable(
        config_dir: &Path,
        domain: Option<DomainId>,
    ) -> Result<Vec<CommittedSharedIntent>, PublishingError> {
        Self::list_shared(config_dir, domain, LIST_RECOVERABLE_SHARED_INTENTS_SQL).await
    }

    async fn list_shared(
        config_dir: &Path,
        domain: Option<DomainId>,
        query: &str,
    ) -> Result<Vec<CommittedSharedIntent>, PublishingError> {
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let domain = domain
            .map(|domain| serde_json::to_string(&domain))
            .transpose()?;
        let mut rows = connection.query(query, (domain,)).await?;
        let mut intents = Vec::new();
        while let Some(row) = rows.next().await? {
            let operation_id: String = row.get(0)?;
            let key = ScopedPublicationKey {
                domain: serde_json::from_str(&row.get::<String>(2)?)?,
                origin_owner_user: serde_json::from_str(&row.get::<String>(3)?)?,
                source_project_id: *Uuid::parse_str(&row.get::<String>(4)?)?.as_bytes(),
                source_ticket_id: *Uuid::parse_str(&row.get::<String>(5)?)?.as_bytes(),
                operation_id: *Uuid::parse_str(&operation_id)?.as_bytes(),
            };
            intents.push(CommittedSharedIntent {
                provider: row.get(1)?,
                intent: SharedIntent {
                    key,
                    frozen: row.get(6)?,
                    phase: SharedIntentPhase::parse(&row.get::<String>(7)?)?,
                    revision: row.get(8)?,
                    event_id: row
                        .get::<Option<String>>(9)?
                        .map(|value| serde_json::from_str(&value))
                        .transpose()?,
                    signed_bytes: row.get(10)?,
                },
            });
        }
        Ok(intents)
    }

    pub(super) async fn persist_intent(
        &self,
        key: ScopedPublicationKey,
        frozen: Vec<u8>,
        digest: &[u8],
    ) -> Result<SharedIntent, PublishingError> {
        if digest.len() != 32 {
            return Err(PublishingError::SharedIntentConflict);
        }
        // Persist the digest beside opaque bytes so retries conflict on either input.
        let mut stored = Vec::with_capacity(digest.len() + frozen.len());
        stored.extend_from_slice(digest);
        stored.extend_from_slice(&frozen);
        self.insert_shared_intent(key, stored).await
    }

    pub(super) async fn read_intent(&self) -> Result<Option<SharedIntent>, PublishingError> {
        self.load_shared_intent(&self.operation_id.to_string())
            .await
    }

    pub(super) async fn transition(
        &self,
        from: SharedIntentPhase,
        to: SharedIntentPhase,
    ) -> Result<(), PublishingError> {
        let id = self.operation_id.to_string();
        let intent = self
            .load_shared_intent(&id)
            .await?
            .ok_or(PublishingError::SharedIntentConflict)?;
        self.advance_shared_intent(&id, intent.revision, from, to)
            .await
    }

    pub(super) async fn record_submission(
        &self,
        event_id: CoordinationEventId,
        signed_bytes: Vec<u8>,
    ) -> Result<(), PublishingError> {
        let id = self.operation_id.to_string();
        let intent = self
            .load_shared_intent(&id)
            .await?
            .ok_or(PublishingError::SharedIntentConflict)?;
        self.set_shared_event(&id, intent.revision, event_id, signed_bytes)
            .await
    }

    pub(super) async fn record_pin(&self, pin_name: &str, record_root: &str) -> Result<(), PublishingError> {
        self.record_shared_pin(&self.operation_id.to_string(), pin_name, record_root)
            .await
    }

    pub(super) async fn upsert_wrap(
        &self,
        key: &SharedWrapKey,
        wrap: SharedWrap,
    ) -> Result<SharedWrap, PublishingError> {
        if key.publication.operation_id != *self.operation_id.0.as_bytes() {
            return Err(PublishingError::SharedIntentConflict);
        }
        self.stage_shared_wrap(key, wrap).await
    }

    pub(super) async fn read_wrap(&self, key: &SharedWrapKey) -> Result<Option<SharedWrap>, PublishingError> {
        if key.publication.operation_id != *self.operation_id.0.as_bytes() {
            return Err(PublishingError::SharedIntentConflict);
        }
        self.load_shared_wrap(key).await
    }

    async fn insert_shared_intent(
        &self,
        key: ScopedPublicationKey,
        frozen: Vec<u8>,
    ) -> Result<SharedIntent, PublishingError> {
        let operation_id = Uuid::from_bytes(key.operation_id).to_string();
        if operation_id != self.operation_id.to_string() {
            return Err(PublishingError::SharedIntentConflict);
        }
        let connection = connect_database(&self.database).await?;
        connection
            .execute(
                INSERT_SHARED_INTENT_SQL,
                (
                    operation_id.as_str(),
                    serde_json::to_string(&key.domain)?,
                    serde_json::to_string(&key.origin_owner_user)?,
                    Uuid::from_bytes(key.source_project_id).to_string(),
                    Uuid::from_bytes(key.source_ticket_id).to_string(),
                    frozen.clone(),
                ),
            )
            .await?;
        let stored = self
            .load_shared_intent(&operation_id)
            .await?
            .ok_or(PublishingError::SharedIntentConflict)?;
        if stored.key != key || stored.frozen != frozen {
            return Err(PublishingError::SharedIntentConflict);
        }
        Ok(stored)
    }

    async fn load_shared_intent(&self, operation_id: &str) -> Result<Option<SharedIntent>, PublishingError> {
        let connection = connect_database(&self.database).await?;
        let mut rows = connection
            .query(LOAD_SHARED_INTENT_SQL, (operation_id,))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        Ok(Some(SharedIntent {
            key: ScopedPublicationKey {
                domain: serde_json::from_str(&row.get::<String>(0)?)?,
                origin_owner_user: serde_json::from_str(&row.get::<String>(1)?)?,
                source_project_id: *Uuid::parse_str(&row.get::<String>(2)?)?.as_bytes(),
                source_ticket_id: *Uuid::parse_str(&row.get::<String>(3)?)?.as_bytes(),
                operation_id: *Uuid::parse_str(operation_id)?.as_bytes(),
            },
            frozen: row.get(4)?,
            phase: SharedIntentPhase::parse(&row.get::<String>(5)?)?,
            revision: row.get(6)?,
            event_id: row
                .get::<Option<String>>(7)?
                .map(|value| serde_json::from_str(&value))
                .transpose()?,
            signed_bytes: row.get(8)?,
        }))
    }

    async fn advance_shared_intent(
        &self,
        operation_id: &str,
        revision: i64,
        current: SharedIntentPhase,
        next: SharedIntentPhase,
    ) -> Result<(), PublishingError> {
        if !current.permits(next) {
            return Err(PublishingError::SharedIntentConflict);
        }
        let connection = connect_database(&self.database).await?;
        if connection
            .execute(
                ADVANCE_SHARED_INTENT_SQL,
                (next.as_str(), operation_id, revision, current.as_str()),
            )
            .await?
            != 1
        {
            return Err(PublishingError::SharedIntentConflict);
        }
        Ok(())
    }

    async fn set_shared_event(
        &self,
        operation_id: &str,
        revision: i64,
        event: CoordinationEventId,
        signed: Vec<u8>,
    ) -> Result<(), PublishingError> {
        let connection = connect_database(&self.database).await?;
        if connection
            .execute(
                SET_SHARED_EVENT_SQL,
                (serde_json::to_string(&event)?, signed, operation_id, revision),
            )
            .await?
            != 1
        {
            return Err(PublishingError::SharedIntentConflict);
        }
        Ok(())
    }

    async fn record_shared_pin(&self, operation_id: &str, pin: &str, root: &str) -> Result<(), PublishingError> {
        let connection = connect_database(&self.database).await?;
        if connection
            .execute(INSERT_SHARED_PIN_SQL, (pin, operation_id, root))
            .await?
            == 0
        {
            let mut rows = connection
                .query(LIST_SHARED_PINS_SQL, (operation_id,))
                .await?;
            while let Some(row) = rows.next().await? {
                if row.get::<String>(0)? == pin && row.get::<String>(1)? == root {
                    return Ok(());
                }
            }
            return Err(PublishingError::SharedIntentConflict);
        }
        Ok(())
    }

    async fn stage_shared_wrap(&self, key: &SharedWrapKey, wrap: SharedWrap) -> Result<SharedWrap, PublishingError> {
        let connection = connect_database(&self.database).await?;
        let domain = serde_json::to_string(&key.publication.domain)?;
        let owner = serde_json::to_string(&key.publication.origin_owner_user)?;
        let project = Uuid::from_bytes(key.publication.source_project_id).to_string();
        let ticket = Uuid::from_bytes(key.publication.source_ticket_id).to_string();
        let operation = Uuid::from_bytes(key.publication.operation_id).to_string();
        let target = serde_json::to_string(&key.target)?;
        connection
            .execute(
                INSERT_SHARED_WRAP_SQL,
                (
                    domain.as_str(),
                    owner.as_str(),
                    project.as_str(),
                    ticket.as_str(),
                    operation.as_str(),
                    key.record_root.as_str(),
                    target.as_str(),
                    key.certificate_revision,
                    wrap.envelope_reference,
                    wrap.envelope_digest,
                    wrap.envelope_bytes,
                ),
            )
            .await?;
        let mut rows = connection
            .query(
                LOAD_SHARED_WRAP_SQL,
                (
                    domain,
                    owner,
                    project,
                    ticket,
                    operation,
                    key.record_root.as_str(),
                    target,
                    key.certificate_revision,
                ),
            )
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(PublishingError::SharedIntentConflict)?;
        Ok(SharedWrap {
            envelope_reference: row.get(0)?,
            envelope_digest: row.get(1)?,
            envelope_bytes: row.get(2)?,
        })
    }

    async fn load_shared_wrap(&self, key: &SharedWrapKey) -> Result<Option<SharedWrap>, PublishingError> {
        let connection = connect_database(&self.database).await?;
        let mut rows = connection
            .query(
                LOAD_SHARED_WRAP_SQL,
                (
                    serde_json::to_string(&key.publication.domain)?,
                    serde_json::to_string(&key.publication.origin_owner_user)?,
                    Uuid::from_bytes(key.publication.source_project_id).to_string(),
                    Uuid::from_bytes(key.publication.source_ticket_id).to_string(),
                    Uuid::from_bytes(key.publication.operation_id).to_string(),
                    key.record_root.as_str(),
                    serde_json::to_string(&key.target)?,
                    key.certificate_revision,
                ),
            )
            .await?;
        rows.next()
            .await?
            .map(|row| {
                Ok(SharedWrap {
                    envelope_reference: row.get(0)?,
                    envelope_digest: row.get(1)?,
                    envelope_bytes: row.get(2)?,
                })
            })
            .transpose()
    }
}

impl Actor {
    #[cfg(test)]
    pub(super) async fn insert_shared_intent(
        &self,
        key: ScopedPublicationKey,
        frozen: Vec<u8>,
    ) -> Result<SharedIntent, PublishingError> {
        IntentStore::new(NodeExecutionId(Uuid::from_bytes(key.operation_id)), &self.config_dir)
            .await?
            .insert_shared_intent(key, frozen)
            .await
    }

    #[cfg(test)]
    pub(super) async fn set_shared_event(
        &self,
        operation_id: &str,
        revision: i64,
        event: CoordinationEventId,
        signed: Vec<u8>,
    ) -> Result<(), PublishingError> {
        IntentStore::new(NodeExecutionId(Uuid::parse_str(operation_id)?), &self.config_dir)
            .await?
            .set_shared_event(operation_id, revision, event, signed)
            .await
    }

    async fn release_shared_pins(&self, operation_id: &str) -> Result<(), PublishingError> {
        release_shared_pins(&self.config_dir, &self.bus, operation_id).await
    }

    pub(super) async fn load_shared_intent(&self, operation_id: &str) -> Result<Option<SharedIntent>, PublishingError> {
        IntentStore::new(NodeExecutionId(Uuid::parse_str(operation_id)?), &self.config_dir)
            .await?
            .load_shared_intent(operation_id)
            .await
    }

    pub(super) async fn advance_shared_intent(
        &self,
        operation_id: &str,
        revision: i64,
        current: SharedIntentPhase,
        next: SharedIntentPhase,
    ) -> Result<(), PublishingError> {
        IntentStore::new(NodeExecutionId(Uuid::parse_str(operation_id)?), &self.config_dir)
            .await?
            .advance_shared_intent(operation_id, revision, current, next)
            .await
    }

    pub(super) async fn load_shared_wrap(&self, key: &SharedWrapKey) -> Result<Option<SharedWrap>, PublishingError> {
        IntentStore::new(
            NodeExecutionId(Uuid::from_bytes(key.publication.operation_id)),
            &self.config_dir,
        )
        .await?
        .load_shared_wrap(key)
        .await
    }

    /// Marks interrupted operations uncertain before admitting new work.
    pub(super) async fn initialize_operations(&mut self) -> Result<(), PublishingError> {
        if !self.initialized {
            let database = open_local_db(&self.config_dir).await?;
            let connection = connect_database(&database).await?;
            let mut rows = connection
                .query(LIST_INTERRUPTED_OPERATIONS_SQL, ())
                .await?;
            let mut interrupted = Vec::new();
            while let Some(row) = rows.next().await? {
                let id: String = row.get(0)?;
                let provider: String = row.get(1)?;
                let project_id = row.get::<Option<String>>(2)?.map(ProjectId);
                interrupted.push((NodeExecutionId(Uuid::parse_str(&id)?), provider, project_id));
            }
            drop(rows);
            for (operation_id, identity, project_id) in interrupted {
                let shared = self.load_shared_intent(&operation_id.to_string()).await?;
                let status = if matches!(
                    shared.as_ref().map(|intent| intent.phase),
                    Some(
                        SharedIntentPhase::SubmissionStarted
                            | SharedIntentPhase::PendingUncertain
                            | SharedIntentPhase::Committed
                            | SharedIntentPhase::Rejected
                    )
                ) {
                    OperationStatus::Uncertain
                } else {
                    match providers::provider(&identity) {
                        Some(provider) => {
                            provider
                                .reconcile(ReconcileInput {
                                    intent: IntentStore::new(operation_id, &self.config_dir).await?,
                                    frozen_intent: shared
                                        .as_ref()
                                        .map(|intent| FrozenIntent(intent.frozen.clone())),
                                    chain_event_id: shared.as_ref().and_then(|intent| intent.event_id),
                                    query: QueryContext {
                                        project_id,
                                        bus: self.bus.clone(),
                                    },
                                })
                                .await
                        }
                        None => OperationStatus::Uncertain,
                    }
                };
                if matches!(self.load_shared_intent(&operation_id.to_string()).await?, Some(intent) if intent.phase == SharedIntentPhase::CancelledBeforeSubmission)
                {
                    self.release_shared_pins(&operation_id.to_string()).await?;
                }
                connection
                    .execute(
                        FINISH_OPERATION_SQL,
                        (status_to_str(status), Option::<String>::None, operation_id.to_string()),
                    )
                    .await?;
            }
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
            bus: self.bus.clone(),
            ticket: self.ticket.clone(),
            project: self.project.clone(),
            credentials: self.credentials.clone(),
            signing: self.signing.clone(),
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
        let id = correlation.node_execution_id;
        let database = match open_local_db(&self.config_dir).await {
            Ok(database) => database,
            Err(error) => {
                let _ = reply.send(Err(NodeLifecycleDispatchError::Owner(Box::new(PublishingError::from(
                    error,
                )))));
                return;
            }
        };
        let fenced = match connect_database(&database).await {
            Ok(connection) => connection
                .execute(CANCEL_OPERATION_SQL, (id.to_string(),))
                .await
                .map_err(PublishingError::from),
            Err(error) => Err(PublishingError::from(error)),
        };
        match fenced {
            Ok(1) => {}
            Ok(_) => {
                let result = self
                    .load_operation(id)
                    .await
                    .map(|record| record.as_ref().map_or_else(uncertain_result, record_result))
                    .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)));
                let _ = reply.send(result);
                return;
            }
            Err(error) => {
                let _ = reply.send(Err(NodeLifecycleDispatchError::Owner(Box::new(error))));
                return;
            }
        }
        let result = self.cancel_shared_intent(id).await;
        if let Some(active) = self.active.get_mut(&id) {
            active.cancelled = true;
            let _ = active.cancel.send(true);
        }
        let response = match result {
            Ok(Some(
                SharedIntentPhase::PendingUncertain | SharedIntentPhase::Committed | SharedIntentPhase::Rejected,
            )) => Ok(uncertain_result()),
            Ok(_) => Ok(NodeLifecycleResult::Cancelled),
            Err(error) => Err(NodeLifecycleDispatchError::Owner(Box::new(error))),
        };
        let _ = reply.send(response);
    }

    pub(super) async fn cancel_shared_intent(
        &self,
        id: NodeExecutionId,
    ) -> Result<Option<SharedIntentPhase>, PublishingError> {
        let id = id.to_string();
        loop {
            let Some(intent) = self.load_shared_intent(&id).await? else {
                return Ok(None);
            };
            let next = match intent.phase {
                SharedIntentPhase::Frozen | SharedIntentPhase::Persisted | SharedIntentPhase::WrapsStaged => {
                    SharedIntentPhase::CancelledBeforeSubmission
                }
                SharedIntentPhase::SubmissionStarted => SharedIntentPhase::PendingUncertain,
                phase => {
                    if matches!(
                        phase,
                        SharedIntentPhase::CancelledBeforeSubmission | SharedIntentPhase::Rejected
                    ) {
                        self.release_shared_pins(&id).await?;
                    }
                    return Ok(Some(phase));
                }
            };
            match self
                .advance_shared_intent(&id, intent.revision, intent.phase, next)
                .await
            {
                Ok(()) => {
                    if next == SharedIntentPhase::CancelledBeforeSubmission {
                        self.release_shared_pins(&id).await?;
                    }
                    return Ok(Some(next));
                }
                Err(PublishingError::SharedIntentConflict) => continue,
                Err(error) => return Err(error),
            }
        }
    }

    pub(super) async fn complete_node(&mut self, id: NodeExecutionId, mut outcome: PushOutcome) {
        let Some(active) = self.active.get(&id) else { return };
        if active.done.is_some() {
            return;
        }
        let mut release_failed = false;
        if matches!(self.load_shared_intent(&id.to_string()).await, Ok(Some(intent)) if intent.phase == SharedIntentPhase::Rejected)
            && let Err(error) = self.release_shared_pins(&id.to_string()).await
        {
            tracing::error!(%error, "rejected publication pin release failed");
            release_failed = true;
        }
        if active.cancelled {
            let shared_phase = self
                .load_shared_intent(&id.to_string())
                .await
                .map(|intent| intent.map(|intent| intent.phase));
            if matches!(&shared_phase, Ok(Some(SharedIntentPhase::Committed))) {
                outcome.status = OperationStatus::Succeeded;
            } else if matches!(
                &shared_phase,
                Ok(Some(
                    SharedIntentPhase::PendingUncertain | SharedIntentPhase::SubmissionStarted
                )) | Err(_)
            ) {
                outcome.status = OperationStatus::Uncertain;
            } else {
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
        }
        if release_failed {
            outcome.status = OperationStatus::Uncertain;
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
        self.active.remove(&id);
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

    pub(super) async fn load_operation(
        &mut self,
        id: NodeExecutionId,
    ) -> Result<Option<OperationRecord>, PublishingError> {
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

async fn release_shared_pins(
    config_dir: &Path,
    bus: &BusRpcContext,
    operation_id: &str,
) -> Result<(), PublishingError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LIST_SHARED_PINS_SQL, (operation_id,))
        .await?;
    let mut pins = Vec::new();
    while let Some(row) = rows.next().await? {
        pins.push(row.get::<String>(0)?);
    }
    drop(rows);
    for pin in pins {
        dispatch_unpin_content(bus, UnpinContentInput { tag: pin.clone() })
            .await
            .map_err(|_| PublishingError::ServiceUnavailable)?;
        connection
            .execute(DELETE_SHARED_PIN_SQL, (operation_id, pin))
            .await?;
    }
    Ok(())
}

/// Reconcile durable submissions without blocking the actor mailbox.
pub(super) async fn reconcile_shared(
    config_dir: &Path,
    bus: &BusRpcContext,
    broadcasts: &mpsc::Sender<PublishingResponse>,
    domain: DomainId,
    active: &std::collections::HashSet<NodeExecutionId>,
) -> Result<Vec<(NodeExecutionId, OperationStatus)>, PublishingError> {
    reconcile_shared_with(config_dir, bus, broadcasts, domain, active, providers::provider).await
}

async fn reconcile_shared_with<'a>(
    config_dir: &Path,
    bus: &BusRpcContext,
    broadcasts: &mpsc::Sender<PublishingResponse>,
    domain: DomainId,
    active: &std::collections::HashSet<NodeExecutionId>,
    resolve: impl Fn(&str) -> Option<&'a dyn providers::PublishingProvider>,
) -> Result<Vec<(NodeExecutionId, OperationStatus)>, PublishingError> {
    let intents = IntentStore::list_recoverable(config_dir, Some(domain)).await?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut completed = Vec::new();
    for entry in intents {
        let id = NodeExecutionId(Uuid::from_bytes(entry.intent.key.operation_id));
        if active.contains(&id) {
            continue;
        }
        let mut rows = connection
            .query(LOAD_OPERATION_SQL, (id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else { continue };
        let operation = read_operation(&row)?;
        drop(rows);
        let status = match entry.intent.phase {
            SharedIntentPhase::Committed => OperationStatus::Succeeded,
            SharedIntentPhase::Rejected => OperationStatus::Failed,
            _ => match resolve(&entry.provider) {
                Some(provider) => {
                    provider
                        .reconcile(ReconcileInput {
                            intent: IntentStore::new(id, config_dir).await?,
                            frozen_intent: Some(FrozenIntent(entry.intent.frozen)),
                            chain_event_id: entry.intent.event_id,
                            query: QueryContext {
                                project_id: operation.project_id,
                                bus: bus.clone(),
                            },
                        })
                        .await
                }
                None => OperationStatus::Uncertain,
            },
        };
        if status == OperationStatus::Failed {
            release_shared_pins(config_dir, bus, &id.to_string()).await?;
        }
        if !matches!(status, OperationStatus::Succeeded | OperationStatus::Failed) {
            continue;
        }
        if connection
            .execute(RECONCILE_OPERATION_SQL, (status_to_str(status), id.to_string()))
            .await?
            == 1
        {
            let _ = broadcasts
                .send(PublishingResponse::OutcomeRecorded {
                    ticket_id: operation.ticket_id,
                    operation_id: operation.id,
                    status,
                })
                .await;
            completed.push((id, status));
        }
    }
    Ok(completed)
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
            message: "Publishing was cancelled; remote changes may have occurred.".to_owned(),
            state: Value::Null,
        },
        OperationStatus::Failed => NodeLifecycleResult::Failed {
            message: "The operation failed. Try again.".to_owned(),
            state: Value::Null,
        },
    }
}

fn uncertain_result() -> NodeLifecycleResult {
    NodeLifecycleResult::Failed {
        message: "The publishing outcome is uncertain.".to_owned(),
        state: Value::Null,
    }
}

fn active_result(id: NodeExecutionId, active: &ActiveNode) -> NodeLifecycleResult {
    match &active.done {
        Some(outcome) => lifecycle_result(id, outcome.status),
        None => NodeLifecycleResult::Running,
    }
}

fn record_result(record: &OperationRecord) -> NodeLifecycleResult {
    lifecycle_result(NodeExecutionId(record.id), record.status)
}

struct Worker {
    config_dir: PathBuf,
    bus: BusRpcContext,
    ticket: ServiceReader<dyn TicketSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
    credentials: ServiceReader<dyn EnclavePublishingCredentialsService>,
    signing: ServiceReader<dyn CoordinationSigningService>,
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

    async fn execute(&self) -> Result<PushOutcome, (ItemCategory, ItemSummary)> {
        let unavailable = (ItemCategory::Unavailable, ItemSummary::ServiceUnavailable);
        let denied = (ItemCategory::Denied, ItemSummary::ProvenanceDenied);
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
        record_workshop_pin(&self.config_dir, &self.start, context.publication_pin.as_ref())
            .await
            .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?;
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
        .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?;
        if let Some((id, _)) = self.start.job.credential() {
            authorize_credential(&self.config_dir, credentials.as_ref(), id, &context.project_id).await?;
        }
        Ok(self
            .start
            .job
            .push(PushContext {
                operation_id: correlation.node_execution_id,
                publication: PublicationContext {
                    ticket_id: context.ticket_id.clone(),
                    project_id: context.project_id.clone(),
                    flow_id: correlation.flow_id,
                    execution_id: correlation.flow_execution_id,
                    execution_root: self.start.execution_root.clone(),
                },
                project: project.clone(),
                query: QueryContext {
                    project_id: Some(context.project_id.clone()),
                    bus: self.bus.clone(),
                },
                intent: IntentStore::new(correlation.node_execution_id, &self.config_dir)
                    .await
                    .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?,
                repository_path: project_context.repository_path,
                credentials,
                cancel: self.cancel.clone(),
                signing: Some(self.signing.clone()),
            })
            .await)
    }
}

/// Record only evidence supplied by the trusted Ticket context and Flow node envelope.
pub(super) async fn record_workshop_pin(
    config_dir: &Path,
    start: &NodeStart,
    pin: Option<&PublicationPin>,
) -> Result<(), PublishingError> {
    let Some(pin) = pin else { return Ok(()) };
    let matched = start.correlation.node_kind.as_str() == pin.node_kind
        && start.job.destination() == pin.destination
        && start.node_configuration == pin.node_configuration;
    let database = open_local_db(config_dir).await?;
    connect_database(&database)
        .await?
        .execute(
            RECORD_WORKSHOP_PIN_SQL,
            (
                serde_json::to_string(pin)?,
                i64::from(matched),
                start.correlation.node_execution_id.to_string(),
            ),
        )
        .await?;
    Ok(())
}

async fn authorize_credential(
    config_dir: &Path,
    credentials: &dyn EnclavePublishingCredentialsService,
    credential_id: Uuid,
    project_id: &ProjectId,
) -> Result<(), (ItemCategory, ItemSummary)> {
    let database = open_local_db(config_dir)
        .await
        .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?;
    let connection = connect_database(&database)
        .await
        .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?;
    let mut rows = connection
        .query(
            FIND_GRANT_SQL,
            (Some(credential_id.to_string()), Some(project_id.0.as_str())),
        )
        .await
        .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?;
    if rows
        .next()
        .await
        .map_err(|_| (ItemCategory::Denied, ItemSummary::StorageFailed))?
        .is_none()
    {
        return Err((ItemCategory::Denied, ItemSummary::GrantMissing));
    }
    let listed = credentials
        .list_publishing_credentials(ListPublishingCredentialsInput {})
        .await
        .map_err(|_| (ItemCategory::Denied, ItemSummary::CredentialRefused))?;
    if !listed
        .credentials
        .iter()
        .any(|credential| credential.id == credential_id)
    {
        return Err((ItemCategory::Denied, ItemSummary::CredentialMissing));
    }
    Ok(())
}

fn failure(job: &dyn ConfiguredPusher, category: ItemCategory, message: ItemSummary) -> PushOutcome {
    PushOutcome {
        status: OperationStatus::Failed,
        result: OperationResult {
            items: vec![ItemResult {
                item: job.destination(),
                category,
                object_id: None,
                summary: Some(message),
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
        workshop_pin_json: row
            .get::<Option<String>>(12)?
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
        workshop_pin_matched: row.get::<Option<i64>>(13)?.map(|value| value == 1),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use aves::utils::database::connect_database;
    use uuid::Uuid;

    use crate::enclave::{CredentialKind, CredentialMetadata, HttpsOrigin, publishing_credentials_test_service};
    use crate::publishing::types::{ItemCategory, ItemSummary};
    use crate::ticket::ProjectId;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    use super::authorize_credential;

    struct PendingThenCommitted(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl crate::publishing::providers::PublishingProvider for PendingThenCommitted {
        fn identity(&self) -> &'static str {
            "YachShare"
        }
        fn display_name(&self) -> crate::publishing::ProviderName {
            crate::publishing::ProviderName::Other("test".to_owned())
        }
        fn schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn validate(&self, settings: &serde_json::Value) -> Result<serde_json::Value, super::PublishingError> {
            Ok(settings.clone())
        }
        fn materialize(&self, settings: &serde_json::Value) -> Result<serde_json::Value, super::PublishingError> {
            Ok(settings.clone())
        }
        async fn facts(
            &self,
            _: &serde_json::Value,
            _: &crate::publishing::providers::FactInputs,
            _: &crate::publishing::providers::QueryContext,
        ) -> (
            crate::publishing::types::CredentialFact,
            Option<crate::publishing::types::UnavailableReason>,
        ) {
            unreachable!()
        }
        fn registration(
            &self,
            _: crate::publishing::flow_nodes::PublishingNodeHandle,
        ) -> aves::flow::NodeKindRegistration {
            unreachable!()
        }
        async fn reconcile(&self, input: crate::publishing::providers::ReconcileInput) -> super::OperationStatus {
            use crate::publishing::types::{OperationStatus, SharedIntentPhase};
            use std::sync::atomic::Ordering;
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                OperationStatus::Uncertain
            } else {
                input
                    .intent
                    .transition(SharedIntentPhase::PendingUncertain, SharedIntentPhase::Committed)
                    .await
                    .unwrap();
                OperationStatus::Succeeded
            }
        }
    }

    #[tokio::test]
    async fn pending_then_committed_intent_recovers_outcome_and_broadcasts() {
        use super::{IntentStore, reconcile_shared_with};
        use crate::publishing::messages::PublishingResponse;
        use crate::publishing::types::{OperationStatus, SharedIntentPhase};
        use aves::coordination::{CoordinationEventId, DomainId, ScopedPublicationKey, UserId};
        use aves::flow::NodeExecutionId;
        use std::collections::HashSet;

        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let id = Uuid::new_v4();
        connection.execute("INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at) VALUES (?1, ?1, 'node', ?1, 'YachShare', 'share', 'running', 0)", (id.to_string(),)).await.unwrap();
        let key = ScopedPublicationKey {
            domain: DomainId([1; 32]),
            origin_owner_user: UserId([2; 32]),
            source_project_id: [3; 16],
            source_ticket_id: [4; 16],
            operation_id: *id.as_bytes(),
        };
        let store = IntentStore::new(NodeExecutionId(id), directory.path())
            .await
            .unwrap();
        store.persist_intent(key, vec![1], &[1; 32]).await.unwrap();
        store
            .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
            .await
            .unwrap();
        store
            .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
            .await
            .unwrap();
        store
            .record_submission(CoordinationEventId::from_bytes([5; 32]), vec![7])
            .await
            .unwrap();
        store
            .transition(SharedIntentPhase::WrapsStaged, SharedIntentPhase::SubmissionStarted)
            .await
            .unwrap();
        store
            .transition(
                SharedIntentPhase::SubmissionStarted,
                SharedIntentPhase::PendingUncertain,
            )
            .await
            .unwrap();
        connection
            .execute(
                "UPDATE publishing_operations SET status = 'uncertain' WHERE id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        let bus = aves::bus::BusRpcContext::unavailable();
        let provider = PendingThenCommitted(std::sync::atomic::AtomicUsize::new(0));
        let resolve = |_: &str| Some(&provider as &dyn crate::publishing::providers::PublishingProvider);
        assert!(
            reconcile_shared_with(directory.path(), &bus, &sender, key.domain, &HashSet::new(), resolve)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.read_intent().await.unwrap().unwrap().phase,
            SharedIntentPhase::PendingUncertain
        );
        let mut rows = connection
            .query(
                "SELECT status FROM publishing_operations WHERE id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "uncertain"
        );
        drop(rows);
        let active = HashSet::from([NodeExecutionId(id)]);
        assert!(
            reconcile_shared_with(directory.path(), &bus, &sender, key.domain, &active, resolve)
                .await
                .unwrap()
                .is_empty()
        );
        let completed = reconcile_shared_with(directory.path(), &bus, &sender, key.domain, &HashSet::new(), resolve)
            .await
            .unwrap();
        assert_eq!(
            store.read_intent().await.unwrap().unwrap().phase,
            SharedIntentPhase::Committed
        );
        assert_eq!(completed, vec![(NodeExecutionId(id), OperationStatus::Succeeded)]);
        assert!(
            matches!(receiver.recv().await, Some(PublishingResponse::OutcomeRecorded { operation_id, status: OperationStatus::Succeeded, .. }) if operation_id == id)
        );
        let mut rows = connection
            .query(
                "SELECT status FROM publishing_operations WHERE id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "succeeded"
        );
    }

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
        assert_eq!(result, Err((ItemCategory::Denied, ItemSummary::GrantMissing)));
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
        assert_eq!(result, Err((ItemCategory::Denied, ItemSummary::CredentialMissing)));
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
