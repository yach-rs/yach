//! Owner-side publication of routine source bindings.

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowId;
use aves::flow::{
    FlowError, GetFlowInput, ListFlowTriggersInput, SetEnabledInput, UpdateFlowTriggerInput, dispatch_get_flow,
    dispatch_list_flow_triggers, dispatch_set_enabled, dispatch_update_flow_trigger,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use turso::Connection;
use uuid::Uuid;

use super::messages::{AnnounceProjectRoutineSourceInput, RoutineSourceAnnouncedOutput};
use super::routine_handoff::HANDOFF_LOCK;
use super::routine_source_announce::{RoutineSourceServices, announce_routine_source};
use super::routine_sources::{
    AnnounceRoutineSourceAction, RoutineSourceAcknowledgement, RoutineSourceAnnounceOutcome,
    RoutineSourceAnnounceRefusal, RoutineSourcePair, RoutineSourceSelector, RoutineTaskActivationState,
};
use super::routines::ADOPT_LOCK;
use super::types::ProjectError;
use crate::utils::database::open_local_db;

const LOAD: &str = include_str!("queries/routine_source_activation_load.sql");
const CAS: &str = include_str!("queries/routine_source_activation_cas.sql");
const RETIREMENT_LOAD: &str = include_str!("queries/routine_source_retirement_load.sql");
const RETIREMENT_PENDING: &str = include_str!("queries/routine_source_retirement_pending.sql");
const RETIREMENT_DELETE: &str = include_str!("queries/routine_source_retirement_delete.sql");

pub(super) enum RoutineSourcePublication {
    Answered(RoutineSourceAnnounceOutcome),
    Unreachable,
}

pub(super) enum RoutineSourceActivation {
    Active,
    Refused(RoutineSourceAnnounceRefusal),
    Unreachable,
    Superseded,
}

#[async_trait::async_trait]
trait ActivationFlow: Send + Sync {
    async fn revision(&self, id: FlowId) -> Result<i64, FlowError>;
    async fn enable_flow(&self, id: FlowId) -> Result<(), FlowError>;
    async fn enable_trigger(&self, id: FlowId, trigger: Uuid, revision: i64) -> Result<(), ProjectError>;
}

struct BusFlow<'a>(&'a BusRpcContext);

#[async_trait::async_trait]
impl ActivationFlow for BusFlow<'_> {
    async fn revision(&self, id: FlowId) -> Result<i64, FlowError> {
        Ok(dispatch_get_flow(self.0, GetFlowInput { flow_id: id })
            .await?
            .flow
            .revision)
    }
    async fn enable_flow(&self, id: FlowId) -> Result<(), FlowError> {
        dispatch_set_enabled(
            self.0,
            SetEnabledInput {
                flow_id: id,
                enabled: true,
            },
        )
        .await?;
        Ok(())
    }
    async fn enable_trigger(&self, id: FlowId, trigger: Uuid, revision: i64) -> Result<(), ProjectError> {
        let triggers = dispatch_list_flow_triggers(self.0, ListFlowTriggersInput { flow_id: id })
            .await
            .map_err(flow_error)?
            .triggers;
        let mut trigger = triggers
            .into_iter()
            .find(|item| item.trigger_id == trigger && item.revision == revision)
            .ok_or(ProjectError::TaskDataInvalid)?;
        trigger.enabled = true;
        dispatch_update_flow_trigger(self.0, UpdateFlowTriggerInput { trigger })
            .await
            .map_err(flow_error)?;
        Ok(())
    }
}

#[async_trait::async_trait]
trait ActivationPublisher: Send + Sync {
    async fn publish(
        &self,
        id: FlowId,
        source: &RoutineSourceSelector,
        pair: RoutineSourcePair,
        action: AnnounceRoutineSourceAction,
    ) -> Result<RoutineSourcePublication, ProjectError>;
    async fn receiver_authorized(&self, receiver: &str) -> Result<bool, ProjectError>;
}

#[async_trait::async_trait]
impl ActivationPublisher for RoutineSourceServices {
    async fn receiver_authorized(&self, receiver: &str) -> Result<bool, ProjectError> {
        let receiver: MachineIssuerId = receiver
            .parse()
            .map_err(|_| ProjectError::TaskDataInvalid)?;
        let local = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
            .status
            .transport_identity;
        if receiver == local {
            return Ok(true);
        }
        let machines = super::remote_build::authorized_machines(&self.context, &self.config_dir).await?;
        Ok(machines.iter().any(|machine| {
            machine
                .machine_id
                .eq_ignore_ascii_case(&receiver.to_string())
        }))
    }
    async fn publish(
        &self,
        id: FlowId,
        source: &RoutineSourceSelector,
        pair: RoutineSourcePair,
        action: AnnounceRoutineSourceAction,
    ) -> Result<RoutineSourcePublication, ProjectError> {
        publish_routine_source_binding(self, id, source, pair, action).await
    }
}

struct Retirement {
    kind: String,
    receiver: String,
    source_id: String,
    source: RoutineSourceSelector,
    generation: i64,
    revision: i64,
}

/// Settle releases without holding either routine transition lock.
pub(super) async fn settle_routine_source_retirements(
    services: &RoutineSourceServices,
    routine_id: FlowId,
) -> Result<bool, ProjectError> {
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    settle_retirements(&connection, services, routine_id).await
}

