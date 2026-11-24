use super::domain::PublishingServices;
use super::flow_nodes::NodeEvent;
use super::messages::{PublishingRequest, PublishingRequestPayload, PublishingResponse, SharedEnvelopeLookup};
use super::operations::{CommittedSharedIntent, IntentStore, SharedIntent, SharedWrapKey, reconcile_shared};
use super::providers::{self, FrozenIntent, PushOutcome};
use super::types::{OperationStatus, PublishingError, SharedIntentPhase};
use crate::enclave::EnclavePublishingCredentialsService;
use crate::project::ProjectSudoService;
use crate::ticket::TicketSudoService;
use aves::bus::BusRpcContext;
use aves::coordination::{CoordinationSigningService, DomainId};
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
    pub(super) signing: ServiceReader<dyn CoordinationSigningService>,
    pub(super) bus: BusRpcContext,
    nodes: mpsc::Receiver<NodeEvent>,
    pub(super) node_sender: mpsc::Sender<NodeEvent>,
    pub(super) initialized: bool,
    pub(super) active: HashMap<NodeExecutionId, ActiveNode>,
    pub(super) coverage_events: mpsc::Receiver<CoverageEvent>,
    pub(super) coverage_sender: mpsc::Sender<CoverageEvent>,
    coverage_running: std::collections::HashSet<DomainId>,
    coverage_pending: std::collections::HashSet<DomainId>,
}

pub(super) enum CoverageEvent {
    ReconcileAll,
    ChainAdvanced(DomainId),
    Finished(DomainId, Vec<(NodeExecutionId, OperationStatus)>),
}

/// Channels and services the publishing actor is built from.
pub(super) struct ActorParams {
    pub(super) config_dir: PathBuf,
    pub(super) requests: mpsc::Receiver<PublishingRequest>,
    pub(super) broadcasts: mpsc::Sender<PublishingResponse>,
    pub(super) services: PublishingServices,
    pub(super) nodes: mpsc::Receiver<NodeEvent>,
    pub(super) node_sender: mpsc::Sender<NodeEvent>,
    pub(super) coverage_events: mpsc::Receiver<CoverageEvent>,
    pub(super) coverage_sender: mpsc::Sender<CoverageEvent>,
}

