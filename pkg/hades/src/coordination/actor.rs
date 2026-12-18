use std::sync::Arc;

use aves::coordination::messages::SignMachineRecordInput;
use aves::coordination::{
    CoordinationAppService, CoordinationError, CoordinationSigningService, DomainId, MachineRecordEnvelope,
};
use aves::runtime::ServiceReader;
use serde_json::Value;
use tokio::sync::mpsc;

use super::machine_policy::SignableMachineRecord;
use super::messages::{
    YachCoordinationRequest, YachCoordinationRequestPayload as Request, YachCoordinationResponse as Response,
};
use super::registry::CoordinationRegistry;
use super::transaction::CoordinationTransaction as Transaction;
use super::types::YachCoordinationError;

/// Routes typed business operations to the chain host and its live projection.
pub(super) struct Actor {
    requests: mpsc::Receiver<YachCoordinationRequest>,
    app_service: ServiceReader<CoordinationAppService>,
    machine_signing: ServiceReader<dyn CoordinationSigningService>,
    registry: Arc<CoordinationRegistry>,
}

impl Actor {
    pub(super) fn new(
        requests: mpsc::Receiver<YachCoordinationRequest>,
        app_service: ServiceReader<CoordinationAppService>,
        machine_signing: ServiceReader<dyn CoordinationSigningService>,
        registry: Arc<CoordinationRegistry>,
    ) -> Self {
        Self {
            requests,
            app_service,
            machine_signing,
            registry,
        }
    }

