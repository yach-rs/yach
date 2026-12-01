use std::path::PathBuf;
use std::sync::Arc;

use aves::auth::{AuthSudoService, QualifiedOperation};
use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GetEffectiveRosterInput, GetMemberAuthorityInput, GetMemberPowerInput, GetSubmissionStatusInput, ListMembersInput,
    SignMachineRecordInput, SubmissionStatus, SubmitMemberMachineCertUpdateInput,
    SubmitMemberValidatorSplitChangedInput, dispatch_get_effective_roster, dispatch_get_member_authority,
    dispatch_get_member_power, dispatch_get_submission_status, dispatch_list_members,
    dispatch_submit_member_machine_cert_update, dispatch_submit_member_validator_split_changed,
};
use aves::coordination::{
    ChainHalted, CoordinationSigningService, DomainId, EffectiveValidator, MachineId, MemberIdentityProof,
    MemberMachineCertUpdate, MemberMachineSelfRegistration, MemberPowerRecord, MemberRecord, MemberStatus,
    MemberValidatorSplitChanged, MemberValidatorSplitRecord, PublicKey, SignableMachineRecord, SignedBody, SourceProof,
    UserId, ValidatorSplitPart,
};
use aves::runtime::ServiceReader;

use crate::enclave::{
    EnclaveError, EnclaveManagementService, EnclaveRootSigningService, ReadCertificateHistoryInput, ReadRootStateInput,
    RootRecord, RootStatus, SignRootRecordInput,
};
use crate::user::{GetUserPublicIdentityInput, UserPublicIdentity, dispatch_get_user_public_identity};

use super::actor::Actor;
use super::sharing_work::{SharingBinding, SharingWork, submit_member_authority_proofs};
use super::types::{
    MemberMachineCertificationState, MemberParticipationStatus, ProjectError, ProjectMyCollectiveParticipation,
    ProjectSharingNotice,
};

pub(super) struct MemberWork {
    pub(super) config_dir: PathBuf,
    pub(super) context: BusRpcContext,
    pub(super) machine_signer: Option<ServiceReader<dyn CoordinationSigningService>>,
    pub(super) root_signer: Option<Arc<dyn EnclaveRootSigningService>>,
    pub(super) enclave: Option<Arc<dyn EnclaveManagementService>>,
    pub(super) auth: Option<Arc<dyn AuthSudoService>>,
    pub(super) sharing_bootstrap_descriptors: Option<Vec<QualifiedOperation>>,
}

impl MemberWork {
    async fn binding(&self, project_id: &str) -> Result<SharingBinding, ProjectError> {
        let sharing = SharingWork {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            signer: None,
        };
        let binding = sharing
            .binding(project_id)
            .await?
            .ok_or(ProjectError::SharingPending)?;
        if binding.state != "enabled" {
            return Err(ProjectError::SharingPending);
        }
        Ok(binding)
    }

    async fn identity(&self) -> Result<UserPublicIdentity, ProjectError> {
        Ok(
            dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
                .await
                .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
                .identity,
        )
    }

    async fn member(&self, domain: DomainId, member: UserId) -> Result<MemberRecord, ProjectError> {
        dispatch_list_members(&self.context, ListMembersInput { domain })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records
            .into_iter()
            .find(|record| record.member == member && record.status == MemberStatus::Active)
            .ok_or(ProjectError::SharingMemberNotActive)
    }

