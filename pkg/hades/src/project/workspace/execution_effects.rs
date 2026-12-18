use aves::bus::BusRpcContext;
use aves::coordination::messages::{GetSubmissionStatusInput, SubmissionStatus, dispatch_get_submission_status};
use aves::coordination::{BlobHash, CoordinationExecutionId, CoordinationFlowId, DomainId, RecordHash, SignedBody};
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::ContentRoot;
use aves::runtime::ServiceReader;

use super::hook::load_execution_root;
use super::record::{
    ExecutionChainEffect, ExecutionEffectKind, ExecutionEffectSubmissionState, VerificationReportRecord,
};
use super::{JobRecord, JobRecordStore, PublishedRecord, WorkspaceError, canonical_execution_blob_uri, landing};
use crate::coordination::{
    CancelExecutionInput, CreateExecutionInput, ExecutionCancelled, ExecutionCreated, ExecutionLanded,
    LandExecutionInput, SignMachineRecordTypedInput, SignableMachineRecord, SubmitVerificationReportInput,
    VerificationReport, dispatch_cancel_execution, dispatch_create_execution, dispatch_land_execution,
    dispatch_submit_verification_report,
};
use crate::enclave::{ReadCertificateAnchorInput, ReadMachineBindingInput};
use crate::project::LandingOutcome;
use crate::project::messages::SignedEffect;
use crate::user::{PersonalChainState, ReadPersonalChainStateInput, dispatch_read_personal_chain_state};

use super::YachWorkspaceHook;

impl YachWorkspaceHook {
    pub(super) async fn reconcile_execution_effects(&self) -> Result<(), WorkspaceError> {
        let store = JobRecordStore::new(self.config_dir());
        for effect in store.pending_execution_effects().await? {
            if effect.submission_state == ExecutionEffectSubmissionState::AwaitingExecutorSigning {
                continue;
            }
            if effect.submission_state == ExecutionEffectSubmissionState::PendingSigning
                && !self.personal_chain_is_hosted(effect.domain).await?
            {
                continue;
            }
            let record = if effect.submission_state == ExecutionEffectSubmissionState::PendingSigning {
                self.pending_effect_record(&effect).await?
            } else {
                let bytes = effect
                    .signed_bytes
                    .as_deref()
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                decode_signed_execution_effect(effect.kind, bytes)?
            };
            let result = self
                .sign_and_submit_effect(effect.execution_id, effect.kind, record)
                .await;
            if let Err(error) = result {
                tracing::warn!(%error, "execution-chain effect reconciliation deferred");
            }
        }
        if let Some((bus, _)) = self.execution_chain().get() {
            for report in store.verification_reports().await? {
                if let Err(error) = self
                    .submit_persisted_verification_report(bus, &report)
                    .await
                {
                    tracing::warn!(%error, "verification-report reconciliation deferred");
                }
            }
        }
        Ok(())
    }