    async fn handle_message(&self, request: Request) -> Result<Response, YachCoordinationError> {
        match request {
            Request::SignMachineRecord { domain, record } => self.sign(domain, record).await,
            Request::SubmitChangeRegistered { domain, record } => {
                self.submit(domain, Transaction::ChangeRegistered(record))
                    .await
            }
            Request::SubmitShareGrantChanged { domain, record } => {
                self.submit(domain, Transaction::ShareGrantChanged(record))
                    .await
            }
            Request::SubmitStoryPublished { domain, record } => {
                self.submit(domain, Transaction::StoryPublished(record))
                    .await
            }
            Request::SubmitEnvelopeAddition { domain, record } => {
                self.submit(domain, Transaction::EnvelopeAddition(record))
                    .await
            }
            Request::SubmitVerificationReport { domain, record } => {
                self.submit(domain, Transaction::VerificationReport(record))
                    .await
            }
            Request::RegisterCollectiveOwner { domain, record } => {
                self.submit(domain, Transaction::OwnerRegistration(record))
                    .await
            }
            Request::SubmitInvitation { domain, record } => {
                self.submit(domain, Transaction::Invitation(Box::new(record)))
                    .await
            }
            Request::SubmitMembershipDecision { domain, record } => {
                self.submit(domain, Transaction::MembershipDecision(Box::new(record)))
                    .await
            }
            Request::SubmitSharingNotice { domain, record } => {
                self.submit(domain, Transaction::SharingNotice(Box::new(record)))
                    .await
            }
            Request::SubmitMemberRemoved { domain, record } => {
                self.submit(domain, Transaction::MemberRemoved(record))
                    .await
            }
            Request::SubmitMemberPowerChanged { domain, record } => {
                self.submit(domain, Transaction::MemberPowerChanged(record))
                    .await
            }
            Request::SubmitMemberValidatorSplitChanged { domain, record } => {
                self.submit(domain, Transaction::MemberValidatorSplitChanged(record))
                    .await
            }
            Request::SubmitChainPolicyChanged { domain, record } => {
                self.submit(domain, Transaction::ChainPolicyChanged(record))
                    .await
            }
            Request::SubmitAcceptance { domain, record } => {
                self.submit(domain, Transaction::Acceptance(Box::new(record)))
                    .await
            }
            Request::SubmitMemberMachineCertUpdate { domain, record } => {
                self.submit(domain, Transaction::MemberMachineCertUpdate(Box::new(record)))
                    .await
            }
            Request::SubmitMemberAuthorityUpdated { domain, record } => {
                self.submit(domain, Transaction::MemberAuthorityUpdated(record))
                    .await
            }
            Request::RegisterUser { domain, record } => {
                self.submit(domain, Transaction::UserRegistered(record))
                    .await
            }
            Request::RotateUserEncryptionKey { domain, record } => {
                self.submit(domain, Transaction::UserEncRotated(record))
                    .await
            }
            Request::RotateUserRootKey { domain, record } => {
                self.submit(domain, Transaction::UserRootRotated(record))
                    .await
            }
            Request::LinkUserSuccessor { domain, record } => {
                self.submit(domain, Transaction::UserSuccessorLinked(record))
                    .await
            }
            Request::RevokeUser { domain, record } => self.submit(domain, Transaction::UserRevoked(record)).await,
            Request::RegisterMachine { domain, record } => {
                self.submit(domain, Transaction::MachineRegistered(record))
                    .await
            }
            Request::BindMachine { domain, record } => self.submit(domain, Transaction::MachineBound(record)).await,
            Request::UnbindMachine { domain, record } => {
                self.submit(domain, Transaction::MachineUnbound(record))
                    .await
            }
            Request::CreateExecution { domain, record } => {
                self.submit(domain, Transaction::ExecutionCreated(record))
                    .await
            }
            Request::LandExecution { domain, record } => {
                self.submit(domain, Transaction::ExecutionLanded(record))
                    .await
            }
            Request::CancelExecution { domain, record } => {
                self.submit(domain, Transaction::ExecutionCancelled(record))
                    .await
            }
            Request::ActivateSchema { domain, record } => {
                self.submit(domain, Transaction::SchemaActivated(record))
                    .await
            }
            Request::Regenesis { domain, record } => self.submit(domain, Transaction::Regenesis(record)).await,
            Request::ListChanges { domain } => Ok(Response::Changes {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_changes())?,
            }),
            Request::GetChange { domain, change_id } => Ok(Response::Change {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_change(domain, change_id))?,
            }),
            Request::ListShareGrants {
                domain,
                scope,
                recipient,
            } => Ok(Response::ShareGrants {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_share_grants(scope, recipient))?,
            }),
            Request::ListPublications { domain } => Ok(Response::Publications {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_publications())?,
            }),
            Request::GetPublication { domain, key } => Ok(Response::Publication {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_publication(key))?,
            }),
            Request::ListEnvelopeAdditions { domain, key } => Ok(Response::EnvelopeAdditions {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_envelope_additions(key))?,
            }),
            Request::ListVerificationReports { domain } => Ok(Response::VerificationReports {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_verification_reports())?,
            }),
            Request::ListSharingNotices { domain, target_user } => Ok(Response::SharingNotices {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_sharing_notices(target_user))?,
            }),
            Request::GetSharingNotice { domain, key } => Ok(Response::SharingNotice {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_sharing_notice(key))?,
            }),
            Request::GetMemberAuthority { domain, member } => Ok(Response::MemberAuthority {
                authority: self
                    .registry
                    .with_projection(domain, |p| p.get_member_authority(member))?,
            }),
            Request::ListMembers { domain } => Ok(Response::Members {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_members())?,
            }),
            Request::ListInvitationsForUser { domain, target_user } => Ok(Response::Invitations {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_invitations_for_user(target_user))?,
            }),
            Request::GetMemberPower { domain, member } => {
                let (power, split) = self
                    .registry
                    .with_projection(domain, |p| p.get_member_power(member))?;
                Ok(Response::MemberPower { power, split })
            }
            Request::GetChainPolicy { domain } => Ok(Response::ChainPolicy {
                policy: self
                    .registry
                    .with_projection(domain, |p| p.get_chain_policy())?,
            }),
            Request::GetUser { domain, user } => Ok(Response::User {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_user(user))??,
            }),
            Request::GetMachine { domain, machine } => Ok(Response::Machine {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_machine(machine))??,
            }),
            Request::ListMachines { domain } => Ok(Response::MachinesList {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_machines())??,
            }),
            Request::GetExecution { domain, execution } => Ok(Response::Execution {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_execution(execution))??,
            }),
            Request::ListExecutions { domain } => Ok(Response::ExecutionsList {
                records: self
                    .registry
                    .with_projection(domain, |p| p.list_executions())??,
            }),
            Request::GetSchema { domain, at } => Ok(Response::Schema {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_schema(at))??,
            }),
            Request::GetSchemaHistory { domain } => Ok(Response::SchemaHistory {
                records: self
                    .registry
                    .with_projection(domain, |p| p.get_schema_history())??,
            }),
            Request::GetRegenesis { domain } => Ok(Response::Regenesis {
                record: self
                    .registry
                    .with_projection(domain, |p| p.get_regenesis())??,
            }),
        }
    }

    async fn submit(&self, domain: DomainId, transaction: Transaction) -> Result<Response, YachCoordinationError> {
        let payload = transaction.to_payload()?;
        let service = self
            .app_service
            .get()
            .ok_or(CoordinationError::PeerServicesPending)?;
        let event_id = service.submit(domain, payload).await?;
        Ok(Response::TransactionSubmitted { event_id })
    }

    async fn sign(&self, domain: DomainId, record: SignableMachineRecord) -> Result<Response, YachCoordinationError> {
        let value = serde_json::to_value(record)?;
        let Value::Object(variants) = value else {
            return Err(CoordinationError::Encoding.into());
        };
        if variants.len() != 1 {
            return Err(CoordinationError::Encoding.into());
        }
        let (kind, record) = variants
            .into_iter()
            .next()
            .ok_or(CoordinationError::Encoding)?;
        let service = self
            .machine_signing
            .get()
            .ok_or(CoordinationError::PeerServicesPending)?;
        let signed = service
            .sign_machine_record(SignMachineRecordInput {
                domain,
                record: MachineRecordEnvelope { kind, record },
            })
            .await?;
        Ok(Response::SignedMachineRecord {
            signed_bytes: signed.signed_bytes,
            event_id: signed.event_id,
        })
    }
}

/// Serves requests in arrival order until the generated handler closes the channel.
pub(super) async fn run_actor(mut actor: Actor) {
    while let Some(request) = actor.requests.recv().await {
        let result = actor.handle_message(request.payload).await;
        let _ = request.reply_to.send(result);
    }
}

#[cfg(test)]
mod tests;
