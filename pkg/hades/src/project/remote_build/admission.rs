use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::bus::RemoteOperationError;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::journal::{Journal, RemoteRole};
use crate::project::actor::Actor;
use crate::project::delegation::client::{DelegationClientError, DelegationPeer};
use crate::project::machine_ops::READ_PAIRING_INTENT_SQL;
use crate::project::messages::{
    AdmitRemoteBuildInput, ConfirmRemoteBuildAdmissionInput, ProjectRequest, ProjectRequestPayload, ProjectResponse,
    RemoteBuildAdmissionConfirmedOutput, RemoteBuildAdmittedOutput,
};
use crate::project::types::ProjectError;
use crate::ticket::{AdmissionVerdict, ConfirmBuildAdmissionInput, TicketId, TicketSudoService};
use crate::utils::database::open_local_db;
use crate::workshop::BuildStep;

/// The authenticated origin of a build request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BuildRequester {
    User,
    Session { session_id: DiscussSessionId },
}

/// Durable authority-side admission state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AdmissionState {
    Admitted,
    Withdrawn,
}

/// Delegation binding for an admission.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDelegation {
    pub delegation_id: Uuid,
    pub execution_id: FlowExecutionId,
}

/// Frozen authority-side identity of a remote build.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionRecord {
    pub run_id: Uuid,
    pub ticket_id: Option<TicketId>,
    pub stage_number: Option<u32>,
    pub build_id: Uuid,
    pub build_name: String,
    pub steps: Vec<BuildStep>,
    pub answers: BTreeMap<String, String>,
    pub requester: BuildRequester,
    pub authority: String,
    pub source_machine: String,
    pub workspace_identity: String,
    pub target_machine: String,
    pub delegation: Option<RemoteDelegation>,
}

/// An executor confirmation; unavailable is not a withdrawal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Confirmation {
    Admitted,
    Withdrawn,
    Unavailable,
}

/// Whether admission reached its next owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AdmissionHandoff {
    Delivered,
    NotWritten,
    Pending,
}

/// An available machine that can be selected as a build target.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildTargetMachine {
    pub machine_id: String,
    pub name: String,
}

/// The local machine is not an admitted remote peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::project) enum MachineStanding {
    Local,
    AuthorizedRemote,
    NotAuthorized,
}

fn same_user_complete(intent: &str, candidate: i64, phase: &str) -> bool {
    intent == "same_user" && candidate == 1 && phase == "complete"
}

fn remote_candidates<'a>(local: &str, admitted: &'a [String]) -> impl Iterator<Item = &'a String> {
    let local = local.to_owned();
    admitted
        .iter()
        .filter(move |id| !id.eq_ignore_ascii_case(&local))
}

pub(in crate::project) async fn authorized_machines(
    context: &BusRpcContext,
    config: &Path,
) -> Result<Vec<BuildTargetMachine>, ProjectError> {
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status;
    let local = status.transport_identity.to_string();
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut machines = Vec::new();
    for machine_id in remote_candidates(&local, &status.peers.admitted_remote_machines) {
        let mut rows = connection
            .query(READ_PAIRING_INTENT_SQL, (machine_id.as_str(),))
            .await?;
        if let Some(row) = rows.next().await?
            && same_user_complete(&row.get::<String>(0)?, row.get::<i64>(1)?, &row.get::<String>(2)?)
        {
            machines.push(BuildTargetMachine {
                name: machine_id.to_uppercase(),
                machine_id: machine_id.clone(),
            });
        }
    }
    Ok(machines)
}