    async fn certificate_anchor_domain(&self) -> Result<Option<DomainId>, WorkspaceError> {
        let Some(enclave) = self
            .certificate_anchor()
            .get()
            .and_then(|reader| reader.get())
        else {
            return Ok(None);
        };
        enclave
            .read_certificate_anchor(ReadCertificateAnchorInput {})
            .await
            .map(|anchor| Some(anchor.domain))
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))
    }

    async fn personal_chain_is_hosted(&self, domain: DomainId) -> Result<bool, WorkspaceError> {
        let Some((bus, _)) = self.execution_chain().get() else {
            return Ok(false);
        };
        let chain = dispatch_read_personal_chain_state(bus, ReadPersonalChainStateInput {})
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        match chain.state {
            PersonalChainState::Hosted { domain: hosted, .. } if hosted == domain => Ok(true),
            PersonalChainState::Hosted { .. } => Err(WorkspaceError::JobRecordExecutionMismatch),
            _ => Ok(false),
        }
    }

    async fn submit_persisted_verification_report(
        &self,
        bus: &BusRpcContext,
        report: &VerificationReportRecord,
    ) -> Result<(), WorkspaceError> {
        let status = dispatch_get_submission_status(
            bus,
            GetSubmissionStatusInput {
                domain: report.source_domain,
                event_id: report.event_id,
            },
        )
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .status;
        if matches!(submission_disposition(&status), EffectSubmissionDisposition::Submit) {
            let signed = serde_json::from_slice::<SignedBody<VerificationReport>>(&report.signed_bytes)
                .map_err(record_decode_error)?;
            dispatch_submit_verification_report(
                bus,
                SubmitVerificationReportInput {
                    domain: report.source_domain,
                    record: signed,
                },
            )
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        }
        Ok(())
    }

    async fn pending_effect_record(
        &self,
        effect: &ExecutionChainEffect,
    ) -> Result<SignableMachineRecord, WorkspaceError> {
        match effect.kind {
            ExecutionEffectKind::Created => {
                let flow_id = match load_execution_root(self.config_dir(), effect.execution_id).await {
                    Ok(root) => root.flow_id,
                    Err(WorkspaceError::RootRecordNotFound) => {
                        let row = landing::read_row(self.config_dir(), effect.execution_id)
                            .await?
                            .ok_or(WorkspaceError::LandingNotBegun)?;
                        FlowId(
                            uuid::Uuid::parse_str(&row.flow_id)
                                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?,
                        )
                    }
                    Err(error) => return Err(error),
                };
                Ok(SignableMachineRecord::ExecutionCreated(ExecutionCreated {
                    execution_id: CoordinationExecutionId(effect.execution_id),
                    flow_id: CoordinationFlowId(flow_id),
                    machine: self.local_machine_id().await?,
                }))
            }
            ExecutionEffectKind::Landed => {
                let row = landing::read_row(self.config_dir(), effect.execution_id)
                    .await?
                    .ok_or(WorkspaceError::LandingNotBegun)?;
                let flow_id = FlowId(
                    uuid::Uuid::parse_str(&row.flow_id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?,
                );
                let published = landing::frozen_record(self.config_dir(), flow_id, effect.execution_id)
                    .await?
                    .descriptor
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                let ContentRoot::Raw(hash) = &published.root else {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                };
                Ok(SignableMachineRecord::ExecutionLanded(ExecutionLanded {
                    execution_id: CoordinationExecutionId(effect.execution_id),
                    blob_uri: canonical_execution_blob_uri(hash.as_bytes()),
                    blob_hash: BlobHash(*hash.as_bytes()),
                    decoding_schema_version: published.format_version,
                }))
            }
            ExecutionEffectKind::Cancelled => {
                let row = landing::read_row(self.config_dir(), effect.execution_id)
                    .await?
                    .ok_or(WorkspaceError::LandingNotBegun)?;
                let flow_id = FlowId(
                    uuid::Uuid::parse_str(&row.flow_id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?,
                );
                let frozen = landing::frozen_record(self.config_dir(), flow_id, effect.execution_id).await?;
                let published = frozen
                    .descriptor
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                let ContentRoot::Raw(hash) = published.root else {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                };
                let discarded_at = row.discarded_at.ok_or(WorkspaceError::LandingIncomplete)?;
                let expires_at = row
                    .discard_retention_deadline
                    .ok_or(WorkspaceError::LandingIncomplete)?;
                Ok(SignableMachineRecord::ExecutionCancelled(ExecutionCancelled {
                    execution_id: CoordinationExecutionId(effect.execution_id),
                    record_hash: RecordHash(*hash.as_bytes()),
                    discarded_at: u64::try_from(discarded_at).map_err(|_| WorkspaceError::LandingIncomplete)?,
                    expires_at: u64::try_from(expires_at).map_err(|_| WorkspaceError::LandingIncomplete)?,
                }))
            }
        }
    }

    pub(super) async fn sign_and_submit_effect(
        &self,
        execution_id: FlowExecutionId,
        kind: ExecutionEffectKind,
        record: SignableMachineRecord,
    ) -> Result<(), WorkspaceError> {
        let Some(domain) = self.certificate_anchor_domain().await? else {
            tracing::warn!("certificate anchor is unavailable; execution effect remains pending");
            return Ok(());
        };
        let store = JobRecordStore::new(self.config_dir());
        let mut effect = match store.read_execution_effect(execution_id, kind).await? {
            Some(effect) => {
                if effect.domain != domain {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
                effect
            }
            None => {
                let effect = ExecutionChainEffect {
                    execution_id,
                    kind,
                    domain,
                    signed_bytes: None,
                    event_id: None,
                    submission_state: ExecutionEffectSubmissionState::PendingSigning,
                };
                store.persist_execution_effect(&effect).await?;
                effect
            }
        };
        if effect.submission_state == ExecutionEffectSubmissionState::PendingSigning {
            if !self.personal_chain_is_hosted(domain).await? {
                tracing::warn!("personal chain is not hosted; execution effect remains pending signing");
                return Ok(());
            }
            let Some((_, Some(signer))) = self.execution_chain().get() else {
                tracing::warn!("Coordination signer is unavailable; execution effect remains pending signing");
                return Ok(());
            };
            let Some(service) = signer.get() else {
                tracing::warn!("Coordination signer is unavailable; execution effect remains pending signing");
                return Ok(());
            };
            let signed = service
                .sign_machine_record(SignMachineRecordTypedInput {
                    domain,
                    record: record.clone(),
                })
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            effect.signed_bytes = Some(signed.signed_bytes);
            effect.event_id = Some(signed.event_id);
            effect.submission_state = ExecutionEffectSubmissionState::PendingSubmission;
            if let Err(error) = store.complete_execution_effect_signing(&effect).await {
                let Some(stored_effect) = store.read_execution_effect(execution_id, kind).await? else {
                    return Err(error);
                };
                if stored_effect.domain != domain {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
                let Some(bytes) = stored_effect.signed_bytes.as_deref() else {
                    return Err(error);
                };
                if decode_signed_execution_effect(kind, bytes)? != record {
                    return Err(if kind == ExecutionEffectKind::Created {
                        error
                    } else {
                        WorkspaceError::DelegatedDispositionConflict
                    });
                }
                effect = stored_effect;
            }
        } else {
            let bytes = effect
                .signed_bytes
                .as_deref()
                .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
            let stored = decode_signed_execution_effect(kind, bytes)?;
            if stored != record {
                return Err(WorkspaceError::DelegatedDispositionConflict);
            }
        }
        if !self.personal_chain_is_hosted(domain).await? {
            return Ok(());
        }
        let Some((bus, _)) = self.execution_chain().get() else {
            return Ok(());
        };
        let event_id = effect
            .event_id
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        let status = dispatch_get_submission_status(bus, GetSubmissionStatusInput { domain, event_id })
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .status;
        match submission_disposition(&status) {
            EffectSubmissionDisposition::Submit => {
                let bytes = effect
                    .signed_bytes
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                let submitted = match kind {
                    ExecutionEffectKind::Created => {
                        let record = serde_json::from_slice::<SignedBody<ExecutionCreated>>(&bytes)
                            .map_err(record_decode_error)?;
                        dispatch_create_execution(bus, CreateExecutionInput { domain, record }).await
                    }
                    ExecutionEffectKind::Landed => {
                        let record = serde_json::from_slice::<SignedBody<ExecutionLanded>>(&bytes)
                            .map_err(record_decode_error)?;
                        dispatch_land_execution(bus, LandExecutionInput { domain, record }).await
                    }
                    ExecutionEffectKind::Cancelled => {
                        let record = serde_json::from_slice::<SignedBody<ExecutionCancelled>>(&bytes)
                            .map_err(record_decode_error)?;
                        dispatch_cancel_execution(bus, CancelExecutionInput { domain, record }).await
                    }
                };
                match submitted {
                    Ok(_) => {
                        store
                            .set_execution_effect_state(
                                execution_id,
                                kind,
                                ExecutionEffectSubmissionState::PendingCommit,
                            )
                            .await
                    }
                    Err(error) => {
                        store
                            .set_execution_effect_state(
                                execution_id,
                                kind,
                                ExecutionEffectSubmissionState::PendingSubmission,
                            )
                            .await?;
                        Err(WorkspaceError::RootRecord(Box::new(error)))
                    }
                }
            }
            EffectSubmissionDisposition::Pending => {
                store
                    .set_execution_effect_state(execution_id, kind, ExecutionEffectSubmissionState::PendingCommit)
                    .await
            }
            EffectSubmissionDisposition::Committed => {
                store
                    .set_execution_effect_state(execution_id, kind, ExecutionEffectSubmissionState::Committed)
                    .await
            }
            EffectSubmissionDisposition::Rejected => {
                store
                    .set_execution_effect_state(execution_id, kind, ExecutionEffectSubmissionState::Rejected)
                    .await
            }
        }
    }

    pub(super) async fn sign_and_submit_verification_report(
        &self,
        record: &JobRecord,
        published: &PublishedRecord,
    ) -> Result<(), WorkspaceError> {
        let ContentRoot::Raw(root_hash) = &published.root else {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        };
        let record_root = root_hash.to_hex().to_string();
        let Some((bus, signer)) = self.execution_chain().get() else {
            return Ok(());
        };
        let chain = dispatch_read_personal_chain_state(bus, ReadPersonalChainStateInput {})
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let PersonalChainState::Hosted { domain, .. } = chain.state else {
            return Ok(());
        };
        let machine = self.local_machine_id().await?;
        let enclave = self
            .certificate_anchor()
            .get()
            .and_then(ServiceReader::get)
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let binding = enclave
            .read_machine_binding(ReadMachineBindingInput { machine_id: machine })
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .binding
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let source_proof_reference = serde_json::to_vec(&binding).map_err(record_decode_error)?;
        let store = JobRecordStore::new(self.config_dir());
        let report = match store
            .read_verification_report(record.execution_id, &record_root)
            .await?
        {
            Some(existing) => {
                if existing.source_domain != domain || existing.source_proof_reference != source_proof_reference {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
                existing
            }
            None => {
                let agent_correlation = (!record.agents.is_empty())
                    .then(|| serde_json::to_string(&record.agents))
                    .transpose()
                    .map_err(record_decode_error)?;
                let node_correlation = (!record.node_correlations.is_empty())
                    .then(|| serde_json::to_string(&record.node_correlations))
                    .transpose()
                    .map_err(record_decode_error)?;
                let body = VerificationReport {
                    domain,
                    user: binding.body.user,
                    work_id: record
                        .work
                        .as_ref()
                        .map_or_else(|| record.root.root_id.clone(), |work| work.logical.clone()),
                    flow_id: CoordinationFlowId(record.flow_id),
                    execution_id: CoordinationExecutionId(record.execution_id),
                    revision: 0,
                    work_state_id: record.root.commit_id.clone(),
                    parquet_root: BlobHash(*root_hash.as_bytes()),
                    reporting_machine: machine,
                    agent_correlation,
                    node_correlation,
                    check_ref: None,
                    environment_ref: None,
                    policy_ref: None,
                };
                let service = signer
                    .as_ref()
                    .and_then(ServiceReader::get)
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                let signed = service
                    .sign_machine_record(SignMachineRecordTypedInput {
                        domain,
                        record: SignableMachineRecord::VerificationReport(body),
                    })
                    .await
                    .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                let report = VerificationReportRecord {
                    execution_id: record.execution_id,
                    record_root,
                    source_domain: domain,
                    report_reference: signed.signed_bytes.clone(),
                    signed_bytes: signed.signed_bytes,
                    event_id: signed.event_id,
                    source_proof_reference,
                };
                store.persist_verification_report(&report).await?;
                report
            }
        };
        self.submit_persisted_verification_report(bus, &report)
            .await
    }

    /// Returns an already-persisted executor signature without signing on the controller.
    pub(crate) async fn sign_delegated_effect(
        &self,
        execution_id: FlowExecutionId,
        record: SignableMachineRecord,
    ) -> Result<Option<SignedEffect>, WorkspaceError> {
        let kind = match &record {
            SignableMachineRecord::ExecutionLanded(_) => ExecutionEffectKind::Landed,
            SignableMachineRecord::ExecutionCancelled(_) => ExecutionEffectKind::Cancelled,
            _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
        };
        let Some(effect) = JobRecordStore::new(self.config_dir())
            .read_execution_effect(execution_id, kind)
            .await?
        else {
            return Ok(None);
        };
        let Some(bytes) = effect.signed_bytes.as_deref() else {
            return Ok(None);
        };
        let stored = decode_signed_execution_effect(kind, bytes)?;
        if stored != record {
            return Err(WorkspaceError::DelegatedDispositionConflict);
        }
        Ok(Some(SignedEffect {
            signed_bytes: effect
                .signed_bytes
                .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
            event_id: effect
                .event_id
                .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
        }))
    }

    /// Signs through the local executor key, then returns the exact durable signed effect.
    pub(crate) async fn sign_executor_disposition(
        &self,
        execution_id: FlowExecutionId,
        record: SignableMachineRecord,
    ) -> Result<Option<SignedEffect>, WorkspaceError> {
        let kind = match &record {
            SignableMachineRecord::ExecutionLanded(_) => ExecutionEffectKind::Landed,
            SignableMachineRecord::ExecutionCancelled(_) => ExecutionEffectKind::Cancelled,
            _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
        };
        self.sign_and_submit_effect(execution_id, kind, record.clone())
            .await?;
        self.sign_delegated_effect(execution_id, record).await
    }

    /// Persists a controller-side marker while the original executor is unreachable.
    pub(crate) async fn record_executor_signing_pending(
        &self,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
    ) -> Result<(), WorkspaceError> {
        let domain = self
            .certificate_anchor_domain()
            .await?
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let kind = match decision {
            LandingOutcome::Accepted => ExecutionEffectKind::Landed,
            LandingOutcome::Discarded => ExecutionEffectKind::Cancelled,
        };
        landing::pending_executor_signing(self.config_dir(), execution_id, kind, domain).await?;
        JobRecordStore::new(self.config_dir())
            .set_execution_effect_state(
                execution_id,
                kind,
                ExecutionEffectSubmissionState::AwaitingExecutorSigning,
            )
            .await
    }

    /// Stores an executor's returned bytes and reconciles submission without local signing.
    pub(crate) async fn accept_executor_signed_effect(
        &self,
        execution_id: FlowExecutionId,
        record: SignableMachineRecord,
        signed_effect: SignedEffect,
    ) -> Result<(), WorkspaceError> {
        let kind = match &record {
            SignableMachineRecord::ExecutionLanded(_) => ExecutionEffectKind::Landed,
            SignableMachineRecord::ExecutionCancelled(_) => ExecutionEffectKind::Cancelled,
            _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
        };
        let store = JobRecordStore::new(self.config_dir());
        let existing = store.read_execution_effect(execution_id, kind).await?;
        let mut effect = if let Some(existing) = existing {
            existing
        } else {
            let domain = self
                .certificate_anchor_domain()
                .await?
                .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
            let pending = ExecutionChainEffect {
                execution_id,
                kind,
                domain,
                signed_bytes: None,
                event_id: None,
                submission_state: ExecutionEffectSubmissionState::AwaitingExecutorSigning,
            };
            store.persist_execution_effect(&pending).await?;
            pending
        };
        let bytes = signed_effect.signed_bytes.as_slice();
        let stored = match kind {
            ExecutionEffectKind::Landed => SignableMachineRecord::ExecutionLanded(
                serde_json::from_slice::<SignedBody<ExecutionLanded>>(bytes)
                    .map_err(record_decode_error)?
                    .body,
            ),
            ExecutionEffectKind::Cancelled => SignableMachineRecord::ExecutionCancelled(
                serde_json::from_slice::<SignedBody<ExecutionCancelled>>(bytes)
                    .map_err(record_decode_error)?
                    .body,
            ),
            ExecutionEffectKind::Created => return Err(WorkspaceError::JobRecordDescriptorInvalid),
        };
        if stored != record {
            return Err(WorkspaceError::DelegatedDispositionConflict);
        }
        if let Some(existing_bytes) = effect.signed_bytes.as_deref() {
            if existing_bytes != bytes || effect.event_id != Some(signed_effect.event_id) {
                return Err(WorkspaceError::DelegatedDispositionConflict);
            }
        } else {
            effect.signed_bytes = Some(signed_effect.signed_bytes);
            effect.event_id = Some(signed_effect.event_id);
            effect.submission_state = ExecutionEffectSubmissionState::PendingSubmission;
            store.complete_execution_effect_signing(&effect).await?;
        }
        self.sign_and_submit_effect(execution_id, kind, record)
            .await
    }
}

fn decode_signed_execution_effect(
    kind: ExecutionEffectKind,
    bytes: &[u8],
) -> Result<SignableMachineRecord, WorkspaceError> {
    match kind {
        ExecutionEffectKind::Created => Ok(SignableMachineRecord::ExecutionCreated(
            serde_json::from_slice::<SignedBody<ExecutionCreated>>(bytes)
                .map_err(record_decode_error)?
                .body,
        )),
        ExecutionEffectKind::Landed => Ok(SignableMachineRecord::ExecutionLanded(
            serde_json::from_slice::<SignedBody<ExecutionLanded>>(bytes)
                .map_err(record_decode_error)?
                .body,
        )),
        ExecutionEffectKind::Cancelled => Ok(SignableMachineRecord::ExecutionCancelled(
            serde_json::from_slice::<SignedBody<ExecutionCancelled>>(bytes)
                .map_err(record_decode_error)?
                .body,
        )),
    }
}

fn record_decode_error(error: serde_json::Error) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EffectSubmissionDisposition {
    Submit,
    Pending,
    Committed,
    Rejected,
}

fn submission_disposition(status: &SubmissionStatus) -> EffectSubmissionDisposition {
    match status {
        SubmissionStatus::Absent => EffectSubmissionDisposition::Submit,
        SubmissionStatus::Pending => EffectSubmissionDisposition::Pending,
        SubmissionStatus::Committed { .. } => EffectSubmissionDisposition::Committed,
        SubmissionStatus::Rejected { .. } => EffectSubmissionDisposition::Rejected,
    }
}

#[cfg(test)]
mod tests {
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{
        BlobHash, ExecutionEffectKind, FlowExecutionId, FlowId, LandingOutcome, WorkspaceError, YachWorkspaceHook,
    };
    use crate::utils::migrations::apply_all_migrations;

    fn settings() -> UserSettings {
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        UserSettings::from_config_and_home_dir(config, None).unwrap()
    }

    #[test]
    fn execution_effect_reconciliation_submits_only_absent_events() {
        use super::{EffectSubmissionDisposition, submission_disposition};
        use aves::coordination::Height;
        use aves::coordination::messages::{SubmissionRejectionReason, SubmissionStatus};

        assert_eq!(
            submission_disposition(&SubmissionStatus::Absent),
            EffectSubmissionDisposition::Submit
        );
        assert_eq!(
            submission_disposition(&SubmissionStatus::Pending),
            EffectSubmissionDisposition::Pending
        );
        assert_eq!(
            submission_disposition(&SubmissionStatus::Committed { height: Height(1) }),
            EffectSubmissionDisposition::Committed
        );
        assert_eq!(
            submission_disposition(&SubmissionStatus::Rejected {
                reason: SubmissionRejectionReason::UnauthorizedSigner,
                height: Height(1),
            }),
            EffectSubmissionDisposition::Rejected
        );
    }

    #[tokio::test]
    async fn unhosted_personal_chain_defers_effect_without_failing_hook_work() {
        use super::super::record::{ExecutionChainEffect, ExecutionEffectSubmissionState, JobRecordStore};
        use crate::coordination::{ExecutionCreated, SignableMachineRecord};
        use crate::user::{
            PersonalChainPendingReason, PersonalChainState, UserRequest, UserRequestPayload, UserResponse,
        };
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::coordination::{CoordinationExecutionId, CoordinationFlowId, DomainId, MachineId};
        use aves::runtime::ServiceReader;
        use aves::utils::test_support::MockBus;

        let directory = TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (sender, mut bus) = MockBus::new(1);
        let server = tokio::spawn(async move {
            let envelope = bus.recv_request().await.unwrap();
            let request = envelope.test_downcast::<UserRequest>().ok().unwrap();
            assert!(matches!(request.payload, UserRequestPayload::ReadPersonalChainState));
            request
                .reply_to
                .send(Ok(UserResponse::PersonalChainStateRead {
                    state: PersonalChainState::Pending {
                        reason: PersonalChainPendingReason::ServicesUnavailable,
                    },
                }))
                .unwrap();
        });
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("workspace-test".to_owned()));
        let domain = DomainId([3; 32]);
        let hook = YachWorkspaceHook::new(directory.path().to_path_buf(), settings());
        assert!(hook.execution_chain().set((context, None)).is_ok());
        assert!(
            hook.certificate_anchor()
                .set(ServiceReader::from_published_test_service(
                    crate::enclave::certificate_anchor_test_service(domain),
                ))
                .is_ok()
        );
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let result = hook
            .sign_and_submit_effect(
                execution_id,
                ExecutionEffectKind::Created,
                SignableMachineRecord::ExecutionCreated(ExecutionCreated {
                    execution_id: CoordinationExecutionId(execution_id),
                    flow_id: CoordinationFlowId(FlowId(Uuid::new_v4())),
                    machine: MachineId([1; 32]),
                }),
            )
            .await;
        assert!(result.is_ok());
        server.await.unwrap();
        assert_eq!(
            JobRecordStore::new(directory.path())
                .read_execution_effect(execution_id, ExecutionEffectKind::Created)
                .await
                .unwrap(),
            Some(ExecutionChainEffect {
                execution_id,
                kind: ExecutionEffectKind::Created,
                domain,
                signed_bytes: None,
                event_id: None,
                submission_state: ExecutionEffectSubmissionState::PendingSigning,
            })
        );
    }

    #[tokio::test]
    async fn delegated_effect_retry_returns_identical_persisted_bytes() {
        use super::super::record::{
            ExecutionChainEffect, ExecutionEffectKind, ExecutionEffectSubmissionState, JobRecordStore,
        };
        use crate::coordination::{ExecutionLanded, SignableMachineRecord};
        use aves::coordination::{CoordinationEventId, CoordinationExecutionId, DomainId, PublicKey, SignedBody};
        use aves::runtime::ServiceReader;

        let directory = TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let domain = DomainId([3; 32]);
        let body = ExecutionLanded {
            execution_id: CoordinationExecutionId(execution_id),
            blob_uri: super::canonical_execution_blob_uri(&[4; 32]),
            blob_hash: BlobHash([4; 32]),
            decoding_schema_version: 1,
        };
        let bytes = serde_json::to_vec(&SignedBody {
            body: body.clone(),
            signer: PublicKey([5; 32]),
            sig: [6; 64],
        })
        .unwrap();
        let event_id = CoordinationEventId::from_bytes([7; 32]);
        JobRecordStore::new(directory.path())
            .persist_execution_effect(&ExecutionChainEffect {
                execution_id,
                kind: ExecutionEffectKind::Landed,
                domain,
                signed_bytes: Some(bytes.clone()),
                event_id: Some(event_id),
                submission_state: ExecutionEffectSubmissionState::PendingSubmission,
            })
            .await
            .unwrap();
        let hook = YachWorkspaceHook::new(directory.path().to_path_buf(), settings());
        assert!(
            hook.certificate_anchor()
                .set(ServiceReader::from_published_test_service(
                    crate::enclave::certificate_anchor_test_service(domain)
                ))
                .is_ok()
        );

        let returned = hook
            .sign_executor_disposition(execution_id, SignableMachineRecord::ExecutionLanded(body))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(returned.signed_bytes, bytes);
        assert_eq!(returned.event_id, event_id);
    }

    #[tokio::test]
    async fn delegated_effect_retry_refuses_conflicting_body() {
        use super::super::record::{
            ExecutionChainEffect, ExecutionEffectKind, ExecutionEffectSubmissionState, JobRecordStore,
        };
        use crate::coordination::{ExecutionLanded, SignableMachineRecord};
        use aves::coordination::{CoordinationEventId, CoordinationExecutionId, DomainId, PublicKey, SignedBody};
        use aves::runtime::ServiceReader;

        let directory = TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let domain = DomainId([3; 32]);
        let body = ExecutionLanded {
            execution_id: CoordinationExecutionId(execution_id),
            blob_uri: super::canonical_execution_blob_uri(&[4; 32]),
            blob_hash: BlobHash([4; 32]),
            decoding_schema_version: 1,
        };
        let bytes = serde_json::to_vec(&SignedBody {
            body,
            signer: PublicKey([5; 32]),
            sig: [6; 64],
        })
        .unwrap();
        JobRecordStore::new(directory.path())
            .persist_execution_effect(&ExecutionChainEffect {
                execution_id,
                kind: ExecutionEffectKind::Landed,
                domain,
                signed_bytes: Some(bytes),
                event_id: Some(CoordinationEventId::from_bytes([7; 32])),
                submission_state: ExecutionEffectSubmissionState::PendingSubmission,
            })
            .await
            .unwrap();
        let hook = YachWorkspaceHook::new(directory.path().to_path_buf(), settings());
        assert!(
            hook.certificate_anchor()
                .set(ServiceReader::from_published_test_service(
                    crate::enclave::certificate_anchor_test_service(domain)
                ))
                .is_ok()
        );
        let conflict = ExecutionLanded {
            execution_id: CoordinationExecutionId(execution_id),
            blob_uri: super::canonical_execution_blob_uri(&[8; 32]),
            blob_hash: BlobHash([8; 32]),
            decoding_schema_version: 1,
        };

        assert!(matches!(
            hook.sign_executor_disposition(execution_id, SignableMachineRecord::ExecutionLanded(conflict))
                .await,
            Err(WorkspaceError::DelegatedDispositionConflict)
        ));
    }

    #[tokio::test]
    async fn unavailable_executor_leaves_pending_signing_without_signed_bytes() {
        use super::super::record::{ExecutionEffectKind, ExecutionEffectSubmissionState, JobRecordStore};
        use crate::coordination::{ExecutionLanded, SignableMachineRecord};
        use aves::coordination::{CoordinationExecutionId, DomainId};
        use aves::runtime::ServiceReader;

        let directory = TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let domain = DomainId([3; 32]);
        let hook = YachWorkspaceHook::new(directory.path().to_path_buf(), settings());
        assert!(
            hook.certificate_anchor()
                .set(ServiceReader::from_published_test_service(
                    crate::enclave::certificate_anchor_test_service(domain)
                ))
                .is_ok()
        );
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let result = hook
            .sign_executor_disposition(
                execution_id,
                SignableMachineRecord::ExecutionLanded(ExecutionLanded {
                    execution_id: CoordinationExecutionId(execution_id),
                    blob_uri: super::canonical_execution_blob_uri(&[4; 32]),
                    blob_hash: BlobHash([4; 32]),
                    decoding_schema_version: 1,
                }),
            )
            .await
            .unwrap();
        assert_eq!(result, None);
        let effect = JobRecordStore::new(directory.path())
            .read_execution_effect(execution_id, ExecutionEffectKind::Landed)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.submission_state, ExecutionEffectSubmissionState::PendingSigning);
        assert_eq!(effect.signed_bytes, None);
    }

    #[tokio::test]
    async fn controller_never_signs_an_awaiting_executor_effect() {
        use super::super::record::{ExecutionEffectKind, ExecutionEffectSubmissionState, JobRecordStore};
        use crate::project::messages::DelegatedDisposition;
        use aves::auth::MachineIssuerId;
        use aves::coordination::DomainId;
        use aves::runtime::ServiceReader;

        let directory = TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let domain = DomainId([3; 32]);
        let hook = YachWorkspaceHook::new(directory.path().to_path_buf(), settings());
        assert!(
            hook.certificate_anchor()
                .set(ServiceReader::from_published_test_service(
                    crate::enclave::certificate_anchor_test_service(domain)
                ))
                .is_ok()
        );
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let peer = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[8; 32]).public());
        let result = crate::project::delegation::results::forward_landed_disposition(
            crate::project::delegation::results::LandedDispositionWork {
                peer: None,
                executor: peer.clone(),
                controller: peer,
                delegation_id: Uuid::new_v4(),
                execution_id,
                decision: LandingOutcome::Accepted,
                disposition: DelegatedDisposition::Accepted {
                    blob_uri: super::canonical_execution_blob_uri(&[4; 32]),
                    blob_hash: BlobHash([4; 32]),
                    schema_version: 1,
                },
                hook: Some(&hook),
            },
        )
        .await;
        assert!(matches!(result, Err(crate::project::ProjectError::RemoteUnavailable)));

        hook.reconcile_execution_effects().await.unwrap();
        let effect = JobRecordStore::new(directory.path())
            .read_execution_effect(execution_id, ExecutionEffectKind::Landed)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            effect.submission_state,
            ExecutionEffectSubmissionState::AwaitingExecutorSigning
        );
        assert_eq!(effect.signed_bytes, None);
    }
}
