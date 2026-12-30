use std::path::Path;

use aves::bus::BusRpcContext;
use aves::coordination::{BlobHash, CoordinationExecutionId, RecordHash};
use aves::flow::{FlowAppLandingContext, FlowExecutionId, FlowExecutionStatus, FlowId, LifecycleCorrelation};
use aves::machine::ContentRoot;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use jj_lib::backend::CommitId;
use jj_lib::gpg_signing::{GpgBackend, GpgsmBackend};
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::settings::UserSettings;
use jj_lib::signing::SigningBackend;
use jj_lib::ssh_signing::SshBackend;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::hook::{YachWorkspaceHook, canonical_execution_blob_uri, evidence_error};
use super::hook_release::{cleanup_execution_workspace, validate_release_root, verify_phase_tip};
use super::jj::{JjLanding, load_workspace_for_landing};
use super::landing_worker::LandingWork;
use super::record::{CaptureAbsentReason, DESCRIPTOR_FORMAT_VERSION, ExecutionEffectKind, LandingCapture, hex_id};
use super::setup::{SetupHook, run_setup, sign_commits};
use super::task_capture::{read_close, read_head, write_close};
use super::{
    AgentIdentity, DELETE_CHECKPOINT_SQL, JobRecord, JobRecordStore, LOAD_FINISHED_EVIDENCE_SQL, NodeCorrelation,
    RootAssemblyRecord, RootStore, WorkIdentity, WorkspaceError, WorkspaceIntent, WorkspaceOwnerKind, archive_landing,
    checkpoint_jj, commit_back, record_first_terminal_evidence,
};
use crate::coordination::{ExecutionCancelled, ExecutionLanded, SignableMachineRecord};
use crate::project::delegation::{adopt_terminal, find_by_execution, read, read_by_flow};
use crate::project::types::created_at;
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
            self.landing_handoff()
                .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                .send(LandingWork::Publication(id))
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
            .send(LandingWork::Landing(ExecutionLandingRequest {
                execution_id,
                decision,
                commit_message: None,
                reply,
            }))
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
        let delegated = if intent.controller.is_none()
            && let Some(materialization) = find_by_execution(self.config_dir(), execution_id)
                .await
                .map_err(evidence_error)?
        {
            let record = read(self.config_dir(), materialization.id)
                .await
                .map_err(evidence_error)?
                .ok_or(WorkspaceError::LandingIncomplete)?;
            if record.execution_id != Some(execution_id) || record.manifest.flow_id != flow_id {
                return Err(WorkspaceError::JobRecordExecutionMismatch);
            }
            if decision == LandingOutcome::Accepted
                && (materialization.local_materialization_phase != "ready" || record.result.is_none())
            {
                return Err(WorkspaceError::LandingIncomplete);
            }
            Some(record)
        } else {
            None
        };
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
                    let remote_capture = delegated
                        .as_ref()
                        .and_then(|record| record.result.as_ref())
                        .and_then(|result| result.task_capture.as_ref());
                    let head = if let Some(capture) = remote_capture {
                        let result = delegated
                            .as_ref()
                            .and_then(|record| record.result.as_ref())
                            .ok_or(WorkspaceError::LandingIncomplete)?;
                        let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
                        if capture.head != result.commit
                            || !matches!(frozen.capture,
                            Some(LandingCapture::Captured { ticket_id: Some(ref ticket), stage_number: Some(stage), .. })
                                if ticket == &capture.ticket_id && stage == capture.stage_number)
                        {
                            return Err(WorkspaceError::LandingIncomplete);
                        }
                        close_delegated_capture(self.config_dir(), execution_id, Some(&capture.head)).await?
                    } else if delegated.is_some() {
                        close_delegated_capture(self.config_dir(), execution_id, None).await?
                    } else {
                        close_capture(self.config_dir(), execution_id).await?
                    };
                    let settings = self.settings().clone();
                    let mount = root.mount_point.clone();
                    // Only a returned delegated capture is a delivery tree. Local captures
                    // are attribution evidence and may omit changes in the actual workspace.
                    let returned = delegated
                        .as_ref()
                        .filter(|_| remote_capture.is_some())
                        .zip(head)
                        .map(|(record, head)| (record.manifest.base_commit.clone(), head));
                    let message = self
                        .commit_message(flow_id, execution_id, commit_message, root.phase_branch.is_some())
                        .await;
                    let sign = sign_commits(&root.project_root).await?;
                    let runtime = Handle::current();
                    let git_root = root.clone();
                    let identity = tokio::task::spawn_blocking(move || {
                        runtime.block_on(async {
                            if git_root.phase_branch.is_some() {
                                return git_landing(&git_root, sign, message.as_deref());
                            }
                            match returned {
                                Some((base, head)) => {
                                    build_capture_landing(&settings, &mount, &base, &head, message.as_deref()).await
                                }
                                None => checkpoint_jj(&settings, &mount, message.as_deref()).await,
                            }
                        })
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
        if decision == LandingOutcome::Accepted && ticket_stage && intent.controller.is_none() {
            let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
            if let Some(LandingCapture::Captured {
                ticket_id: Some(ticket),
                stage_number: Some(stage),
                ..
            }) = frozen.capture
            {
                let delegated_capture = if let Some(record) = &delegated {
                    let capture = record
                        .result
                        .as_ref()
                        .and_then(|result| result.task_capture.as_ref());
                    let head = capture.map(|capture| capture.head.as_str());
                    close_delegated_capture(self.config_dir(), execution_id, head).await?;
                    let valid_head = capture
                        .filter(|capture| capture.ticket_id == ticket && capture.stage_number == stage)
                        .map(|capture| capture.head.as_str());
                    Some((record.manifest.base_commit.as_str(), valid_head))
                } else {
                    close_capture(self.config_dir(), execution_id).await?;
                    None
                };
                let archive = self
                    .config_dir()
                    .join("work")
                    .join(execution_id.to_string());
                let mount = if root.mount_point.join(".jj").exists() {
                    &root.mount_point
                } else {
                    &archive
                };
                super::landing::stage_capture_patches(
                    self.config_dir(),
                    self.settings(),
                    mount,
                    super::landing::PatchCaptureIdentity {
                        ticket: &ticket,
                        stage,
                        execution: execution_id,
                        base: delegated_capture.map_or(root.commit_id.as_str(), |(base, _)| base),
                        delegated_head: delegated_capture.map(|(_, head)| head),
                    },
                )
                .await?;
                let accepted = identity
                    .as_ref()
                    .ok_or(WorkspaceError::LandingIncomplete)?
                    .commit_id()
                    .hex();
                super::landing::stage_accepted_tree(
                    self.config_dir(),
                    self.settings(),
                    mount,
                    &ticket,
                    stage,
                    execution_id,
                    &accepted,
                )
                .await?;
            }
        }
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
                .execute(SET_KNOWN_BASE_SQL, (project_id.0.as_str(), identity.commit_id().hex()))
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        }
        super::landing::advance(self.config_dir(), execution_id, decision, true).await?;
        if let LandingCapture::Captured {
            ticket_id: Some(ticket),
            ..
        } = &record.capture
        {
            self.notify_ticket_evidence(ticket).await;
        }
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
                if root.phase_branch.is_some() {
                    let identity = super::landing::read_row(self.config_dir(), execution_id)
                        .await?
                        .and_then(|row| row.identity)
                        .ok_or(WorkspaceError::LandingIncomplete)?;
                    let identity = super::landing::decode_identity(&identity)?;
                    if !matches!(identity, JjLanding::Git { .. }) {
                        return Err(WorkspaceError::CommitBackIdentityMismatch);
                    }
                    verify_phase_tip(root, &identity.commit_id().hex()).await?;
                }
                let transfer_store = tokio::fs::canonicalize(crate::project::transfer::store_path(self.config_dir()))
                    .await
                    .ok();
                let session_only = transfer_store.as_ref() == Some(&root.project_root);
                if !session_only {
                    let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
                    match frozen.capture {
                        Some(LandingCapture::Captured {
                            stage_ref: Some(stage_ref),
                            ticket_id,
                            stage_number,
                            ..
                        }) => {
                            if root.phase_branch.is_none() {
                                commit_back(
                                    self.config_dir(),
                                    self.settings(),
                                    &root.project_root,
                                    &[execution_id],
                                    Some(&stage_ref),
                                )
                                .await?;
                            }
                            if let (Some(ticket_id), Some(stage_number)) = (ticket_id, stage_number) {
                                let db = open_local_db(self.config_dir()).await?;
                                let connection = connect_database(&db).await?;
                                let execution = execution_id.to_string();
                                let head = match read_close(&connection, &execution)
                                    .await
                                    .map_err(evidence_error)?
                                {
                                    Some(head) => head,
                                    None => {
                                        // A landing frozen before capture support must keep its original identity.
                                        let now = created_at().map_err(|_| WorkspaceError::RetentionClock)?;
                                        write_close(&connection, &execution, None, now)
                                            .await
                                            .map_err(evidence_error)?;
                                        read_close(&connection, &execution)
                                            .await
                                            .map_err(evidence_error)?
                                            .ok_or(WorkspaceError::LandingIncomplete)?
                                    }
                                };
                                let identity = super::landing::read_row(self.config_dir(), execution_id)
                                    .await?
                                    .and_then(|row| row.identity)
                                    .ok_or(WorkspaceError::LandingIncomplete)?;
                                let identity = super::landing::decode_identity(&identity)?;
                                let base = if head.is_some() {
                                    match find_by_execution(self.config_dir(), execution_id)
                                        .await
                                        .map_err(evidence_error)?
                                    {
                                        Some(materialization)
                                            if materialization.local_materialization_phase == "ready" =>
                                        {
                                            read(self.config_dir(), materialization.id)
                                                .await
                                                .map_err(evidence_error)?
                                                .ok_or(WorkspaceError::LandingIncomplete)?
                                                .manifest
                                                .base_commit
                                        }
                                        _ => root.commit_id.clone(),
                                    }
                                } else {
                                    root.commit_id.clone()
                                };
                                super::landing::associate_capture(
                                    &connection,
                                    &ticket_id,
                                    stage_number,
                                    execution_id,
                                    &identity.commit_id().hex(),
                                    head.as_deref(),
                                    &base,
                                )
                                .await?;
                            }
                        }
                        _ if ticket_stage => return Err(WorkspaceError::LandingIncomplete),
                        _ => {
                            if root.phase_branch.is_none() {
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
            logical: match identity {
                JjLanding::Jj { change_id, .. } => change_id.hex(),
                JjLanding::Git { commit_id } => commit_id.hex(),
            },
            state: identity.commit_id().hex(),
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

/// Capture eligible working-tree changes on top of the execution branch's current tip.
/// The commit carries the user's own Git identity and, when `sign` is set, their Git-configured signature.
fn git_landing(root: &RootAssemblyRecord, sign: bool, message: Option<&str>) -> Result<JjLanding, WorkspaceError> {
    let repo = gix::open(&root.mount_point).map_err(evidence_error)?;
    let name = [
        "refs/heads/",
        root.phase_branch
            .as_deref()
            .ok_or(WorkspaceError::LandingIncomplete)?,
    ]
    .concat();
    if repo
        .head_name()
        .map_err(evidence_error)?
        .is_none_or(|head| head.as_bstr() != name.as_str())
    {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    let reference = repo.find_reference(name.as_str()).map_err(evidence_error)?;
    let tip = reference
        .try_id()
        .ok_or(WorkspaceError::LandingIncomplete)?
        .detach();
    if repo.head_id().map_err(evidence_error)?.detach() != tip {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    let (tip_tree, tree_id) = working_tree(&repo, root, tip)?;
    commit_landing(&repo, name, tip, tip_tree, tree_id, sign, message)
}

/// Git-only preview uses the same eligible paths as landing but never creates a commit or updates a ref.
pub(super) fn live_git_tree(root: &RootAssemblyRecord) -> Result<gix::ObjectId, WorkspaceError> {
    let repo = gix::open::Options::isolated()
        .open(&root.mount_point)
        .map_err(evidence_error)?;
    if repo.common_dir().canonicalize().map_err(evidence_error)? != root.project_root.join(".git")
        || repo
            .config_snapshot()
            .plumbing()
            .sections_by_name("filter")
            .is_some()
    {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    let tip = repo.head_id().map_err(evidence_error)?.detach();
    working_tree(&repo, root, tip).map(|(_, tree)| tree)
}

fn working_tree(
    repo: &gix::Repository,
    root: &RootAssemblyRecord,
    tip: gix::ObjectId,
) -> Result<(gix::ObjectId, gix::ObjectId), WorkspaceError> {
    use gix::index::entry::Flags;
    use gix::object::tree::EntryKind;

    let index = repo.index().map_err(evidence_error)?;
    let status = repo
        .status(gix::progress::Discard)
        .map_err(evidence_error)?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .index_worktree_submodules(None)
        .into_iter(Vec::new())
        .map_err(evidence_error)?;
    let tip_tree = repo
        .find_commit(tip)
        .map_err(evidence_error)?
        .tree_id()
        .map_err(evidence_error)?
        .detach();
    let mut tree = repo.edit_tree(tip_tree).map_err(evidence_error)?;
    for item in status {
        let item = item.map_err(evidence_error)?;
        let bytes: &[u8] = item.location().as_ref();
        let path = std::str::from_utf8(bytes).map_err(evidence_error)?;
        let relative = Path::new(path);
        if relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
            || (!root.scope.is_empty() && !root.scope.iter().any(|scope| relative.starts_with(scope)))
            || index.entries().iter().any(|entry| {
                let indexed_path: &[u8] = entry.path(&index).as_ref();
                indexed_path == bytes && entry.flags.contains(Flags::SKIP_WORKTREE)
            })
        {
            continue;
        }
        let full = root.mount_point.join(relative);
        if let Some(parent) = full.parent() {
            match std::fs::canonicalize(parent) {
                Ok(parent) if parent.starts_with(&root.mount_point) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(WorkspaceError::JobRecordPathInvalid),
            }
        }
        match std::fs::symlink_metadata(&full) {
            #[cfg(unix)]
            Ok(metadata) if metadata.file_type().is_symlink() => {
                use std::os::unix::ffi::OsStrExt;
                let target = std::fs::read_link(&full).map_err(evidence_error)?;
                let blob = repo
                    .write_blob(target.as_os_str().as_bytes())
                    .map_err(evidence_error)?
                    .detach();
                tree.upsert(path, EntryKind::Link, blob)
                    .map_err(evidence_error)?;
            }
            Ok(metadata) if metadata.is_file() => {
                let data = std::fs::read(&full).map_err(evidence_error)?;
                let blob = repo.write_blob(data).map_err(evidence_error)?.detach();
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = false;
                let kind = if executable {
                    EntryKind::BlobExecutable
                } else {
                    EntryKind::Blob
                };
                tree.upsert(path, kind, blob).map_err(evidence_error)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tree.remove_leaf(path).map_err(evidence_error)?;
            }
            Ok(_) => return Err(WorkspaceError::LandingIncomplete),
            Err(error) => return Err(evidence_error(error)),
        }
    }
    let tree_id = tree.write().map_err(evidence_error)?.detach();
    Ok((tip_tree, tree_id))
}

fn commit_landing(
    repo: &gix::Repository,
    name: String,
    tip: gix::ObjectId,
    tip_tree: gix::ObjectId,
    tree_id: gix::ObjectId,
    sign: bool,
    message: Option<&str>,
) -> Result<JjLanding, WorkspaceError> {
    use gix::refs::{Target, transaction::PreviousValue};

    let tip = if tree_id == tip_tree {
        tip
    } else {
        let committer: gix::actor::Signature = repo
            .committer()
            .ok_or(WorkspaceError::CommitIdentityMissing)?
            .map_err(evidence_error)?
            .into();
        let author: gix::actor::Signature = repo
            .author()
            .ok_or(WorkspaceError::CommitIdentityMissing)?
            .map_err(evidence_error)?
            .into();
        let mut commit = gix::objs::Commit {
            tree: tree_id,
            parents: [tip].into_iter().collect(),
            author,
            committer,
            encoding: None,
            message: message.unwrap_or_default().into(),
            extra_headers: Vec::new(),
        };
        if sign {
            let mut payload = Vec::new();
            gix::objs::WriteTo::write_to(&commit, &mut payload).map_err(evidence_error)?;
            let signature = git_signer(repo)
                .sign(&payload, None)
                .map_err(|error| WorkspaceError::CommitSigningFailed(Box::new(error)))?;
            let signature = signature.trim_ascii_end().to_vec();
            commit
                .extra_headers
                .push(("gpgsig".into(), signature.into()));
        }
        let commit = repo.write_object(commit).map_err(evidence_error)?.detach();
        repo.reference(
            name.as_str(),
            commit,
            PreviousValue::MustExistAndMatch(Target::Object(tip)),
            "landing",
        )
        .map_err(evidence_error)?;
        commit
    };
    Ok(JjLanding::Git {
        commit_id: CommitId::try_from_hex(tip.to_string()).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?,
    })
}

/// The signer Git itself would use: `gpg.format`, its program and `user.signingKey` from the user's Git config.
fn git_signer(repo: &gix::Repository) -> Box<dyn SigningBackend> {
    let config = repo.config_snapshot();
    let value = |key: &str| config.string(key).map(|value| value.to_string());
    let key = value("user.signingKey").map(|key| {
        let key = key.strip_prefix("key::").map_or(key.clone(), str::to_owned);
        match (key.strip_prefix("~/"), std::env::home_dir()) {
            (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
            _ => key,
        }
    });
    match value("gpg.format").as_deref() {
        Some("ssh") => Box::new(SshBackend::new(
            value("gpg.ssh.program")
                .unwrap_or_else(|| "ssh-keygen".into())
                .into(),
            None,
            None,
            key.map(Into::into),
        )),
        Some("x509") => Box::new(GpgsmBackend::new(
            value("gpg.x509.program")
                .unwrap_or_else(|| "gpgsm".into())
                .into(),
            false,
            key.unwrap_or_default(),
        )),
        _ => Box::new(GpgBackend::new(
            value("gpg.openpgp.program")
                .or_else(|| value("gpg.program"))
                .unwrap_or_else(|| "gpg".into())
                .into(),
            false,
            key.or_else(|| value("user.email")).unwrap_or_default(),
        )),
    }
}

async fn close_capture(config_dir: &Path, execution_id: FlowExecutionId) -> Result<Option<String>, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let execution = execution_id.to_string();
    if let Some(head) = read_close(&connection, &execution)
        .await
        .map_err(evidence_error)?
    {
        return Ok(head);
    }
    let head = read_head(&connection, &execution)
        .await
        .map_err(evidence_error)?;
    let now = created_at().map_err(|_| WorkspaceError::RetentionClock)?;
    write_close(&connection, &execution, head.as_deref(), now)
        .await
        .map_err(evidence_error)?;
    read_close(&connection, &execution)
        .await
        .map_err(evidence_error)?
        .ok_or(WorkspaceError::LandingIncomplete)
}

async fn close_delegated_capture(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    head: Option<&str>,
) -> Result<Option<String>, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let execution = execution_id.to_string();
    let now = created_at().map_err(|_| WorkspaceError::RetentionClock)?;
    write_close(&connection, &execution, head, now)
        .await
        .map_err(evidence_error)?;
    let closed = read_close(&connection, &execution)
        .await
        .map_err(evidence_error)?
        .ok_or(WorkspaceError::LandingIncomplete)?;
    if closed.as_deref() != head {
        return Err(WorkspaceError::LandingIncomplete);
    }
    Ok(closed)
}

pub(super) async fn build_capture_landing(
    settings: &UserSettings,
    mount: &Path,
    base: &str,
    head: &str,
    message: Option<&str>,
) -> Result<JjLanding, WorkspaceError> {
    let base = CommitId::try_from_hex(base).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let head = CommitId::try_from_hex(head).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let (_, repo) = load_workspace_for_landing(settings, mount).await?;
    let captured = repo
        .store()
        .get_commit_async(&head)
        .await
        .map_err(evidence_error)?;
    if !repo
        .index()
        .is_ancestor(&base, &head)
        .await
        .map_err(|_| WorkspaceError::LandingIncomplete)?
    {
        return Err(WorkspaceError::LandingIncomplete);
    }
    let mut tx = repo.start_transaction();
    let commit = tx
        .repo_mut()
        .new_commit(vec![base], captured.tree())
        .set_description(message.unwrap_or_default())
        .write()
        .await
        .map_err(evidence_error)?;
    tx.repo_mut()
        .rebase_descendants()
        .await
        .map_err(evidence_error)?;
    tx.commit("build task capture landing")
        .await
        .map_err(evidence_error)?;
    Ok(JjLanding::Jj {
        change_id: commit.change_id().clone(),
        commit_id: commit.id().clone(),
    })
}

#[cfg(test)]
mod capture_landing_tests {
    use aves::flow::FlowExecutionId;
    use aves::utils::database::connect_database;
    use jj_lib::backend::CommitId;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::object_id::ObjectId as _;
    use jj_lib::settings::UserSettings;
    use uuid::Uuid;

    use super::{build_capture_landing, close_capture, close_delegated_capture, git_landing};
    use crate::project::workspace::RootStore;
    use crate::project::workspace::jj::takeoff;
    use crate::project::workspace::task_capture::{CaptureIdentity, capture_files, write_close};
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    #[test]
    fn git_landing_preserves_parent_and_excludes_outside_scope() {
        use gix::object::tree::EntryKind;
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/file"), b"base").unwrap();
        std::fs::write(dir.path().join("src/skipped"), b"base").unwrap();
        std::fs::write(dir.path().join("outside"), b"base").unwrap();
        let blob = repo.write_blob(b"base").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("src/file", EntryKind::Blob, blob).unwrap();
        tree.upsert("src/skipped", EntryKind::Blob, blob).unwrap();
        tree.upsert("outside", EntryKind::Blob, blob).unwrap();
        let tree = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let base = repo
            .commit_as(
                signature,
                signature,
                "HEAD",
                "base",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach();
        let mut index = repo.index_from_tree(&tree).unwrap();
        for (entry, path) in index.entries_mut_with_paths() {
            let path: &[u8] = path.as_ref();
            if path == b"src/skipped" {
                entry
                    .flags
                    .insert(gix::index::entry::Flags::EXTENDED | gix::index::entry::Flags::SKIP_WORKTREE);
            }
        }
        index.write(Default::default(), Default::default()).unwrap();
        let branch = repo
            .head_name()
            .unwrap()
            .unwrap()
            .as_bstr()
            .to_string()
            .strip_prefix("refs/heads/")
            .unwrap()
            .to_owned();
        let mut root = RootStore::record(
            aves::flow::FlowId(Uuid::new_v4()),
            FlowExecutionId(Uuid::new_v4()),
            dir.path(),
            dir.path(),
            None,
            base.to_string(),
            false,
        )
        .unwrap();
        root.phase_branch = Some(branch);
        root.scope = vec!["src".into()];
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(".git/config"))
            .unwrap()
            .write_all(b"\n[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n")
            .unwrap();
        assert_eq!(
            git_landing(&root, false, Some("unused"))
                .unwrap()
                .commit_id()
                .hex(),
            base.to_string()
        );
        let intermediate = repo
            .commit_as(signature, signature, "HEAD", "intermediate", tree, [base])
            .unwrap()
            .detach();
        std::fs::write(dir.path().join("src/file"), b"landed").unwrap();
        std::fs::write(dir.path().join("src/skipped"), b"excluded").unwrap();
        std::fs::write(dir.path().join("outside"), b"excluded").unwrap();
        let preview = super::live_git_tree(&root).unwrap();
        assert_eq!(repo.head_id().unwrap().detach(), intermediate);
        let landed = git_landing(&root, false, Some("wrap up")).unwrap();
        let id = gix::ObjectId::from_hex(landed.commit_id().hex().as_bytes()).unwrap();
        let commit = repo.find_commit(id).unwrap();
        assert_eq!(preview, commit.tree_id().unwrap().detach());
        assert_eq!(commit.author().unwrap().name, "Fixture");
        assert_eq!(commit.committer().unwrap().email, "fixture@example.invalid");
        assert_eq!(
            commit
                .parent_ids()
                .map(|id| id.detach())
                .collect::<Vec<_>>(),
            [intermediate]
        );
        let tree = commit.tree().unwrap();
        assert_eq!(
            tree.lookup_entry_by_path("src/file")
                .unwrap()
                .unwrap()
                .object()
                .unwrap()
                .data,
            b"landed"
        );
        assert_eq!(
            tree.lookup_entry_by_path("outside")
                .unwrap()
                .unwrap()
                .object()
                .unwrap()
                .data,
            b"base"
        );
        assert_eq!(
            tree.lookup_entry_by_path("src/skipped")
                .unwrap()
                .unwrap()
                .object()
                .unwrap()
                .data,
            b"base"
        );
        assert_eq!(git_landing(&root, false, Some("again")).unwrap(), landed);
    }

    #[tokio::test]
    async fn retry_reuses_the_persisted_close() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        write_close(&connection, &execution.to_string(), Some("frozen-head"), 1)
            .await
            .unwrap();
        drop(connection);
        assert_eq!(
            close_capture(dir.path(), execution)
                .await
                .unwrap()
                .as_deref(),
            Some("frozen-head")
        );
    }

    #[tokio::test]
    async fn delegated_close_is_first_wins_including_empty() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        assert_eq!(
            close_delegated_capture(dir.path(), execution, Some("head"))
                .await
                .unwrap()
                .as_deref(),
            Some("head")
        );
        assert_eq!(
            close_delegated_capture(dir.path(), execution, Some("head"))
                .await
                .unwrap()
                .as_deref(),
            Some("head")
        );
        assert!(
            close_delegated_capture(dir.path(), execution, None)
                .await
                .is_err()
        );
        let empty = FlowExecutionId(Uuid::new_v4());
        assert_eq!(
            close_delegated_capture(dir.path(), empty, None)
                .await
                .unwrap(),
            None
        );
        assert!(
            close_delegated_capture(dir.path(), empty, Some("head"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn landed_commit_uses_capture_tree_and_takeoff_parent() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let mount = dir.path().join("execution");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&mount).unwrap();
        let git = gix::init(&project).unwrap();
        let tree = gix::ObjectId::empty_tree(git.object_hash());
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let base = git
            .commit_as(
                signature,
                signature,
                "HEAD",
                "base",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        let mut config = StackedConfig::with_defaults();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let root = RootStore::record(
            aves::flow::FlowId(Uuid::new_v4()),
            execution,
            &project,
            &mount,
            None,
            base.clone(),
            false,
        )
        .unwrap();
        let setup = root.clone();
        let setup_settings = settings.clone();
        let parent = CommitId::try_from_hex(&base).unwrap();
        tokio::task::spawn_blocking(move || {
            takeoff(&setup_settings, &setup.project_root, &setup.mount_point, parent, &[])
        })
        .await
        .unwrap()
        .unwrap();
        std::fs::write(mount.join("selected"), b"captured").unwrap();
        std::fs::write(mount.join("unwanted"), b"excluded").unwrap();
        let capture_root = root.clone();
        let capture_settings = settings.clone();
        let super::super::task_capture::CaptureOutcome::Captured(head) = tokio::task::spawn_blocking(move || {
            capture_files(
                &capture_settings,
                &capture_root,
                None,
                &["selected".into()],
                &CaptureIdentity {
                    ticket_id: "ticket".into(),
                    stage_number: 1,
                    task_id: "task".into(),
                    subject: "work".into(),
                    owners: vec![],
                    completer: None,
                },
            )
        })
        .await
        .unwrap()
        .unwrap() else {
            panic!("expected capture")
        };
        let landing_mount = mount.clone();
        let landing_base = base.clone();
        let landing_head = head.clone();
        let unrelated = git
            .commit_as(
                signature,
                signature,
                "refs/heads/unrelated",
                "unrelated",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        let bad_settings = settings.clone();
        let bad_mount = mount.clone();
        let bad_head = head.clone();
        let runtime = tokio::runtime::Handle::current();
        assert!(
            tokio::task::spawn_blocking(move || runtime.block_on(build_capture_landing(
                &bad_settings,
                &bad_mount,
                &unrelated,
                &bad_head,
                None
            )))
            .await
            .unwrap()
            .is_err()
        );
        let runtime = tokio::runtime::Handle::current();
        let landed = tokio::task::spawn_blocking(move || {
            runtime.block_on(build_capture_landing(
                &settings,
                &landing_mount,
                &landing_base,
                &landing_head,
                Some("phase message"),
            ))
        })
        .await
        .unwrap()
        .unwrap();
        let git = gix::open(&project).unwrap();
        let landed_id = gix::ObjectId::from_hex(landed.commit_id().hex().as_bytes()).unwrap();
        let head_id = gix::ObjectId::from_hex(head.as_bytes()).unwrap();
        let commit = git.find_commit(landed_id).unwrap();
        assert_eq!(commit.parent_ids().next().unwrap().to_string(), base);
        assert_eq!(
            commit.tree().unwrap().id,
            git.find_commit(head_id).unwrap().tree().unwrap().id
        );
        assert!(
            commit
                .tree()
                .unwrap()
                .lookup_entry_by_path("unwanted")
                .unwrap()
                .is_none()
        );
        assert_eq!(commit.message_raw().unwrap().to_string().trim_end(), "phase message");
    }
}
