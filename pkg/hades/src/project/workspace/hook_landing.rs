use aves::bus::BusRpcContext;
use aves::coordination::{
    BlobHash, CoordinationExecutionId, ExecutionCancelled, ExecutionLanded, RecordHash, SignableMachineRecord,
};
use aves::flow::{FlowAppLandingContext, FlowExecutionId, FlowExecutionStatus, FlowId, LifecycleCorrelation};
use aves::machine::ContentRoot;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use jj_lib::object_id::ObjectId as _;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::hook::{YachWorkspaceHook, canonical_execution_blob_uri, evidence_error};
use super::hook_release::{cleanup_execution_workspace, validate_release_root};
use super::jj::JjLanding;
use super::record::{CaptureAbsentReason, DESCRIPTOR_FORMAT_VERSION, ExecutionEffectKind, LandingCapture, hex_id};
use super::setup::{SetupHook, run_setup};
use super::{
    AgentIdentity, DELETE_CHECKPOINT_SQL, JobRecord, JobRecordStore, LOAD_FINISHED_EVIDENCE_SQL, NodeCorrelation,
    RootAssemblyRecord, RootStore, WorkIdentity, WorkspaceError, WorkspaceIntent, WorkspaceOwnerKind, archive_landing,
    checkpoint_jj, commit_back, record_first_terminal_evidence,
};
use crate::project::delegation::{adopt_terminal, read_by_flow};
use crate::project::{
    LandingOutcome, ProjectBroadcast, ProjectSchemaSnapshot, read_active_schema_snapshot,
    scripts::read_resolved_scripts, types::ProjectError,
};
use crate::ticket::CaptureLandingInput;
use crate::utils::config::load_record_retention;
use crate::utils::database::open_local_db;

const SET_KNOWN_BASE_SQL: &str = include_str!("../queries/upsert_known_base.sql");

/// One landing decision; Project replies with its typed outcome.
pub(crate) struct ExecutionLandingRequest {
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) decision: LandingOutcome,
    pub(crate) commit_message: Option<String>,
    pub(crate) reply: oneshot::Sender<Result<(), WorkspaceError>>,
}