async fn settle_retirements(
    connection: &Connection,
    publisher: &dyn ActivationPublisher,
    id: FlowId,
) -> Result<bool, ProjectError> {
    let mut rows = connection.query(RETIREMENT_LOAD, (id.to_string(),)).await?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await? {
        let binding: String = row.get(3)?;
        pending.push(Retirement {
            kind: row.get(0)?,
            receiver: row.get(1)?,
            source_id: row.get(2)?,
            source: serde_json::from_str(&binding).map_err(|_| ProjectError::TaskDataInvalid)?,
            generation: row.get(4)?,
            revision: row.get(5)?,
        });
    }
    drop(rows);
    for item in pending {
        let generation = u64::try_from(item.generation).map_err(|_| ProjectError::TaskDataInvalid)?;
        if item.source.receiving_machine() != item.receiver {
            return Err(ProjectError::TaskDataInvalid);
        }
        let authorized = match publisher.receiver_authorized(&item.receiver).await {
            Ok(value) => value,
            Err(_) => continue,
        };
        let settled = if !authorized {
            true
        } else {
            matches!(
                publisher
                    .publish(
                        id,
                        &item.source,
                        RoutineSourcePair {
                            generation,
                            revision: item.revision
                        },
                        AnnounceRoutineSourceAction::Release
                    )
                    .await?,
                RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Released { .. })
                    | RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Refused {
                        reason: RoutineSourceAnnounceRefusal::NotBound
                            | RoutineSourceAnnounceRefusal::StalePair
                            | RoutineSourceAnnounceRefusal::NotOwner
                    })
            )
        };
        if settled {
            connection
                .execute(
                    RETIREMENT_DELETE,
                    turso::params![
                        id.to_string(),
                        item.kind,
                        item.receiver,
                        item.source_id,
                        item.generation,
                        item.revision
                    ],
                )
                .await?;
        }
    }
    let mut rows = connection.query(RETIREMENT_LOAD, (id.to_string(),)).await?;
    Ok(rows.next().await?.is_none())
}

/// Retry each routine independently, including those without an active source binding.
pub(super) async fn retry_routine_source_retirements(services: &RoutineSourceServices) -> Result<(), ProjectError> {
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    retry_retirements(&connection, services).await
}

async fn retry_retirements(connection: &Connection, publisher: &dyn ActivationPublisher) -> Result<(), ProjectError> {
    let mut rows = connection.query(RETIREMENT_PENDING, ()).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        ids.push(row.get::<String>(0)?);
    }
    drop(rows);
    for text in ids {
        let result = match Uuid::parse_str(&text) {
            Ok(id) => settle_retirements(connection, publisher, FlowId(id))
                .await
                .map(|_| ()),
            Err(_) => Err(ProjectError::TaskDataInvalid),
        };
        if result.is_err() {
            tracing::warn!(routine_id = %text, "Routine source retirement deferred");
        }
    }
    Ok(())
}

fn flow_error(error: FlowError) -> ProjectError {
    ProjectError::Flow(Box::new(error))
}

struct Stored {
    binding: String,
    source: RoutineSourceSelector,
    state_json: String,
    state: RoutineTaskActivationState,
    trigger: Uuid,
    owner: String,
    generation: i64,
    handoff: Option<String>,
    adoption: Option<String>,
}

async fn load(
    connection: &Connection,
    project: &str,
    id: FlowId,
    owner: &MachineIssuerId,
) -> Result<Stored, ProjectError> {
    let mut rows = connection.query(LOAD, (project, id.to_string())).await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    if row.get::<Option<String>>(7)?.is_some() {
        return Err(ProjectError::TaskDataInvalid);
    }
    let stored_owner = row
        .get::<Option<String>>(3)?
        .ok_or(ProjectError::TaskNotOwnerLocal)?;
    let parsed_owner: MachineIssuerId = stored_owner
        .parse()
        .map_err(|_| ProjectError::TaskDataInvalid)?;
    if &parsed_owner != owner {
        return Err(ProjectError::TaskNotOwnerLocal);
    }
    let binding = row
        .get::<Option<String>>(0)?
        .ok_or(ProjectError::TaskDataInvalid)?;
    let source = serde_json::from_str(&binding).map_err(|_| ProjectError::TaskDataInvalid)?;
    let state_json = row
        .get::<Option<String>>(1)?
        .ok_or(ProjectError::TaskDataInvalid)?;
    let state = serde_json::from_str(&state_json).map_err(|_| ProjectError::TaskDataInvalid)?;
    let generation = row.get(4)?;
    let _: u64 = u64::try_from(generation).map_err(|_| ProjectError::TaskDataInvalid)?;
    Ok(Stored {
        binding,
        source,
        state_json,
        state,
        trigger: Uuid::parse_str(&row.get::<String>(2)?).map_err(|_| ProjectError::TaskDataInvalid)?,
        owner: stored_owner,
        generation,
        handoff: row.get(5)?,
        adoption: row.get(6)?,
    })
}

async fn cas(
    connection: &Connection,
    project: &str,
    id: FlowId,
    row: &Stored,
    next: &RoutineTaskActivationState,
) -> Result<bool, ProjectError> {
    let finish = i64::from(matches!(next, RoutineTaskActivationState::Active));
    let next = serde_json::to_string(next).map_err(|_| ProjectError::TaskDataInvalid)?;
    Ok(connection
        .execute(
            CAS,
            turso::params![
                next,
                project,
                id.to_string(),
                row.state_json.as_str(),
                row.binding.as_str(),
                row.owner.as_str(),
                row.generation,
                row.handoff.as_deref(),
                row.adoption.as_deref(),
                row.trigger.to_string(),
                finish
            ],
        )
        .await?
        == 1)
}