    fn machine_identity(identity: &UserPublicIdentity) -> Result<(MachineId, PublicKey), ProjectError> {
        let key = gix::ObjectId::from_hex(identity.machine.transport_identity.to_string().as_bytes())
            .map_err(|_| ProjectError::SharingMalformedRecord)?;
        let bytes: [u8; 32] = key
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::SharingMalformedRecord)?;
        let public_key = PublicKey(bytes);
        Ok((MachineId(bytes), public_key))
    }

    pub(super) async fn register_machine(
        &self,
        project_id: &str,
    ) -> Result<MemberMachineCertificationState, ProjectError> {
        let binding = self.binding(project_id).await?;
        let identity = self.identity().await?;
        let member_id = identity.user_id.ok_or(ProjectError::SharingPending)?;
        let member = self.member(binding.domain, member_id).await?;
        let (machine, machine_key) = Self::machine_identity(&identity)?;
        let authority = dispatch_get_member_authority(
            &self.context,
            GetMemberAuthorityInput {
                domain: binding.domain,
                member: member_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority;
        if authority.as_ref().is_some_and(|authority| {
            authority
                .certified_machines
                .iter()
                .any(|certificate| certificate.machine == machine)
        }) {
            return Ok(MemberMachineCertificationState::Committed);
        }
        let registration = MemberMachineSelfRegistration {
            domain: binding.domain,
            member: member_id,
            machine,
            machine_key,
            revision: 1,
        };
        let registration = self
            .sign_machine_registration(binding.domain, registration)
            .await?;
        let root_status = self
            .enclave
            .as_ref()
            .ok_or(ProjectError::SharingPending)?
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .status;
        if !matches!(root_status, RootStatus::Unlocked { public_key } if identity.local_root_public_key == Some(public_key) && member.root == PublicKey(public_key))
        {
            return Ok(MemberMachineCertificationState::Pending);
        }
        let enclave = self.enclave.as_ref().ok_or(ProjectError::SharingPending)?;
        let history = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: member_id })
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .bundle;
        let certificate = history
            .bindings
            .into_iter()
            .find(|certificate| certificate.body.machine == machine)
            .ok_or(ProjectError::SharingPending)?;
        let proof = MemberIdentityProof {
            source_domain: member.proof.source_domain,
            certificate: certificate.clone(),
        };
        let body = MemberMachineCertUpdate {
            domain: binding.domain,
            member: member_id,
            machine,
            revision: 1,
            previous_revision: 0,
            registration,
            proof,
        };
        let signer = self
            .root_signer
            .as_ref()
            .ok_or(ProjectError::SharingPending)?;
        let signed = signer
            .sign_root_record(SignRootRecordInput {
                domain: binding.domain,
                record: RootRecord::MemberMachineCertification(Box::new(body)),
            })
            .await
            .map_err(|error| match error {
                EnclaveError::RootSigningLocked | EnclaveError::RootNotUnlocked => ProjectError::SharingRootLocked,
                error => ProjectError::SharingEnclave(Box::new(error)),
            })?;
        let record = serde_json::from_slice(&signed.signed_bytes).map_err(ProjectError::SharingSerialization)?;
        let submitted = dispatch_submit_member_machine_cert_update(
            &self.context,
            SubmitMemberMachineCertUpdateInput {
                domain: binding.domain,
                record,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let status = dispatch_get_submission_status(
            &self.context,
            GetSubmissionStatusInput {
                domain: binding.domain,
                event_id: submitted.event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        match status {
            SubmissionStatus::Committed { .. } => {
                submit_member_authority_proofs(
                    &self.config_dir,
                    &self.context,
                    self.machine_signer.clone(),
                    member.proof.source_domain,
                    member_id,
                    vec![SourceProof::MachineBound(certificate)],
                )
                .await?;
                if self.sharing_bootstrap_descriptors.is_some() {
                    Actor::reconcile_owner_sharing_grants(
                        self.config_dir.clone(),
                        self.context.clone(),
                        self.auth.clone(),
                        self.sharing_bootstrap_descriptors.clone(),
                        false,
                    )
                    .await?;
                }
                Ok(MemberMachineCertificationState::Committed)
            }
            SubmissionStatus::Rejected { .. } => Ok(MemberMachineCertificationState::Rejected),
            SubmissionStatus::Absent | SubmissionStatus::Pending => Ok(MemberMachineCertificationState::Pending),
        }
    }

    pub(super) async fn sign_machine_registration(
        &self,
        domain: DomainId,
        registration: MemberMachineSelfRegistration,
    ) -> Result<SignedBody<MemberMachineSelfRegistration>, ProjectError> {
        let signer = self
            .machine_signer
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::SharingPending)?;
        let output = signer
            .sign_machine_record(SignMachineRecordInput {
                domain,
                record: SignableMachineRecord::MachineSelfRegistration(registration),
            })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        serde_json::from_slice(&output.signed_bytes).map_err(ProjectError::SharingSerialization)
    }

    async fn participation(
        &self,
        domain: DomainId,
        member: UserId,
        status: MemberParticipationStatus,
    ) -> Result<ProjectMyCollectiveParticipation, ProjectError> {
        let power = dispatch_get_member_power(&self.context, GetMemberPowerInput { domain, member })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let roster = dispatch_get_effective_roster(&self.context, GetEffectiveRosterInput { domain, height: None })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        Ok(Self::participation_from_committed(
            power.power,
            power.split,
            status,
            member,
            roster.validators,
            roster.halted,
        ))
    }

    pub(super) fn participation_from_committed(
        power: Option<MemberPowerRecord>,
        split: Option<MemberValidatorSplitRecord>,
        status: MemberParticipationStatus,
        member: UserId,
        validators: Vec<EffectiveValidator>,
        halted: Option<ChainHalted>,
    ) -> ProjectMyCollectiveParticipation {
        let total_power = power.map_or(0, |record| record.total);
        let my_split = split.map_or_else(Vec::new, |record| {
            record
                .splits
                .into_iter()
                .map(|part| (part.machine, part.parts))
                .collect()
        });
        ProjectMyCollectiveParticipation {
            total_power,
            effective_weights: validators
                .into_iter()
                .filter(|validator| validator.member == member)
                .map(|validator| (MachineId(validator.machine_key.0), validator.voting_power))
                .collect(),
            my_split,
            status,
            status_message: status,
            halted_message: halted.map(|_| ProjectSharingNotice::NoEligibleValidators),
            halted,
        }
    }

    pub(super) fn split_submission_status(status: SubmissionStatus) -> MemberParticipationStatus {
        match status {
            SubmissionStatus::Committed { .. } => MemberParticipationStatus::Committed,
            SubmissionStatus::Rejected { .. } => MemberParticipationStatus::Rejected,
            SubmissionStatus::Absent | SubmissionStatus::Pending => MemberParticipationStatus::Pending,
        }
    }

    pub(super) async fn set_split(
        &self,
        project_id: &str,
        parts: Vec<(MachineId, u32)>,
    ) -> Result<ProjectMyCollectiveParticipation, ProjectError> {
        let binding = self.binding(project_id).await?;
        let identity = self.identity().await?;
        let member = identity.user_id.ok_or(ProjectError::SharingPending)?;
        let _member_record = self.member(binding.domain, member).await?;
        let current = dispatch_get_member_power(
            &self.context,
            GetMemberPowerInput {
                domain: binding.domain,
                member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let authority = dispatch_get_member_authority(
            &self.context,
            GetMemberAuthorityInput {
                domain: binding.domain,
                member,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .authority
        .ok_or(ProjectError::SharingPending)?;
        if parts.is_empty()
            || parts.iter().any(|(_, value)| *value == 0)
            || parts.iter().enumerate().any(|(index, (machine, _))| {
                parts[..index]
                    .iter()
                    .any(|(previous, _)| previous == machine)
            })
            || parts.iter().any(|(machine, _)| {
                !authority
                    .certified_machines
                    .iter()
                    .any(|certificate| certificate.machine == *machine)
            })
        {
            return Err(ProjectError::SharingSplitInvalid);
        }
        let previous_revision = current.split.as_ref().map_or(0, |record| record.revision);
        let revision = previous_revision
            .checked_add(1)
            .ok_or(ProjectError::SharingPending)?;
        let body = MemberValidatorSplitChanged {
            domain: binding.domain,
            member,
            revision,
            previous_revision,
            splits: parts
                .into_iter()
                .map(|(machine, parts)| ValidatorSplitPart {
                    machine,
                    parts: u64::from(parts),
                })
                .collect(),
        };
        let root_status = self
            .enclave
            .as_ref()
            .ok_or(ProjectError::SharingPending)?
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| ProjectError::SharingEnclave(Box::new(error)))?
            .status;
        let root_is_member_root = matches!(root_status, RootStatus::Unlocked { public_key }
            if identity.local_root_public_key == Some(public_key) && authority.root == PublicKey(public_key));
        let signed_bytes = if root_is_member_root {
            self.root_signer
                .as_ref()
                .ok_or(ProjectError::SharingPending)?
                .sign_root_record(SignRootRecordInput {
                    domain: binding.domain,
                    record: RootRecord::MemberValidatorSplitChanged(body),
                })
                .await
                .map_err(|error| match error {
                    EnclaveError::RootSigningLocked | EnclaveError::RootNotUnlocked => ProjectError::SharingRootLocked,
                    error => ProjectError::SharingEnclave(Box::new(error)),
                })?
                .signed_bytes
        } else {
            let machine = self
                .machine_signer
                .as_ref()
                .and_then(ServiceReader::get)
                .ok_or(ProjectError::SharingPending)?;
            machine
                .sign_machine_record(SignMachineRecordInput {
                    domain: binding.domain,
                    record: SignableMachineRecord::MemberValidatorSplitChanged(body),
                })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .signed_bytes
        };
        let record = serde_json::from_slice(&signed_bytes).map_err(ProjectError::SharingSerialization)?;
        let submitted = dispatch_submit_member_validator_split_changed(
            &self.context,
            SubmitMemberValidatorSplitChangedInput {
                domain: binding.domain,
                record,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?;
        let status = dispatch_get_submission_status(
            &self.context,
            GetSubmissionStatusInput {
                domain: binding.domain,
                event_id: submitted.event_id,
            },
        )
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .status;
        let result_status = Self::split_submission_status(status);
        self.participation(binding.domain, member, result_status)
            .await
    }

    pub(super) async fn read_participation(
        &self,
        project_id: &str,
    ) -> Result<ProjectMyCollectiveParticipation, ProjectError> {
        let binding = self.binding(project_id).await?;
        let identity = self.identity().await?;
        let member = identity.user_id.ok_or(ProjectError::SharingPending)?;
        self.member(binding.domain, member).await?;
        self.participation(binding.domain, member, MemberParticipationStatus::Committed)
            .await
    }
}