impl YachWorkspaceHook {
    async fn capture_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        ticket_stage: bool,
    ) -> LandingCapture {
        let Some(service) = self.tickets().and_then(ServiceReader::get) else {
            return LandingCapture::Absent {
                reason: CaptureAbsentReason::TicketServiceUnavailable,
            };
        };
        let capture = match service
            .capture_landing(CaptureLandingInput { flow_id, execution_id })
            .await
        {
            Ok(output) => match output.capture {
                Some(capture) => capture,
                None => {
                    return LandingCapture::Absent {
                        reason: CaptureAbsentReason::NoTicketAssociation,
                    };
                }
            },
            Err(_) => {
                return LandingCapture::Absent {
                    reason: CaptureAbsentReason::TicketCaptureFailed,
                };
            }
        };
        match (
            self.capture_project(&capture.project_id).await,
            serde_json::to_value(&capture.ticket),
        ) {
            (Ok((scripts, snapshot)), Ok(ticket_shape)) => LandingCapture::Captured {
                stage_ref: ticket_stage
                    .then(|| ["yach/", &capture.ticket_id.0, "/", &capture.stage_number.to_string()].concat()),
                project_id: Some(capture.project_id.clone()),
                ticket_id: Some(capture.ticket_id.0.clone()),
                stage_number: Some(capture.stage_number),
                schema_version_id: Some(snapshot.version_id),
                ticket_shape: Some(Box::new(ticket_shape)),
                scripts: scripts.map(Box::new),
                schemas: Box::new(snapshot.schemas),
                values: Box::new(serde_json::Value::Object(capture.values.into_iter().collect())),
            },
            _ => LandingCapture::Absent {
                reason: CaptureAbsentReason::ProjectCaptureFailed,
            },
        }
    }

    async fn capture_project(
        &self,
        project_id: &str,
    ) -> Result<(Option<serde_json::Value>, ProjectSchemaSnapshot), ProjectError> {
        let snapshot = read_active_schema_snapshot(self.config_dir(), project_id).await?;
        let scripts = read_resolved_scripts(self.config_dir(), project_id)
            .await?
            .map(serde_json::to_value)
            .transpose()?;
        Ok((scripts, snapshot))
    }

    /// Records first terminal evidence per execution, then hands publication and task decisions to Project.
    /// Never archives, discards, copies back, or writes a job record; the landing ceremony belongs to Project.
    pub(super) async fn landing_inner(&self, context: FlowAppLandingContext) -> Result<(), WorkspaceError> {
        let execution = context.execution;
        let Some(intent) = WorkspaceIntent::load(self.config_dir(), execution.flow_id).await? else {
            return Ok(());
        };
        if intent.is_gate_review() || intent.user_folder().is_some() {
            return Ok(());
        }
        let execution_id = execution.execution_id;
        let evidence = record_first_terminal_evidence(
            self.config_dir(),
            execution.flow_id,
            execution_id,
            &context.status,
            &context.correlations,
        )
        .await;
        if matches!(evidence, Err(WorkspaceError::FinishedEvidenceMismatch)) && context.correlations.is_empty() {
            let db = open_local_db(self.config_dir()).await?;
            let connection = connect_database(&db).await?;
            let mut rows = connection
                .query(LOAD_FINISHED_EVIDENCE_SQL, (execution_id.to_string(),))
                .await
                .map_err(evidence_error)?;
            let row = rows
                .next()
                .await
                .map_err(evidence_error)?
                .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
            let status: String = row.get(0).map_err(evidence_error)?;
            let flow: String = row.get(2).map_err(evidence_error)?;
            if status != serde_json::to_string(&context.status).map_err(evidence_error)?
                || flow != execution.flow_id.to_string()
            {
                return Err(WorkspaceError::FinishedEvidenceMismatch);
            }
        } else {
            evidence?;
        }
        super::landing::begin(self.config_dir(), execution.flow_id, execution_id).await?;
        if intent.controller.is_some() {
            let id = read_by_flow(self.config_dir(), execution.flow_id)
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
                .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
            adopt_terminal(self.config_dir(), id, execution.flow_id, execution_id)
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            self.delegated_results()
                .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                .send(id)
                .await
                .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
        }
        if intent
            .owner
            .as_ref()
            .is_some_and(|owner| owner.kind.lands_from_hook())
        {
            let decision = match context.status {
                FlowExecutionStatus::Succeeded => LandingOutcome::Accepted,
                _ => LandingOutcome::Discarded,
            };
            self.hand_off_landing(execution_id, decision).await?;
        }
        Ok(())
    }

    /// Sends one decision to Project and waits for its typed reply; a missing or dropped receiver is unavailable, never success.
    pub(super) async fn hand_off_landing(
        &self,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
    ) -> Result<(), WorkspaceError> {
        let Some(handoff) = self.landing_handoff() else {
            return Err(WorkspaceError::LandingHandoffUnavailable);
        };
        let (reply, response) = oneshot::channel();
        handoff
            .send(ExecutionLandingRequest {
                execution_id,
                decision,
                commit_message: None,
                reply,
            })
            .await
            .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
        response
            .await
            .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?
    }

    /// Runs the local landing ceremony, retaining each identity across retries.
    /// The retention setting is read only before the first discard; retries reuse the frozen deadline.
    pub(crate) async fn decide_landing(
        &self,
        bus: &BusRpcContext,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
        commit_message: Option<String>,
    ) -> Result<(), WorkspaceError> {
        let current = super::landing::read_row(self.config_dir(), execution_id)
            .await?
            .ok_or(WorkspaceError::LandingNotBegun)?;
        if current.decision.is_some_and(|fixed| fixed != decision) {
            return Err(WorkspaceError::LandingDecisionFrozen);
        }
        let discard = match decision {
            LandingOutcome::Discarded if current.decision.is_none() => {
                let days = load_record_retention(bus)
                    .await
                    .map_err(|error| WorkspaceError::RetentionSettings(Box::new(error)))?
                    .discarded_record_retention_days;
                Some(super::landing::FrozenDiscard::at_clock(days)?)
            }
            _ => None,
        };
        let row = super::landing::decide(self.config_dir(), execution_id, decision, discard).await?;
        if decision == LandingOutcome::Discarded && row.discard_retention_deadline.is_none() {
            return Err(WorkspaceError::LandingIncomplete);
        }
        let flow_uuid =
            uuid::Uuid::parse_str(&row.flow_id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let flow_id = FlowId(flow_uuid);
        if row.phase == "done" {
            return match JobRecordStore::new(self.config_dir())
                .read_landing(flow_id, execution_id)
                .await?
            {
                crate::project::ProjectLandingState::Landed { .. } => Ok(()),
                _ => Err(WorkspaceError::LandingIncomplete),
            };
        }
        let intent = WorkspaceIntent::load(self.config_dir(), flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        let ticket_stage = intent
            .owner
            .as_ref()
            .is_some_and(|owner| owner.kind == WorkspaceOwnerKind::TicketStage);
        let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
        if frozen.capture.is_none() {
            let capture = self
                .capture_landing(flow_id, execution_id, ticket_stage)
                .await;
            if ticket_stage
                && !(intent.controller.is_some() && decision == LandingOutcome::Discarded)
                && matches!(capture, LandingCapture::Absent { .. })
            {
                return Err(WorkspaceError::LandingIncomplete);
            }
            super::landing::freeze_capture(self.config_dir(), execution_id, &capture).await?;
        }
        let root = RootStore::new(self.config_dir())
            .load_execution(flow_id, execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        validate_release_root(&root.mount_point, &root).await?;
        let identity = if decision == LandingOutcome::Discarded {
            None
        } else {
            Some(match &row.identity {
                Some(json) => super::landing::decode_identity(json)?,
                None => {
                    // A workspace removed after its commits were lost stays lost; never retried as a new failure.
                    if let Err(error) = tokio::fs::symlink_metadata(&root.mount_point).await
                        && error.kind() == std::io::ErrorKind::NotFound
                    {
                        return Err(WorkspaceError::BackingObjectsMissing(Box::new(error)));
                    }
                    let settings = self.settings().clone();
                    let mount = root.mount_point.clone();
                    let message = self
                        .commit_message(flow_id, execution_id, commit_message)
                        .await;
                    let runtime = Handle::current();
                    let identity = tokio::task::spawn_blocking(move || {
                        runtime.block_on(checkpoint_jj(&settings, &mount, message.as_deref()))
                    })
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)?;
                    // Lost commits can never land: free the workspace now rather than keep it forever.
                    if let Err(WorkspaceError::BackingObjectsMissing(_)) = &identity
                        && let Err(error) = cleanup_execution_workspace(&root).await
                    {
                        tracing::warn!(%execution_id, %error, "lost workspace cleanup deferred");
                    }
                    let identity = identity?;
                    super::landing::set_identity(self.config_dir(), execution_id, &identity).await?;
                    let frozen = super::landing::read_row(self.config_dir(), execution_id)
                        .await?
                        .ok_or(WorkspaceError::LandingNotBegun)?;
                    super::landing::decode_identity(
                        frozen
                            .identity
                            .as_deref()
                            .ok_or(WorkspaceError::LandingIncomplete)?,
                    )?
                }
            })
        };
        if let Some(identity) = &identity
            && row.phase == "decided"
        {
            archive_landing(
                &root.mount_point,
                self.config_dir(),
                &execution_id.to_string(),
                identity,
            )
            .await?;
            super::landing::record_archive(self.config_dir(), execution_id, identity).await?;
            let archived = super::landing::read_row(self.config_dir(), execution_id)
                .await?
                .ok_or(WorkspaceError::LandingNotBegun)?;
            if archived.phase != "archived" {
                return Err(WorkspaceError::LandingIncomplete);
            }
        }
        let phase = super::landing::read_row(self.config_dir(), execution_id)
            .await?
            .ok_or(WorkspaceError::LandingNotBegun)?
            .phase;
        // Landing commands run once the work is captured, so they can never change what lands; failures only log.
        if phase != "local_ref_done"
            && let Some(project_id) = &intent.project_id
            && tokio::fs::symlink_metadata(&root.mount_point).await.is_ok()
            && let Err(error) = run_setup(
                self.config_dir(),
                &project_id.0,
                &root.project_root,
                &root.mount_point,
                SetupHook::Landing,
            )
            .await
        {
            tracing::warn!(%execution_id, %error, "workspace landing commands failed");
        }
        self.prepare_record(bus, flow_id, execution_id, root.clone(), identity.as_ref())
            .await?;
        if phase != "local_ref_done" {
            self.apply_landing_disposition(flow_id, execution_id, decision, ticket_stage, &root)
                .await?;
            super::landing::advance(self.config_dir(), execution_id, decision, false).await?;
        }
        let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
        let record = frozen.record.ok_or(WorkspaceError::LandingIncomplete)?;
        JobRecordStore::new(self.config_dir())
            .freeze_landing_result(&record)
            .await?;
        if let (Some(project_id), Some(identity)) = (&intent.project_id, &identity) {
            let db = open_local_db(self.config_dir()).await?;
            connect_database(&db)
                .await?
                .execute(SET_KNOWN_BASE_SQL, (project_id.0.as_str(), identity.commit_id.hex()))
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        }
        super::landing::advance(self.config_dir(), execution_id, decision, true).await?;
        if intent.controller.is_none() && decision == LandingOutcome::Accepted {
            let result = async {
                let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
                let published = frozen
                    .descriptor
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                if matches!(frozen.capture, Some(LandingCapture::Captured { .. }))
                    && let Err(error) = self
                        .sign_and_submit_verification_report(&record, &published)
                        .await
                {
                    tracing::warn!(%error, "verification-report submission deferred");
                }
                let ContentRoot::Raw(hash) = &published.root else {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                };
                let blob_uri = canonical_execution_blob_uri(hash.as_bytes());
                let landed = ExecutionLanded {
                    execution_id: CoordinationExecutionId(execution_id),
                    blob_uri,
                    blob_hash: BlobHash(*hash.as_bytes()),
                    decoding_schema_version: published.format_version,
                };
                self.sign_and_submit_effect(
                    execution_id,
                    ExecutionEffectKind::Landed,
                    SignableMachineRecord::ExecutionLanded(landed),
                )
                .await
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(%error, "execution-landed chain effect deferred");
            }
        } else if intent.controller.is_none() && decision == LandingOutcome::Discarded {
            let result = async {
                let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
                let published = frozen
                    .descriptor
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                let discarded_at = row.discarded_at.ok_or(WorkspaceError::LandingIncomplete)?;
                let expires_at = row
                    .discard_retention_deadline
                    .ok_or(WorkspaceError::LandingIncomplete)?;
                let ContentRoot::Raw(hash) = published.root else {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                };
                let cancelled = ExecutionCancelled {
                    execution_id: CoordinationExecutionId(execution_id),
                    record_hash: RecordHash(*hash.as_bytes()),
                    discarded_at: u64::try_from(discarded_at).map_err(|_| WorkspaceError::LandingIncomplete)?,
                    expires_at: u64::try_from(expires_at).map_err(|_| WorkspaceError::LandingIncomplete)?,
                };
                self.sign_and_submit_effect(
                    execution_id,
                    ExecutionEffectKind::Cancelled,
                    SignableMachineRecord::ExecutionCancelled(cancelled),
                )
                .await
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(%error, "execution-cancelled chain effect deferred");
            }
        }
        if let (Some(project_id), Some(broadcasts)) = (intent.project_id, self.project_broadcasts()) {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project_id.0,
                })
                .await;
        }
        Ok(())
    }

    async fn apply_landing_disposition(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
        ticket_stage: bool,
        root: &RootAssemblyRecord,
    ) -> Result<(), WorkspaceError> {
        match decision {
            LandingOutcome::Accepted => {
                let transfer_store = tokio::fs::canonicalize(crate::project::transfer::store_path(self.config_dir()))
                    .await
                    .ok();
                let session_only = transfer_store.as_ref() == Some(&root.project_root);
                if !session_only {
                    let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
                    match frozen.capture {
                        Some(LandingCapture::Captured {
                            stage_ref: Some(stage_ref),
                            ..
                        }) => {
                            commit_back(
                                self.config_dir(),
                                self.settings(),
                                &root.project_root,
                                &[execution_id],
                                Some(&stage_ref),
                            )
                            .await?;
                        }
                        _ if ticket_stage => return Err(WorkspaceError::LandingIncomplete),
                        _ => {
                            commit_back(
                                self.config_dir(),
                                self.settings(),
                                &root.project_root,
                                &[execution_id],
                                None,
                            )
                            .await?;
                        }
                    }
                }
            }
            LandingOutcome::Discarded => {
                cleanup_execution_workspace(root).await?;
                let db = open_local_db(self.config_dir()).await?;
                connect_database(&db)
                    .await?
                    .execute(DELETE_CHECKPOINT_SQL, (execution_id.to_string(),))
                    .await
                    .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            }
        }
        Ok(())
    }

    async fn prepare_record(
        &self,
        bus: &BusRpcContext,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        root: RootAssemblyRecord,
        identity: Option<&JjLanding>,
    ) -> Result<(), WorkspaceError> {
        let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
        if frozen.record.is_none() {
            let capture = frozen.capture.ok_or(WorkspaceError::LandingIncomplete)?;
            let record = self
                .build_record(flow_id, execution_id, root, identity, capture)
                .await?;
            super::landing::freeze_record(self.config_dir(), execution_id, &record).await?;
        }
        let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
        let record = frozen.record.ok_or(WorkspaceError::LandingIncomplete)?;
        if record.flow_id != flow_id || record.execution_id != execution_id {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let records = JobRecordStore::new(self.config_dir());
        records.land(&record).await?;
        if frozen.descriptor.is_none() {
            let filename = [hex_id(&execution_id.to_string()).as_str(), ".parquet"].concat();
            let path = self.config_dir().join("job_records").join(filename);
            // Only the local Machine identity is currently established as an authorized recipient.
            // Peer admission alone is not a same-user authorization decision.
            let recipient = dispatch_read_machine_status(bus, ReadMachineStatusInput {})
                .await
                .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?
                .status
                .transport_identity;
            let published = super::publish::publish_prepared_record(
                self.config_dir(),
                bus,
                execution_id,
                DESCRIPTOR_FORMAT_VERSION,
                &path,
                vec![recipient.clone()],
            )
            .await?;
            if !published
                .envelopes
                .iter()
                .any(|envelope| envelope.recipient == recipient)
            {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
            super::landing::freeze_descriptor(self.config_dir(), execution_id, &published).await?;
            let stored = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
            if stored.descriptor.as_ref() != Some(&published) {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
        } else if frozen.descriptor.as_ref().is_some_and(|descriptor| {
            descriptor.execution_id != execution_id || descriptor.format_version != DESCRIPTOR_FORMAT_VERSION
        }) {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        Ok(())
    }

    async fn build_record(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        root: RootAssemblyRecord,
        identity: Option<&JjLanding>,
        capture: LandingCapture,
    ) -> Result<JobRecord, WorkspaceError> {
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LOAD_FINISHED_EVIDENCE_SQL, (execution_id.to_string(),))
            .await
            .map_err(evidence_error)?;
        let row = rows
            .next()
            .await
            .map_err(evidence_error)?
            .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
        if row.get::<String>(2).map_err(evidence_error)? != flow_id.to_string() {
            return Err(WorkspaceError::FinishedEvidenceMismatch);
        }
        let outcome = serde_json::from_str(&row.get::<String>(0).map_err(evidence_error)?).map_err(evidence_error)?;
        let correlations: Vec<LifecycleCorrelation> =
            serde_json::from_str(&row.get::<String>(1).map_err(evidence_error)?).map_err(evidence_error)?;
        if correlations
            .iter()
            .any(|item| item.flow_id != flow_id || item.flow_execution_id != execution_id)
        {
            return Err(WorkspaceError::FinishedEvidenceMismatch);
        }
        let nodes: Vec<NodeCorrelation> = correlations
            .into_iter()
            .map(|item| NodeCorrelation {
                flow_node_id: item.flow_node_id,
                node_execution_id: item.node_execution_id,
            })
            .collect();
        let intent = WorkspaceIntent::load(self.config_dir(), flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        let agents = intent
            .agent_identity
            .map(|agent| {
                vec![AgentIdentity {
                    provider: agent.provider,
                    agent: agent.agent,
                    nodes: Vec::new(),
                }]
            })
            .unwrap_or_default();
        let work = identity.map(|identity| WorkIdentity {
            logical: identity.change_id.hex(),
            state: identity.commit_id.hex(),
            physical: execution_id.to_string(),
        });
        Ok(JobRecord {
            execution_id,
            flow_id,
            outcome,
            agent_identity_available: !agents.is_empty(),
            agents,
            node_correlations: nodes,
            scope: root.scope.clone(),
            root,
            work,
            capture,
        })
    }
}