fn valid(
    proof: &RoutineSourceAcknowledgement,
    row: &Stored,
    id: FlowId,
    owner: &MachineIssuerId,
    revision: i64,
) -> bool {
    let receiver: Result<MachineIssuerId, _> = row.source.receiving_machine().parse();
    proof.routine_id == id
        && proof.owner == *owner
        && receiver.ok().as_ref() == Some(&proof.receiver)
        && proof.pair
            == (RoutineSourcePair {
                generation: row.generation as u64,
                revision,
            })
}

/// Complete activation; callers must hold neither HANDOFF_LOCK nor ADOPT_LOCK.
pub(super) async fn complete_routine_source_activation(
    services: &RoutineSourceServices,
    project_id: &str,
    routine_id: FlowId,
) -> Result<RoutineSourceActivation, ProjectError> {
    let owner = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity;
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    complete(
        &connection,
        &BusFlow(&services.context),
        services,
        project_id,
        routine_id,
        &owner,
    )
    .await
}

async fn complete(
    connection: &Connection,
    flow: &dyn ActivationFlow,
    publisher: &dyn ActivationPublisher,
    project: &str,
    id: FlowId,
    owner: &MachineIssuerId,
) -> Result<RoutineSourceActivation, ProjectError> {
    // Revision cutover updates Flow and the binding separately under these locks.
    let (row, revision) = {
        let _handoff = HANDOFF_LOCK.lock().await;
        let _adopt = ADOPT_LOCK.lock().await;
        let row = load(connection, project, id, owner).await?;
        if matches!(row.state, RoutineTaskActivationState::Active) {
            return Ok(RoutineSourceActivation::Active);
        }
        if row.handoff.is_some() {
            return Err(ProjectError::TaskHandoffInProgress);
        }
        let revision = flow.revision(id).await.map_err(flow_error)?;
        (row, revision)
    };
    if matches!(row.state, RoutineTaskActivationState::AwaitingAcknowledgement { .. })
        && !settle_retirements(connection, publisher, id).await?
    {
        return Ok(RoutineSourceActivation::Unreachable);
    }
    let pair = RoutineSourcePair {
        generation: row.generation as u64,
        revision,
    };
    let proof = match &row.state {
        RoutineTaskActivationState::AwaitingAcknowledgement { action, .. } => {
            match publish_with_fallback(publisher, id, &row.source, pair, action).await? {
                answer @ (RoutineSourcePublication::Unreachable
                | RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Refused { .. })) => {
                    let refusal = match answer {
                        RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Refused { reason }) => {
                            Some(reason)
                        }
                        _ => None,
                    };
                    let _handoff = HANDOFF_LOCK.lock().await;
                    let _adopt = ADOPT_LOCK.lock().await;
                    if flow.revision(id).await.map_err(flow_error)? != pair.revision
                        || !cas(
                            connection,
                            project,
                            id,
                            &row,
                            &RoutineTaskActivationState::AwaitingAcknowledgement {
                                action: action.clone(),
                                refusal,
                            },
                        )
                        .await?
                    {
                        return Ok(RoutineSourceActivation::Superseded);
                    }
                    return Ok(match refusal {
                        Some(reason) => RoutineSourceActivation::Refused(reason),
                        None => RoutineSourceActivation::Unreachable,
                    });
                }
                RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Acknowledged { proof }) => proof,
                RoutineSourcePublication::Answered(_) => return Err(ProjectError::TaskDataInvalid),
            }
        }
        RoutineTaskActivationState::Activating { proof } => proof.clone(),
        RoutineTaskActivationState::Active => return Ok(RoutineSourceActivation::Active),
    };
    let _handoff = HANDOFF_LOCK.lock().await;
    let _adopt = ADOPT_LOCK.lock().await;
    let current = match load(connection, project, id, owner).await {
        Ok(row) => row,
        Err(ProjectError::TaskNotOwnerLocal | ProjectError::TaskDataInvalid) => {
            return Ok(RoutineSourceActivation::Superseded);
        }
        Err(error) => return Err(error),
    };
    let revision = flow.revision(id).await.map_err(flow_error)?;
    if revision != pair.revision
        || current.state_json != row.state_json
        || current.binding != row.binding
        || current.owner != row.owner
        || current.generation != row.generation
        || current.trigger != row.trigger
        || current.handoff != row.handoff
        || current.adoption != row.adoption
        || !valid(&proof, &current, id, owner, revision)
    {
        return Ok(RoutineSourceActivation::Superseded);
    }
    let activating = RoutineTaskActivationState::Activating { proof };
    if !cas(connection, project, id, &current, &activating).await? {
        return Ok(RoutineSourceActivation::Superseded);
    }
    flow.enable_flow(id).await.map_err(flow_error)?;
    flow.enable_trigger(id, current.trigger, revision).await?;
    let mut current = current;
    current.state_json = serde_json::to_string(&activating).map_err(|_| ProjectError::TaskDataInvalid)?;
    if !cas(connection, project, id, &current, &RoutineTaskActivationState::Active).await? {
        return Ok(RoutineSourceActivation::Superseded);
    }
    Ok(RoutineSourceActivation::Active)
}