impl Actor {
    pub(in crate::project) async fn spawn_record_build_admission(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let config = self.config_dir.clone();
        let peer = self.delegation_peer.clone();
        let context = self.context.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::RecordBuildAdmission { record } = request.payload else {
                    unreachable!()
                };
                Journal::create(&config, RemoteRole::Authority, &record).await?;
                if record.delegation.is_some()
                    && !record
                        .source_machine
                        .eq_ignore_ascii_case(&record.authority)
                {
                    Journal::create(&config, RemoteRole::Mirror, &record).await?;
                    let mirror = Journal::read(&config, record.run_id, RemoteRole::Mirror)
                        .await?
                        .ok_or(ProjectError::RemoteBuildInvalid)?;
                    if mirror.record != record {
                        return Err(ProjectError::RemoteBuildRefused);
                    }
                }
                let row = Journal::read(&config, record.run_id, RemoteRole::Authority)
                    .await?
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                if row.record != record {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                if row.admission_state != Some(AdmissionState::Admitted) {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                if row.handoff == Some(AdmissionHandoff::Delivered) {
                    return Ok(ProjectResponse::BuildAdmissionRecorded {
                        handoff: AdmissionHandoff::Delivered,
                    });
                }
                let target = record
                    .target_machine
                    .parse::<MachineIssuerId>()
                    .map_err(|_| ProjectError::RemoteBuildRefused)?;
                Journal::set_handoff(&config, record.run_id, AdmissionHandoff::Pending).await?;
                if record
                    .target_machine
                    .eq_ignore_ascii_case(&local_identity(&context).await?)
                {
                    if record.delegation.is_none()
                        || !authorized_machines(&context, &config)
                            .await?
                            .iter()
                            .any(|machine| {
                                machine
                                    .machine_id
                                    .eq_ignore_ascii_case(&record.source_machine)
                            })
                    {
                        return Err(ProjectError::RemoteBuildRefused);
                    }
                    let created = Journal::create(&config, RemoteRole::Executor, &record).await?;
                    let executor = Journal::read(&config, record.run_id, RemoteRole::Executor)
                        .await?
                        .ok_or(ProjectError::RemoteBuildInvalid)?;
                    if executor.record != record {
                        return Err(ProjectError::RemoteBuildRefused);
                    }
                    if created {
                        Journal::append_ledger(
                            &config,
                            record.run_id,
                            RemoteRole::Executor,
                            "admitted",
                            &record.authority,
                        )
                        .await?;
                    }
                    Journal::set_handoff(&config, record.run_id, AdmissionHandoff::Delivered).await?;
                    return Ok(ProjectResponse::BuildAdmissionRecorded {
                        handoff: AdmissionHandoff::Delivered,
                    });
                }
                let Some(peer) = peer else {
                    return Ok(ProjectResponse::BuildAdmissionRecorded {
                        handoff: AdmissionHandoff::Pending,
                    });
                };
                let response: Result<RemoteBuildAdmittedOutput, _> = peer
                    .call(
                        target,
                        "admitRemoteBuild",
                        AdmitRemoteBuildInput {
                            requester: record.authority.clone(),
                            record,
                        },
                    )
                    .await;
                let handoff = if response.is_ok() {
                    Journal::set_handoff(&config, row.record.run_id, AdmissionHandoff::Delivered).await?;
                    AdmissionHandoff::Delivered
                } else {
                    AdmissionHandoff::Pending
                };
                Ok(ProjectResponse::BuildAdmissionRecorded { handoff })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_confirm_remote_build_admission(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let config = self.config_dir.clone();
        let tickets = self.tickets.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::ConfirmRemoteBuildAdmission { requester, run_id } = request.payload else {
                    unreachable!()
                };
                let row = Journal::read(&config, run_id, RemoteRole::Authority)
                    .await?
                    .ok_or(ProjectError::RemoteBuildRefused)?;
                if !row.record.target_machine.eq_ignore_ascii_case(&requester) {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                if row.admission_state == Some(AdmissionState::Withdrawn) {
                    return Ok(ProjectResponse::RemoteBuildAdmissionConfirmed {
                        state: AdmissionState::Withdrawn,
                    });
                }
                if row.admission_state != Some(AdmissionState::Admitted) {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let service = tickets.get().ok_or(ProjectError::RemoteUnavailable)?;
                let answer = service
                    .confirm_build_admission(ConfirmBuildAdmissionInput { record: row.record })
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?;
                let state = match answer.verdict {
                    AdmissionVerdict::Holds => AdmissionState::Admitted,
                    AdmissionVerdict::Refused => {
                        Journal::set_admission_state(&config, run_id, AdmissionState::Withdrawn).await?;
                        AdmissionState::Withdrawn
                    }
                    AdmissionVerdict::Unavailable => return Err(ProjectError::RemoteUnavailable),
                };
                let current = Journal::read(&config, run_id, RemoteRole::Authority)
                    .await?
                    .ok_or(ProjectError::RemoteBuildRefused)?;
                let state = if current.admission_state == Some(AdmissionState::Withdrawn) {
                    AdmissionState::Withdrawn
                } else {
                    state
                };
                Ok(ProjectResponse::RemoteBuildAdmissionConfirmed { state })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

/// Cloneable inputs for admission checks performed in spawned executor tasks.
pub(super) struct AdmissionChecks {
    context: BusRpcContext,
    config: PathBuf,
    peer: Option<DelegationPeer>,
    tickets: ServiceReader<dyn TicketSudoService>,
}

impl AdmissionChecks {
    pub(super) fn new(actor: &Actor) -> Self {
        Self {
            context: actor.context.clone(),
            config: actor.config_dir.clone(),
            peer: actor.delegation_peer.clone(),
            tickets: actor.tickets.clone(),
        }
    }

    pub(super) async fn confirm_with_authority(&self, authority: &str, run_id: Uuid) -> Confirmation {
        if self
            .local_identity()
            .await
            .is_ok_and(|local| local.eq_ignore_ascii_case(authority))
        {
            let Ok(Some(row)) = Journal::read(&self.config, run_id, RemoteRole::Authority).await else {
                return Confirmation::Unavailable;
            };
            if row.admission_state == Some(AdmissionState::Withdrawn) {
                return Confirmation::Withdrawn;
            }
            if row.admission_state != Some(AdmissionState::Admitted) {
                return Confirmation::Unavailable;
            }
            let Some(tickets) = self.tickets.get() else {
                return Confirmation::Unavailable;
            };
            return match tickets
                .confirm_build_admission(ConfirmBuildAdmissionInput { record: row.record })
                .await
            {
                Ok(answer) if answer.verdict == AdmissionVerdict::Holds => {
                    match Journal::read(&self.config, run_id, RemoteRole::Authority).await {
                        Ok(Some(current)) if current.admission_state == Some(AdmissionState::Admitted) => {
                            Confirmation::Admitted
                        }
                        Ok(Some(current)) if current.admission_state == Some(AdmissionState::Withdrawn) => {
                            Confirmation::Withdrawn
                        }
                        _ => Confirmation::Unavailable,
                    }
                }
                Ok(answer) if answer.verdict == AdmissionVerdict::Refused => {
                    if Journal::set_admission_state(&self.config, run_id, AdmissionState::Withdrawn)
                        .await
                        .is_ok()
                    {
                        Confirmation::Withdrawn
                    } else {
                        Confirmation::Unavailable
                    }
                }
                _ => Confirmation::Unavailable,
            };
        }
        let Some(peer) = self.peer.as_ref() else {
            return Confirmation::Unavailable;
        };
        let Ok(target) = authority.parse::<MachineIssuerId>() else {
            return Confirmation::Unavailable;
        };
        let Ok(requester) = self.local_identity().await else {
            return Confirmation::Unavailable;
        };
        let answer: Result<RemoteBuildAdmissionConfirmedOutput, DelegationClientError> = peer
            .call(
                target,
                "confirmRemoteBuildAdmission",
                ConfirmRemoteBuildAdmissionInput { requester, run_id },
            )
            .await;
        confirmation_answer(answer)
    }

    /// Validate both the immutable binding and the current remote peer authorization.
    pub(super) async fn check_admission(
        &self,
        record: &AdmissionRecord,
        presenting: &str,
        staged_steps: &[BuildStep],
    ) -> Result<(), ProjectError> {
        let local = self.local_identity().await?;
        admission_matches(record, presenting, &local, staged_steps)?;
        if !authorized_machines(&self.context, &self.config)
            .await?
            .iter()
            .any(|machine| machine.machine_id.eq_ignore_ascii_case(presenting))
        {
            return Err(ProjectError::RemoteBuildRefused);
        }
        Ok(())
    }

    async fn local_identity(&self) -> Result<String, ProjectError> {
        local_identity(&self.context).await
    }
}

async fn local_identity(context: &BusRpcContext) -> Result<String, ProjectError> {
    Ok(dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status
        .transport_identity
        .to_string())
}

impl Actor {
    pub(in crate::project) async fn local_identity(&self) -> Result<String, ProjectError> {
        local_identity(&self.context).await
    }

    pub(in crate::project) async fn list_authorized_machines(&self) -> Result<Vec<BuildTargetMachine>, ProjectError> {
        authorized_machines(&self.context, &self.config_dir).await
    }

    pub(in crate::project) async fn machine_standing(&self, machine_id: &str) -> Result<MachineStanding, ProjectError> {
        if self
            .local_identity()
            .await?
            .eq_ignore_ascii_case(machine_id)
        {
            return Ok(MachineStanding::Local);
        }
        if self
            .list_authorized_machines()
            .await?
            .iter()
            .any(|machine| machine.machine_id.eq_ignore_ascii_case(machine_id))
        {
            Ok(MachineStanding::AuthorizedRemote)
        } else {
            Ok(MachineStanding::NotAuthorized)
        }
    }

    pub(in crate::project) async fn is_authorized_machine(&self, machine_id: &str) -> Result<bool, ProjectError> {
        Ok(self.machine_standing(machine_id).await? == MachineStanding::AuthorizedRemote)
    }

    pub(in crate::project) async fn spawn_list_build_targets(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let context = self.context.clone();
        let config = self.config_dir.clone();
        reads.spawn(async move {
            let result = authorized_machines(&context, &config)
                .await
                .map(|machines| ProjectResponse::BuildTargetsListed { machines });
            let _ = request.reply_to.send(result);
        });
    }
}

pub(super) fn confirmation_answer(
    answer: Result<RemoteBuildAdmissionConfirmedOutput, DelegationClientError>,
) -> Confirmation {
    match answer {
        Ok(answer) => match answer.state {
            AdmissionState::Admitted => Confirmation::Admitted,
            AdmissionState::Withdrawn => Confirmation::Withdrawn,
        },
        Err(DelegationClientError::Rejected(_)) => Confirmation::Withdrawn,
        Err(DelegationClientError::Domain(RemoteOperationError::Domain(details)))
            if details.get("code").and_then(serde_json::Value::as_str) == Some("remote_build_refused") =>
        {
            Confirmation::Withdrawn
        }
        Err(_) => Confirmation::Unavailable,
    }
}

/// Check the frozen tuple; the caller also checks the presenting peer's current standing.
pub(super) fn admission_matches(
    record: &AdmissionRecord,
    presenting: &str,
    local_identity: &str,
    staged_steps: &[BuildStep],
) -> Result<(), ProjectError> {
    if !record.source_machine.eq_ignore_ascii_case(presenting)
        || !record.target_machine.eq_ignore_ascii_case(local_identity)
        || record.steps != staged_steps
    {
        return Err(ProjectError::RemoteBuildRefused);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AdmissionRecord, BuildRequester, Confirmation, DelegationClientError, admission_matches, confirmation_answer,
        remote_candidates, same_user_complete,
    };
    use crate::workshop::BuildStep;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[test]
    fn admission_binds_source_target_and_steps() {
        let mut record = AdmissionRecord {
            run_id: Uuid::nil(),
            ticket_id: None,
            stage_number: None,
            build_id: Uuid::nil(),
            build_name: "build".into(),
            steps: vec![],
            answers: BTreeMap::new(),
            requester: BuildRequester::User,
            authority: "controller".into(),
            source_machine: "source".into(),
            workspace_identity: "workspace".into(),
            target_machine: "executor".into(),
            delegation: None,
        };
        assert!(admission_matches(&record, "source", "executor", &[]).is_ok());
        assert!(admission_matches(&record, "other", "executor", &[]).is_err());
        assert!(admission_matches(&record, "source", "other", &[]).is_err());
        let changed = [BuildStep {
            interpreter: "sh".into(),
            command: "changed".into(),
            cwd: None,
            timeout_secs: None,
        }];
        assert!(admission_matches(&record, "source", "executor", &changed).is_err());
        record.target_machine = "controller".into();
        assert!(admission_matches(&record, "source", "controller", &[]).is_ok());
        assert!(admission_matches(&record, "controller", "controller", &[]).is_err());
        record.target_machine = "other".into();
        assert!(admission_matches(&record, "source", "executor", &[]).is_err());
    }

    #[test]
    fn unreachable_authority_is_not_withdrawal() {
        assert_eq!(
            confirmation_answer(Err(DelegationClientError::RemoteUnavailable)),
            Confirmation::Unavailable
        );
    }

    #[test]
    fn domain_refusal_is_distinct_from_unavailable_policy() {
        use aves::bus::RemoteOperationError;
        use serde_json::json;
        let refused =
            DelegationClientError::Domain(RemoteOperationError::Domain(json!({"code": "remote_build_refused"})));
        let unavailable =
            DelegationClientError::Domain(RemoteOperationError::Domain(json!({"code": "remote_unavailable"})));
        assert_eq!(confirmation_answer(Err(refused)), Confirmation::Withdrawn);
        assert_eq!(confirmation_answer(Err(unavailable)), Confirmation::Unavailable);
    }

    #[test]
    fn pairing_requires_same_user_candidate_and_complete_grant() {
        assert!(same_user_complete("same_user", 1, "complete"));
        assert!(!same_user_complete("sharing", 1, "complete"));
        assert!(!same_user_complete("same_user", 0, "complete"));
        assert!(!same_user_complete("same_user", 1, "pending"));
    }

    #[test]
    fn remote_candidates_exclude_local_even_if_status_contains_it() {
        let admitted = vec!["LOCAL".to_owned(), "remote".to_owned()];
        assert_eq!(
            remote_candidates("local", &admitted).collect::<Vec<_>>(),
            vec![&admitted[1]]
        );
        assert!(remote_candidates("local", &[]).next().is_none());
    }
}
