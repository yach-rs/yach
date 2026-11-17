use super::domain::PublishingServices;
use super::flow_nodes::NodeEvent;
use super::messages::{PublishingRequest, PublishingRequestPayload, PublishingResponse};
use super::providers::PushOutcome;
use super::types::PublishingError;
use crate::enclave::EnclavePublishingCredentialsService;
use crate::project::ProjectSudoService;
use crate::ticket::TicketSudoService;
use aves::flow::NodeExecutionId;
use aves::runtime::ServiceReader;
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::{mpsc, watch};

pub(super) struct ActiveNode {
    pub(super) cancel: watch::Sender<bool>,
    pub(super) cancelled: bool,
    pub(super) done: Option<PushOutcome>,
}

/// Owns publishing requests and the services needed by future implementations.
pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    requests: mpsc::Receiver<PublishingRequest>,
    pub(super) broadcasts: mpsc::Sender<PublishingResponse>,
    pub(super) ticket: ServiceReader<dyn TicketSudoService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) credentials: ServiceReader<dyn EnclavePublishingCredentialsService>,
    nodes: mpsc::Receiver<NodeEvent>,
    pub(super) node_sender: mpsc::Sender<NodeEvent>,
    pub(super) initialized: bool,
    pub(super) active: HashMap<NodeExecutionId, ActiveNode>,
}

impl Actor {
    pub(super) fn new(
        config_dir: PathBuf,
        requests: mpsc::Receiver<PublishingRequest>,
        broadcasts: mpsc::Sender<PublishingResponse>,
        services: PublishingServices,
        nodes: mpsc::Receiver<NodeEvent>,
        node_sender: mpsc::Sender<NodeEvent>,
    ) -> Self {
        let PublishingServices {
            ticket,
            project,
            credentials,
        } = services;
        Self {
            config_dir,
            requests,
            broadcasts,
            ticket,
            project,
            credentials,
            nodes,
            node_sender,
            initialized: false,
            active: HashMap::new(),
        }
    }

    async fn handle_node_event(&mut self, event: NodeEvent) {
        match event {
            NodeEvent::Start { context, reply } => self.start_node(context, reply).await,
            NodeEvent::Tick { correlation, reply } => self.tick_node(correlation, reply).await,
            NodeEvent::Cancel { correlation, reply } => self.cancel_node(correlation, reply).await,
            NodeEvent::Completed {
                node_execution_id,
                outcome,
            } => self.complete_node(node_execution_id, outcome).await,
        }
    }

    async fn handle_message(
        &mut self,
        payload: PublishingRequestPayload,
    ) -> Result<PublishingResponse, PublishingError> {
        match payload {
            PublishingRequestPayload::ListProviders => Ok(PublishingResponse::ProvidersListed {
                providers: self.list_providers().await?,
            }),
            PublishingRequestPayload::CreateProfile {
                name,
                provider,
                settings,
            } => Ok(PublishingResponse::ProfileCreated {
                profile: self.create_profile(name, provider, settings).await?,
            }),
            PublishingRequestPayload::UpdateProfile { id, name, settings } => Ok(PublishingResponse::ProfileUpdated {
                profile: self.update_profile(id, name, settings).await?,
            }),
            PublishingRequestPayload::DeleteProfile { id } => {
                self.delete_profile(id).await?;
                Ok(PublishingResponse::ProfileDeleted)
            }
            PublishingRequestPayload::ListProfiles { project_id } => {
                let (profiles, facts) = self.list_profiles(project_id).await?;
                Ok(PublishingResponse::ProfilesListed { profiles, facts })
            }
            PublishingRequestPayload::SetProfileProjects {
                profile_id,
                project_ids,
            } => {
                self.set_profile_projects(profile_id, project_ids).await?;
                Ok(PublishingResponse::ProfileProjectsSet)
            }
            PublishingRequestPayload::ListProfileProjects { profile_id } => {
                Ok(PublishingResponse::ProfileProjectsListed {
                    project_ids: self.list_profile_projects(profile_id).await?,
                })
            }
            PublishingRequestPayload::Materialize { profile_id, project_id } => Ok(PublishingResponse::Materialized {
                materialized: self.materialize(profile_id, project_id).await?,
            }),
            PublishingRequestPayload::ListCredentialMetadata => Ok(PublishingResponse::CredentialMetadataListed {
                credentials: self.list_credential_metadata().await?,
            }),
            PublishingRequestPayload::ListOutcomes { ticket_id } => Ok(PublishingResponse::OutcomesListed {
                operations: self.list_outcomes(ticket_id).await?,
            }),
            PublishingRequestPayload::SetCredentialGrant {
                credential_id,
                project_id,
            } => {
                self.set_credential_grant(credential_id, project_id).await?;
                Ok(PublishingResponse::CredentialGrantSet)
            }
            PublishingRequestPayload::RemoveCredentialGrant {
                credential_id,
                project_id,
            } => {
                self.remove_credential_grant(credential_id, project_id)
                    .await?;
                Ok(PublishingResponse::CredentialGrantRemoved)
            }
            PublishingRequestPayload::ListCredentialGrants {
                credential_id,
                project_id,
            } => Ok(PublishingResponse::CredentialGrantsListed {
                grants: self
                    .list_credential_grants(credential_id, project_id)
                    .await?,
            }),
        }
    }
}

/// Drives requests until the bus handler closes.
pub(super) async fn run_actor(mut actor: Actor) {
    loop {
        tokio::select! {
            Some(request) = actor.requests.recv() => {
                let _ = request.reply_to.send(actor.handle_message(request.payload).await);
            }
            Some(event) = actor.nodes.recv() => actor.handle_node_event(event).await,
            else => break,
        }
    }
}

#[cfg(test)]
mod tests;