async fn publish_with_fallback(
    publisher: &dyn ActivationPublisher,
    id: FlowId,
    source: &RoutineSourceSelector,
    pair: RoutineSourcePair,
    action: &AnnounceRoutineSourceAction,
) -> Result<RoutineSourcePublication, ProjectError> {
    let result = publisher.publish(id, source, pair, action.clone()).await?;
    let fallback = match (&result, action) {
        (
            RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::AlreadyBound,
            }),
            AnnounceRoutineSourceAction::Create,
        ) => Some(AnnounceRoutineSourceAction::Change),
        (
            RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::NotBound,
            }),
            AnnounceRoutineSourceAction::Change,
        ) => Some(AnnounceRoutineSourceAction::Create),
        _ => None,
    };
    match fallback {
        Some(action) => publisher.publish(id, source, pair, action).await,
        None => Ok(result),
    }
}

/// Publish without holding the routine source guard.
pub(super) async fn publish_routine_source_binding(
    services: &RoutineSourceServices,
    routine_id: FlowId,
    source: &RoutineSourceSelector,
    pair: RoutineSourcePair,
    action: AnnounceRoutineSourceAction,
) -> Result<RoutineSourcePublication, ProjectError> {
    let receiver: MachineIssuerId = source
        .receiving_machine()
        .parse()
        .map_err(|_| ProjectError::TaskDataInvalid)?;
    let local = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity;
    let input = AnnounceProjectRoutineSourceInput {
        requester: local.clone(),
        routine_id,
        source: source.clone(),
        pair,
        action,
    };
    if receiver == local {
        return Ok(RoutineSourcePublication::Answered(
            announce_routine_source(services, input).await?.outcome,
        ));
    }
    let Some(peer) = &services.peer else {
        return Ok(RoutineSourcePublication::Unreachable);
    };
    let answer: Result<RoutineSourceAnnouncedOutput, _> = peer
        .call(receiver, "announceProjectRoutineSource", input)
        .await;
    Ok(match answer {
        Ok(answer) => RoutineSourcePublication::Answered(answer.outcome),
        Err(_) => RoutineSourcePublication::Unreachable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeFlow {
        revision: i64,
        calls: Mutex<Vec<&'static str>>,
    }
    #[async_trait::async_trait]
    impl ActivationFlow for FakeFlow {
        async fn revision(&self, _: FlowId) -> Result<i64, FlowError> {
            Ok(self.revision)
        }
        async fn enable_flow(&self, _: FlowId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push("flow");
            Ok(())
        }
        async fn enable_trigger(&self, _: FlowId, _: Uuid, _: i64) -> Result<(), ProjectError> {
            self.calls.lock().unwrap().push("trigger");
            Ok(())
        }
    }
    struct FakePublisher {
        answer: Mutex<Option<RoutineSourceAnnounceOutcome>>,
        calls: Mutex<usize>,
    }
    #[async_trait::async_trait]
    impl ActivationPublisher for FakePublisher {
        async fn receiver_authorized(&self, _: &str) -> Result<bool, ProjectError> {
            Ok(true)
        }
        async fn publish(
            &self,
            _: FlowId,
            _: &RoutineSourceSelector,
            _: RoutineSourcePair,
            _: AnnounceRoutineSourceAction,
        ) -> Result<RoutineSourcePublication, ProjectError> {
            *self.calls.lock().unwrap() += 1;
            Ok(match self.answer.lock().unwrap().clone() {
                Some(answer) => RoutineSourcePublication::Answered(answer),
                None => RoutineSourcePublication::Unreachable,
            })
        }
    }
    fn machine(byte: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[byte; 32]).public())
    }

    struct InterleavedPublisher {
        owner: MachineIssuerId,
        receiver: MachineIssuerId,
        projection: Mutex<Option<super::super::routine_sources::RoutineSourceProjection>>,
        paused: tokio::sync::Notify,
        resume: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl ActivationPublisher for InterleavedPublisher {
        async fn receiver_authorized(&self, _: &str) -> Result<bool, ProjectError> {
            Ok(true)
        }

        async fn publish(
            &self,
            id: FlowId,
            source: &RoutineSourceSelector,
            pair: RoutineSourcePair,
            action: AnnounceRoutineSourceAction,
        ) -> Result<RoutineSourcePublication, ProjectError> {
            if pair.revision == 3 {
                self.paused.notify_one();
                self.resume.notified().await;
            }
            let request = AnnounceProjectRoutineSourceInput {
                requester: self.owner.clone(),
                routine_id: id,
                source: source.clone(),
                pair,
                action,
            };
            let mut projection = self.projection.lock().unwrap();
            let decision = super::super::routine_source_decision::decide_announcement(
                projection.as_ref(),
                &self.receiver,
                &request,
            );
            if let Some(next) = decision.write {
                *projection = Some(next);
            }
            Ok(RoutineSourcePublication::Answered(decision.outcome))
        }
    }

    #[tokio::test]
    async fn older_publication_cannot_replace_a_newer_same_connection_filter() {
        use std::sync::atomic::Ordering;

        let (_dir, connection, id, owner, proof) = setup(None).await;
        let source = |channel: &str| RoutineSourceSelector::TytoMessage {
            receiving_machine: proof.receiver.to_string(),
            connection_id: Uuid::from_u128(17).to_string(),
            allowed_senders: vec!["sender".into()],
            channels: Some(vec![channel.into()]),
        };
        let old = source("old");
        let new = source("new");
        connection
            .execute(
                "UPDATE project_tasks SET source_binding = ?1 WHERE flow_id = ?2",
                (serde_json::to_string(&old).unwrap(), id.to_string()),
            )
            .await
            .unwrap();
        let flow = observed_flow(&connection, proof.clone(), false);
        let publisher = InterleavedPublisher {
            owner: owner.clone(),
            receiver: proof.receiver.clone(),
            projection: Mutex::new(None),
            paused: tokio::sync::Notify::new(),
            resume: tokio::sync::Notify::new(),
        };
        let older = complete(&connection, &flow, &publisher, "p", id, &owner);
        let newer = async {
            publisher.paused.notified().await;
            {
                let _handoff = HANDOFF_LOCK.lock().await;
                let _adopt = ADOPT_LOCK.lock().await;
                flow.revision.store(4, Ordering::SeqCst);
                connection
                    .execute(
                        "UPDATE project_tasks SET source_binding = ?1 WHERE flow_id = ?2",
                        (serde_json::to_string(&new).unwrap(), id.to_string()),
                    )
                    .await
                    .unwrap();
            }
            // The newer activation uses its own proof when enabling.
            let fresh = FakeFlow {
                revision: 4,
                calls: Mutex::new(vec![]),
            };
            assert!(matches!(
                complete(&connection, &fresh, &publisher, "p", id, &owner)
                    .await
                    .unwrap(),
                RoutineSourceActivation::Active
            ));
            publisher.resume.notify_one();
        };
        let (result, ()) = tokio::join!(older, newer);
        assert!(matches!(
            result.unwrap(),
            RoutineSourceActivation::Refused(RoutineSourceAnnounceRefusal::StalePair)
                | RoutineSourceActivation::Superseded
        ));
        {
            let projection = publisher.projection.lock().unwrap();
            let projection = projection.as_ref().unwrap();
            assert_eq!(projection.filter, new);
            assert_eq!(projection.high_water.revision, 4);
        }
        assert_eq!(
            stored_state(&connection, id).await.0,
            RoutineTaskActivationState::Active
        );
    }

    struct FallbackPublisher {
        actions: Mutex<Vec<AnnounceRoutineSourceAction>>,
        refusal: RoutineSourceAnnounceRefusal,
    }
    #[async_trait::async_trait]
    impl ActivationPublisher for FallbackPublisher {
        async fn receiver_authorized(&self, _: &str) -> Result<bool, ProjectError> {
            Ok(true)
        }
        async fn publish(
            &self,
            _: FlowId,
            _: &RoutineSourceSelector,
            _: RoutineSourcePair,
            action: AnnounceRoutineSourceAction,
        ) -> Result<RoutineSourcePublication, ProjectError> {
            let mut actions = self.actions.lock().unwrap();
            actions.push(action);
            if actions.len() == 1 {
                Ok(RoutineSourcePublication::Answered(
                    RoutineSourceAnnounceOutcome::Refused { reason: self.refusal },
                ))
            } else {
                Ok(RoutineSourcePublication::Unreachable)
            }
        }
    }

    #[tokio::test]
    async fn lost_acknowledgement_tries_the_alternate_action_once() {
        let source = RoutineSourceSelector::Webhook {
            receiving_machine: machine(2).to_string(),
            source_id: Uuid::new_v4().to_string(),
        };
        let id = FlowId(Uuid::new_v4());
        let pair = RoutineSourcePair {
            generation: 1,
            revision: 3,
        };
        for (first, refusal, second) in [
            (
                AnnounceRoutineSourceAction::Create,
                RoutineSourceAnnounceRefusal::AlreadyBound,
                AnnounceRoutineSourceAction::Change,
            ),
            (
                AnnounceRoutineSourceAction::Change,
                RoutineSourceAnnounceRefusal::NotBound,
                AnnounceRoutineSourceAction::Create,
            ),
        ] {
            let publisher = FallbackPublisher {
                actions: Mutex::new(Vec::new()),
                refusal,
            };
            assert!(matches!(
                publish_with_fallback(&publisher, id, &source, pair, &first)
                    .await
                    .unwrap(),
                RoutineSourcePublication::Unreachable
            ));
            assert_eq!(*publisher.actions.lock().unwrap(), [first, second]);
        }
    }

    async fn setup(
        adoption: Option<&str>,
    ) -> (
        tempfile::TempDir,
        Connection,
        FlowId,
        MachineIssuerId,
        RoutineSourceAcknowledgement,
    ) {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('p', 'project', 0)",
                (),
            )
            .await
            .unwrap();
        let id = FlowId(Uuid::new_v4());
        let owner = machine(1);
        let receiver = machine(2);
        let binding = serde_json::to_string(&RoutineSourceSelector::Webhook {
            receiving_machine: receiver.to_string(),
            source_id: "source".into(),
        })
        .unwrap();
        let state = serde_json::to_string(&RoutineTaskActivationState::AwaitingAcknowledgement {
            action: AnnounceRoutineSourceAction::Create,
            refusal: None,
        })
        .unwrap();
        connection.execute("INSERT INTO project_tasks (project_id, flow_id, name, schedule, event_selector, trigger_id, owner_machine, fence_generation, handoff_target, adopt_state, purpose, source_binding, source_activation) VALUES (?1, ?2, 'routine', '', NULL, ?3, ?4, 1, NULL, ?5, NULL, ?6, ?7)", turso::params!["p", id.to_string(), Uuid::new_v4().to_string(), owner.to_string(), adoption, binding, state]).await.unwrap();
        let proof = RoutineSourceAcknowledgement {
            routine_id: id,
            pair: RoutineSourcePair {
                generation: 1,
                revision: 3,
            },
            owner: owner.clone(),
            receiver,
        };
        (dir, connection, id, owner, proof)
    }

    struct RetirementPublisher<'a> {
        connection: &'a Connection,
        authorized: Option<bool>,
        outcome: Option<RoutineSourceAnnounceOutcome>,
        proof: Option<RoutineSourceAcknowledgement>,
        replace: bool,
        fail_id: Option<FlowId>,
        calls: Mutex<Vec<(FlowId, AnnounceRoutineSourceAction)>>,
    }

    #[async_trait::async_trait]
    impl ActivationPublisher for RetirementPublisher<'_> {
        async fn receiver_authorized(&self, _: &str) -> Result<bool, ProjectError> {
            self.authorized.ok_or(ProjectError::RemoteUnavailable)
        }

        async fn publish(
            &self,
            id: FlowId,
            _: &RoutineSourceSelector,
            _: RoutineSourcePair,
            action: AnnounceRoutineSourceAction,
        ) -> Result<RoutineSourcePublication, ProjectError> {
            self.calls.lock().unwrap().push((id, action.clone()));
            if self.fail_id == Some(id) {
                return Err(ProjectError::RemoteUnavailable);
            }
            if matches!(action, AnnounceRoutineSourceAction::Release) {
                if self.replace {
                    self.connection
                        .execute(
                            "UPDATE routine_source_retirements SET revision = revision + 1 WHERE routine_id = ?1",
                            (id.to_string(),),
                        )
                        .await
                        .unwrap();
                }
                Ok(match &self.outcome {
                    Some(answer) => RoutineSourcePublication::Answered(answer.clone()),
                    None => RoutineSourcePublication::Unreachable,
                })
            } else {
                Ok(RoutineSourcePublication::Answered(
                    RoutineSourceAnnounceOutcome::Acknowledged {
                        proof: self.proof.clone().unwrap(),
                    },
                ))
            }
        }
    }

    async fn owe(connection: &Connection, id: FlowId) {
        let receiver = machine(2).to_string();
        let binding = serde_json::to_string(&RoutineSourceSelector::Webhook {
            receiving_machine: receiver.clone(),
            source_id: "old".into(),
        })
        .unwrap();
        connection
            .execute(
                "INSERT INTO routine_source_retirements VALUES ('p', ?1, 'webhook', ?2, 'old', ?3, 1, 2)",
                (id.to_string(), receiver, binding),
            )
            .await
            .unwrap();
    }

    fn retirement_publisher(connection: &Connection) -> RetirementPublisher<'_> {
        RetirementPublisher {
            connection,
            authorized: Some(true),
            outcome: Some(RoutineSourceAnnounceOutcome::Released {
                pair: RoutineSourcePair {
                    generation: 1,
                    revision: 2,
                },
            }),
            proof: None,
            replace: false,
            fail_id: None,
            calls: Mutex::new(Vec::new()),
        }
    }

    #[tokio::test]
    async fn retirement_outcomes_and_authorization() {
        let (_dir, connection, id, _, _) = setup(None).await;
        let pair = RoutineSourcePair {
            generation: 1,
            revision: 2,
        };
        for outcome in [
            RoutineSourceAnnounceOutcome::Released { pair },
            RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::NotBound,
            },
            RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::StalePair,
            },
            RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::NotOwner,
            },
        ] {
            owe(&connection, id).await;
            let mut publisher = retirement_publisher(&connection);
            publisher.outcome = Some(outcome);
            assert!(
                settle_retirements(&connection, &publisher, id)
                    .await
                    .unwrap()
            );
        }
        owe(&connection, id).await;
        let mut publisher = retirement_publisher(&connection);
        publisher.outcome = None;
        assert!(
            !settle_retirements(&connection, &publisher, id)
                .await
                .unwrap()
        );
        publisher.outcome = Some(RoutineSourceAnnounceOutcome::Refused {
            reason: RoutineSourceAnnounceRefusal::SourceUnavailable,
        });
        assert!(
            !settle_retirements(&connection, &publisher, id)
                .await
                .unwrap()
        );
        publisher.authorized = None;
        assert!(
            !settle_retirements(&connection, &publisher, id)
                .await
                .unwrap()
        );
        publisher.calls.lock().unwrap().clear();
        publisher.authorized = Some(false);
        assert!(
            settle_retirements(&connection, &publisher, id)
                .await
                .unwrap()
        );
        assert!(publisher.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn retirement_blocks_activation_and_precedes_announcement() {
        let (_dir, connection, id, owner, proof) = setup(None).await;
        owe(&connection, id).await;
        let flow = FakeFlow {
            revision: 3,
            calls: Mutex::new(vec![]),
        };
        let mut publisher = retirement_publisher(&connection);
        publisher.proof = Some(proof);
        publisher.outcome = None;
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Unreachable
        ));
        publisher.calls.lock().unwrap().clear();
        publisher.outcome = Some(RoutineSourceAnnounceOutcome::Released {
            pair: RoutineSourcePair {
                generation: 1,
                revision: 2,
            },
        });
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Active
        ));
        let calls = publisher.calls.lock().unwrap();
        assert!(matches!(calls[0].1, AnnounceRoutineSourceAction::Release));
        assert!(matches!(calls[1].1, AnnounceRoutineSourceAction::Create));
    }

    #[tokio::test]
    async fn replaced_retirement_survives_and_retry_continues_after_error() {
        let (_dir, connection, id, _, _) = setup(None).await;
        owe(&connection, id).await;
        let mut publisher = retirement_publisher(&connection);
        publisher.replace = true;
        assert!(
            !settle_retirements(&connection, &publisher, id)
                .await
                .unwrap()
        );
        publisher.replace = false;
        let other = FlowId(Uuid::new_v4());
        owe(&connection, other).await;
        publisher.fail_id = Some(id);
        retry_retirements(&connection, &publisher).await.unwrap();
        assert!(
            publisher
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(called, _)| *called == other)
        );
        assert!(
            !settle_retirements(&connection, &publisher, id)
                .await
                .is_ok()
        );
        assert!(
            settle_retirements(&connection, &publisher, other)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn pending_retries_then_activates_and_active_is_noop() {
        let (_dir, connection, id, owner, proof) = setup(None).await;
        let flow = FakeFlow {
            revision: 3,
            calls: Mutex::new(vec![]),
        };
        let publisher = FakePublisher {
            answer: Mutex::new(None),
            calls: Mutex::new(0),
        };
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Unreachable
        ));
        assert_eq!(
            stored_state(&connection, id).await.0,
            RoutineTaskActivationState::AwaitingAcknowledgement {
                action: AnnounceRoutineSourceAction::Create,
                refusal: None,
            }
        );
        *publisher.answer.lock().unwrap() = Some(RoutineSourceAnnounceOutcome::Refused {
            reason: RoutineSourceAnnounceRefusal::SourceUnavailable,
        });
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Refused(_)
        ));
        assert_eq!(
            stored_state(&connection, id).await.0,
            RoutineTaskActivationState::AwaitingAcknowledgement {
                action: AnnounceRoutineSourceAction::Create,
                refusal: Some(RoutineSourceAnnounceRefusal::SourceUnavailable),
            }
        );
        *publisher.answer.lock().unwrap() = None;
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Unreachable
        ));
        assert_eq!(
            stored_state(&connection, id).await.0,
            RoutineTaskActivationState::AwaitingAcknowledgement {
                action: AnnounceRoutineSourceAction::Create,
                refusal: None,
            }
        );
        let mut wrong = proof.clone();
        wrong.pair.revision = 4;
        *publisher.answer.lock().unwrap() = Some(RoutineSourceAnnounceOutcome::Acknowledged { proof: wrong });
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Superseded
        ));
        let mut wrong = proof.clone();
        wrong.owner = machine(3);
        *publisher.answer.lock().unwrap() = Some(RoutineSourceAnnounceOutcome::Acknowledged { proof: wrong });
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Superseded
        ));
        let mut wrong = proof.clone();
        wrong.receiver = machine(3);
        *publisher.answer.lock().unwrap() = Some(RoutineSourceAnnounceOutcome::Acknowledged { proof: wrong });
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Superseded
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
        *publisher.answer.lock().unwrap() = Some(RoutineSourceAnnounceOutcome::Acknowledged { proof: proof.clone() });
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Active
        ));
        assert_eq!(*flow.calls.lock().unwrap(), ["flow", "trigger"]);
        assert_eq!(
            stored_state(&connection, id).await.0,
            RoutineTaskActivationState::Active
        );
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Active
        ));
        assert_eq!(*publisher.calls.lock().unwrap(), 7);
        let activating = serde_json::to_string(&RoutineTaskActivationState::Activating { proof }).unwrap();
        connection
            .execute(
                "UPDATE project_tasks SET source_activation = ?1 WHERE flow_id = ?2",
                (activating, id.to_string()),
            )
            .await
            .unwrap();
        flow.calls.lock().unwrap().clear();
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Active
        ));
        assert_eq!(*publisher.calls.lock().unwrap(), 7);
        assert_eq!(*flow.calls.lock().unwrap(), ["flow", "trigger"]);
    }

    struct ObservedFlow<'a> {
        connection: &'a Connection,
        proof: RoutineSourceAcknowledgement,
        revision: std::sync::atomic::AtomicI64,
        fail: std::sync::atomic::AtomicBool,
        calls: Mutex<Vec<&'static str>>,
    }

    impl ObservedFlow<'_> {
        async fn assert_activating(&self) {
            let mut rows = self
                .connection
                .query(
                    "SELECT source_activation FROM project_tasks WHERE flow_id = ?1",
                    (self.proof.routine_id.to_string(),),
                )
                .await
                .unwrap();
            let json: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
            let state: RoutineTaskActivationState = serde_json::from_str(&json).unwrap();
            assert_eq!(
                state,
                RoutineTaskActivationState::Activating {
                    proof: self.proof.clone()
                }
            );
        }
    }

    #[async_trait::async_trait]
    impl ActivationFlow for ObservedFlow<'_> {
        async fn revision(&self, _: FlowId) -> Result<i64, FlowError> {
            Ok(self.revision.load(std::sync::atomic::Ordering::SeqCst))
        }
        async fn enable_flow(&self, _: FlowId) -> Result<(), FlowError> {
            self.assert_activating().await;
            self.calls.lock().unwrap().push("flow");
            if self.fail.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(FlowError::DefinitionNotFound);
            }
            Ok(())
        }
        async fn enable_trigger(&self, _: FlowId, _: Uuid, _: i64) -> Result<(), ProjectError> {
            self.assert_activating().await;
            self.calls.lock().unwrap().push("trigger");
            Ok(())
        }
    }

    #[derive(Clone, Copy)]
    enum Race {
        None,
        Generation,
        Revision,
        Handoff,
        Binding,
    }

    struct ObservedPublisher<'a> {
        connection: &'a Connection,
        flow: &'a ObservedFlow<'a>,
        race: Race,
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ActivationPublisher for ObservedPublisher<'_> {
        async fn receiver_authorized(&self, _: &str) -> Result<bool, ProjectError> {
            Ok(true)
        }
        async fn publish(
            &self,
            id: FlowId,
            _: &RoutineSourceSelector,
            _: RoutineSourcePair,
            _: AnnounceRoutineSourceAction,
        ) -> Result<RoutineSourcePublication, ProjectError> {
            use std::sync::atomic::Ordering;
            use std::time::Duration;
            let handoff = tokio::time::timeout(Duration::from_secs(5), HANDOFF_LOCK.lock())
                .await
                .expect("publish must not hold handoff lock");
            let adopt = tokio::time::timeout(Duration::from_secs(5), ADOPT_LOCK.lock())
                .await
                .expect("publish must not hold adopt lock");
            drop(adopt);
            drop(handoff);
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.race {
                Race::Generation => {
                    self.connection
                        .execute(
                            "UPDATE project_tasks SET fence_generation = 2 WHERE flow_id = ?1",
                            (id.to_string(),),
                        )
                        .await
                        .unwrap();
                }
                Race::Revision => self.flow.revision.store(4, Ordering::SeqCst),
                Race::Handoff => {
                    self.connection
                        .execute(
                            "UPDATE project_tasks SET handoff_target = 'other' WHERE flow_id = ?1",
                            (id.to_string(),),
                        )
                        .await
                        .unwrap();
                }
                Race::Binding => {
                    let binding = serde_json::to_string(&RoutineSourceSelector::Webhook {
                        receiving_machine: self.flow.proof.receiver.to_string(),
                        source_id: "other".into(),
                    })
                    .unwrap();
                    self.connection
                        .execute(
                            "UPDATE project_tasks SET source_binding = ?1 WHERE flow_id = ?2",
                            (binding, id.to_string()),
                        )
                        .await
                        .unwrap();
                }
                Race::None => {}
            }
            Ok(RoutineSourcePublication::Answered(
                RoutineSourceAnnounceOutcome::Acknowledged {
                    proof: self.flow.proof.clone(),
                },
            ))
        }
    }

    fn observed_flow(connection: &Connection, proof: RoutineSourceAcknowledgement, fail: bool) -> ObservedFlow<'_> {
        ObservedFlow {
            connection,
            proof,
            revision: std::sync::atomic::AtomicI64::new(3),
            fail: std::sync::atomic::AtomicBool::new(fail),
            calls: Mutex::new(vec![]),
        }
    }

    async fn stored_state(connection: &Connection, id: FlowId) -> (RoutineTaskActivationState, Option<String>) {
        let mut rows = connection
            .query(
                "SELECT source_activation, adopt_state FROM project_tasks WHERE flow_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        (
            serde_json::from_str(&row.get::<String>(0).unwrap()).unwrap(),
            row.get(1).unwrap(),
        )
    }

    #[tokio::test]
    async fn stores_proof_before_enabling_and_finishes_prepared_adoption() {
        for adoption in [None, Some("prepared")] {
            let (_dir, connection, id, owner, proof) = setup(adoption).await;
            let flow = observed_flow(&connection, proof, false);
            let publisher = ObservedPublisher {
                connection: &connection,
                flow: &flow,
                race: Race::None,
                calls: 0.into(),
            };
            assert!(matches!(
                complete(&connection, &flow, &publisher, "p", id, &owner)
                    .await
                    .unwrap(),
                RoutineSourceActivation::Active
            ));
            assert_eq!(*flow.calls.lock().unwrap(), ["flow", "trigger"]);
            let (state, adopted) = stored_state(&connection, id).await;
            assert_eq!(state, RoutineTaskActivationState::Active);
            assert_eq!(adopted.as_deref(), adoption.map(|_| "done"));
        }
    }

    #[tokio::test]
    async fn failed_flow_enable_resumes_stored_proof_without_publish() {
        let (_dir, connection, id, owner, proof) = setup(None).await;
        let flow = observed_flow(&connection, proof.clone(), true);
        let publisher = ObservedPublisher {
            connection: &connection,
            flow: &flow,
            race: Race::None,
            calls: 0.into(),
        };
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner).await,
            Err(ProjectError::Flow(_))
        ));
        assert_eq!(
            stored_state(&connection, id).await.0,
            RoutineTaskActivationState::Activating { proof }
        );
        assert!(matches!(
            complete(&connection, &flow, &publisher, "p", id, &owner)
                .await
                .unwrap(),
            RoutineSourceActivation::Active
        ));
        assert_eq!(publisher.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(*flow.calls.lock().unwrap(), ["flow", "flow", "trigger"]);
    }

    #[tokio::test]
    async fn changes_during_publication_supersede_without_enabling() {
        for race in [Race::Generation, Race::Revision, Race::Handoff, Race::Binding] {
            let (_dir, connection, id, owner, proof) = setup(None).await;
            let flow = observed_flow(&connection, proof, false);
            let publisher = ObservedPublisher {
                connection: &connection,
                flow: &flow,
                race,
                calls: 0.into(),
            };
            assert!(matches!(
                complete(&connection, &flow, &publisher, "p", id, &owner)
                    .await
                    .unwrap(),
                RoutineSourceActivation::Superseded
            ));
            assert!(flow.calls.lock().unwrap().is_empty());
            assert!(matches!(
                stored_state(&connection, id).await.0,
                RoutineTaskActivationState::AwaitingAcknowledgement { .. }
            ));
        }
    }
}