impl Actor {
    pub(super) fn new(params: ActorParams) -> Self {
        let ActorParams {
            config_dir,
            requests,
            broadcasts,
            services,
            nodes,
            node_sender,
            coverage_events,
            coverage_sender,
        } = params;
        let PublishingServices {
            bus,
            ticket,
            project,
            credentials,
            signing,
        } = services;
        Self {
            config_dir,
            requests,
            broadcasts,
            ticket,
            project,
            credentials,
            signing,
            bus,
            nodes,
            node_sender,
            initialized: false,
            active: HashMap::new(),
            coverage_events,
            coverage_sender,
            coverage_running: std::collections::HashSet::new(),
            coverage_pending: std::collections::HashSet::new(),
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

    fn handle_coverage_event(&mut self, event: CoverageEvent) {
        match event {
            CoverageEvent::ReconcileAll => {
                let config_dir = self.config_dir.clone();
                let sender = self.coverage_sender.clone();
                tokio::spawn(async move {
                    let committed = IntentStore::list_committed(&config_dir, None).await;
                    let recoverable = IntentStore::list_recoverable(&config_dir, None).await;
                    if let (Ok(committed), Ok(recoverable)) = (committed, recoverable) {
                        let domains = committed
                            .into_iter()
                            .chain(recoverable)
                            .map(|entry| entry.intent.key.domain)
                            .collect::<std::collections::BTreeSet<_>>();
                        for domain in domains {
                            let _ = sender.send(CoverageEvent::ChainAdvanced(domain)).await;
                        }
                    }
                });
            }
            CoverageEvent::Finished(domain, completed) => {
                for (id, status) in completed {
                    if let Some(outcome) = self
                        .active
                        .get_mut(&id)
                        .and_then(|active| active.done.as_mut())
                    {
                        outcome.status = status;
                    }
                }
                self.coverage_running.remove(&domain);
                if self.coverage_pending.remove(&domain) {
                    self.handle_coverage_event(CoverageEvent::ChainAdvanced(domain));
                }
            }
            CoverageEvent::ChainAdvanced(domain) => {
                if !self.coverage_running.insert(domain) {
                    self.coverage_pending.insert(domain);
                    return;
                }
                let config_dir = self.config_dir.clone();
                let bus = self.bus.clone();
                let signing = self.signing.clone();
                let sender = self.coverage_sender.clone();
                let broadcasts = self.broadcasts.clone();
                let active = self.active.keys().copied().collect();
                tokio::spawn(async move {
                    let completed = match reconcile_shared(&config_dir, &bus, &broadcasts, domain, &active).await {
                        Ok(completed) => completed,
                        Err(error) => {
                            tracing::warn!(%error, "shared publication recovery deferred");
                            Vec::new()
                        }
                    };
                    if let Ok(intents) = IntentStore::list_committed(&config_dir, Some(domain)).await {
                        for provider_name in intents
                            .iter()
                            .map(|entry| entry.provider.as_str())
                            .collect::<std::collections::BTreeSet<_>>()
                        {
                            let selected = intents
                                .iter()
                                .filter(|entry| entry.provider.as_str() == provider_name)
                                .map(|entry| CommittedSharedIntent {
                                    provider: entry.provider.clone(),
                                    intent: SharedIntent {
                                        key: entry.intent.key,
                                        frozen: entry.intent.frozen.clone(),
                                        phase: entry.intent.phase,
                                        revision: entry.intent.revision,
                                        event_id: entry.intent.event_id,
                                        signed_bytes: entry.intent.signed_bytes.clone(),
                                    },
                                })
                                .collect();
                            if let Some(provider) = providers::provider(provider_name) {
                                let _ = provider
                                    .reconcile_coverage(providers::CoverageInput {
                                        domain,
                                        intents: selected,
                                        config_dir: config_dir.clone(),
                                        bus: bus.clone(),
                                        signing: Some(signing.clone()),
                                    })
                                    .await;
                            }
                        }
                    }
                    let _ = sender
                        .send(CoverageEvent::Finished(domain, completed))
                        .await;
                });
            }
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
            PublishingRequestPayload::CheckProviderSettings { provider, settings } => {
                let result = providers::provider(&provider)
                    .ok_or(PublishingError::ProviderUnknown)
                    .and_then(|descriptor| {
                        let settings = descriptor.validate(&settings)?;
                        descriptor.materialize(&settings)
                    });
                Ok(match result {
                    Ok(configuration) => PublishingResponse::ProviderSettingsChecked {
                        valid: true,
                        error: None,
                        node_kind: Some(provider),
                        node_configuration: Some(configuration),
                    },
                    Err(error) => PublishingResponse::ProviderSettingsChecked {
                        valid: false,
                        error: Some(error.to_string()),
                        node_kind: None,
                        node_configuration: None,
                    },
                })
            }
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
            PublishingRequestPayload::ReadSharedEnvelope {
                key,
                record_root,
                target_machine,
                certificate_revision,
            } => {
                let operation_id = uuid::Uuid::from_bytes(key.operation_id);
                let Some(intent) = self.load_shared_intent(&operation_id.to_string()).await? else {
                    return Ok(PublishingResponse::SharedEnvelopeRead {
                        lookup: SharedEnvelopeLookup::Missing,
                    });
                };
                if intent.key != key {
                    return Ok(PublishingResponse::SharedEnvelopeRead {
                        lookup: SharedEnvelopeLookup::Missing,
                    });
                }
                if intent.phase != SharedIntentPhase::Committed {
                    return Ok(PublishingResponse::SharedEnvelopeRead {
                        lookup: SharedEnvelopeLookup::Pending,
                    });
                }
                let slot = SharedWrapKey {
                    publication: key,
                    record_root,
                    target: target_machine,
                    certificate_revision,
                };
                let stored = self.load_shared_wrap(&slot).await?;
                if stored.is_none() {
                    return Ok(PublishingResponse::SharedEnvelopeRead {
                        lookup: SharedEnvelopeLookup::Pending,
                    });
                }
                let operation = self
                    .load_operation(NodeExecutionId(operation_id))
                    .await?
                    .ok_or(PublishingError::OperationRecordMissing)?;
                let lookup = match providers::provider(&operation.provider) {
                    Some(provider) => {
                        provider
                            .resolve_retained_envelope(&FrozenIntent(intent.frozen), &slot, stored)
                            .await
                    }
                    None => SharedEnvelopeLookup::Missing,
                };
                Ok(PublishingResponse::SharedEnvelopeRead { lookup })
            }
        }
    }
}

/// Drives requests until the bus handler closes.
pub(super) async fn run_actor(mut actor: Actor) {
    if let Err(error) = actor.initialize_operations().await {
        tracing::warn!(%error, "publishing startup recovery deferred");
    }
    actor.handle_coverage_event(CoverageEvent::ReconcileAll);
    loop {
        tokio::select! {
            Some(request) = actor.requests.recv() => {
                let _ = request.reply_to.send(actor.handle_message(request.payload).await);
            }
            Some(event) = actor.nodes.recv() => actor.handle_node_event(event).await,
            Some(event) = actor.coverage_events.recv() => actor.handle_coverage_event(event),
            else => break,
        }
    }
}

#[cfg(test)]
mod tests;
