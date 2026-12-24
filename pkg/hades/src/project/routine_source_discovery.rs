//! Scoped discovery of routine source identities on one machine.

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use tyto::{
    ConnectionRecord, HookDiscovery, HookProvider, HooksDiscoverSourcesInput, HooksManagementService,
    ListConnectionsInput, dispatch_list_connections,
};

use super::delegation::client::DelegationPeer;
use super::messages::{DiscoverProjectRoutineSourcesInput, RoutineSourcesDiscoveredOutput};
use super::remote_build::authorized_machines;
use super::routine_sources::{DiscoveredRoutineSource, RoutineSourceDiscovery, RoutineSourceKind};
use super::types::ProjectError;

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Local,
    Forward(MachineIssuerId),
    Refused,
}

fn route(local: &MachineIssuerId, input: &DiscoverProjectRoutineSourcesInput, authorized: bool) -> Route {
    if &input.requester != local {
        if !authorized || input.target.as_ref().is_some_and(|target| target != local) {
            return Route::Refused;
        }
        return Route::Local;
    }
    match &input.target {
        Some(target) if target != local => Route::Forward(target.clone()),
        _ => Route::Local,
    }
}

fn hook_discovery(discovery: HookDiscovery) -> RoutineSourceDiscovery {
    match discovery {
        HookDiscovery::Unavailable => RoutineSourceDiscovery::Unavailable,
        HookDiscovery::Available { sources } => RoutineSourceDiscovery::Available {
            sources: sources
                .into_iter()
                .map(|source| DiscoveredRoutineSource::Webhook {
                    id: source.id.0.to_string(),
                    provider: match source.provider {
                        HookProvider::GitHub => "github",
                    }
                    .into(),
                    repository_identity: source.repository,
                    display_name: source.display_name,
                    available: source.available,
                })
                .collect(),
        },
    }
}

fn connection_source(connection: ConnectionRecord) -> DiscoveredRoutineSource {
    DiscoveredRoutineSource::Connection {
        id: connection.id.0.to_string(),
        display_name: connection.display_name,
        provider_type: connection.provider.to_string(),
        available: connection.enabled,
    }
}

fn peer_answer(
    machine: &MachineIssuerId,
    answer: Option<RoutineSourcesDiscoveredOutput>,
) -> RoutineSourcesDiscoveredOutput {
    match answer {
        Some(answer) if answer.machine.eq_ignore_ascii_case(&machine.to_string()) => answer,
        _ => RoutineSourcesDiscoveredOutput {
            machine: machine.to_string(),
            discovery: RoutineSourceDiscovery::Unavailable,
        },
    }
}

/// Discover only identities, answering locally or forwarding once to the selected machine.
pub(super) async fn discover_routine_sources(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<DelegationPeer>,
    hooks: ServiceReader<dyn HooksManagementService>,
    input: DiscoverProjectRoutineSourcesInput,
) -> Result<RoutineSourcesDiscoveredOutput, ProjectError> {
    let local = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status
        .transport_identity;
    let authorized = if input.requester == local {
        true
    } else {
        authorized_machines(context, config_dir)
            .await?
            .iter()
            .any(|machine| {
                machine
                    .machine_id
                    .eq_ignore_ascii_case(&input.requester.to_string())
            })
    };
    match route(&local, &input, authorized) {
        Route::Refused => Err(ProjectError::RoutineSourceDiscoveryRefused),
        Route::Forward(target) => {
            let answer = if let Some(peer) = peer {
                peer.call(
                    target.clone(),
                    "discoverProjectRoutineSources",
                    DiscoverProjectRoutineSourcesInput {
                        requester: local,
                        kind: input.kind,
                        target: None,
                    },
                )
                .await
                .ok()
            } else {
                None
            };
            Ok(peer_answer(&target, answer))
        }
        Route::Local => {
            let discovery = match input.kind {
                RoutineSourceKind::Webhook => match hooks.get() {
                    Some(service) => match service.discover_sources(HooksDiscoverSourcesInput {}).await {
                        Ok(output) => hook_discovery(output.discovery),
                        Err(_) => RoutineSourceDiscovery::Unavailable,
                    },
                    None => RoutineSourceDiscovery::Unavailable,
                },
                RoutineSourceKind::TytoMessage => {
                    match dispatch_list_connections(context, ListConnectionsInput {}).await {
                        Ok(output) => RoutineSourceDiscovery::Available {
                            sources: output
                                .connections
                                .into_iter()
                                .map(connection_source)
                                .collect(),
                        },
                        Err(_) => RoutineSourceDiscovery::Unavailable,
                    }
                }
            };
            Ok(RoutineSourcesDiscoveredOutput {
                machine: local.to_string(),
                discovery,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aves::utils::uuid::SpectaUuid;
    use tyto::{ConnectionTransport, HookSourceSummary, ListenerType, RetentionDuration, TelegramConfig};
    use uuid::Uuid;

    fn machine(byte: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[byte; 32]).public())
    }

    fn input(requester: MachineIssuerId, target: Option<MachineIssuerId>) -> DiscoverProjectRoutineSourcesInput {
        DiscoverProjectRoutineSourcesInput {
            requester,
            kind: RoutineSourceKind::Webhook,
            target,
        }
    }

    #[test]
    fn local_and_forwarded_requests_follow_one_hop_policy() {
        let local = machine(1);
        let remote = machine(2);
        let third = machine(3);
        assert_eq!(route(&local, &input(local.clone(), None), false), Route::Local);
        assert_eq!(
            route(&local, &input(local.clone(), Some(local.clone())), false),
            Route::Local
        );
        assert_eq!(
            route(&local, &input(local.clone(), Some(remote.clone())), false),
            Route::Forward(remote.clone())
        );
        assert_eq!(route(&local, &input(remote.clone(), None), true), Route::Local);
        assert_eq!(route(&local, &input(remote.clone(), Some(third)), true), Route::Refused);
        assert_eq!(route(&local, &input(remote, None), false), Route::Refused);
    }

    #[test]
    fn discovery_refusal_has_its_own_code_and_message() {
        let error = ProjectError::RoutineSourceDiscoveryRefused;
        assert_eq!(error.rpc_code(), "routine_source_discovery_refused");
        assert!(!error.to_string().to_lowercase().contains("build"));
    }

    #[test]
    fn unavailable_is_not_empty_and_wrong_server_is_rejected() {
        assert_eq!(
            hook_discovery(HookDiscovery::Unavailable),
            RoutineSourceDiscovery::Unavailable
        );
        assert_eq!(
            hook_discovery(HookDiscovery::Available { sources: vec![] }),
            RoutineSourceDiscovery::Available { sources: vec![] }
        );
        let target = machine(1);
        let other = RoutineSourcesDiscoveredOutput {
            machine: machine(2).to_string(),
            discovery: RoutineSourceDiscovery::Available { sources: vec![] },
        };
        assert_eq!(
            peer_answer(&target, Some(other)).discovery,
            RoutineSourceDiscovery::Unavailable
        );
        assert_eq!(
            peer_answer(&target, None).discovery,
            RoutineSourceDiscovery::Unavailable
        );
    }

    #[test]
    fn projected_hook_contains_only_source_identity() {
        let source = HookSourceSummary {
            id: SpectaUuid(Uuid::nil()),
            display_name: "name".into(),
            provider: HookProvider::GitHub,
            repository: "repo".into(),
            available: true,
            version: 1,
        };
        let json = serde_json::to_string(&hook_discovery(HookDiscovery::Available { sources: vec![source] })).unwrap();
        assert!(!json.contains("secret"));
        assert!(!json.contains("version"));
    }

    #[test]
    fn projected_connection_omits_credentials_transport_and_retention() {
        let credential = Uuid::from_u128(42);
        let connection = ConnectionRecord {
            id: SpectaUuid(Uuid::nil()),
            display_name: "name".into(),
            provider: ListenerType::Telegram,
            credential_id: SpectaUuid(credential),
            transport: ConnectionTransport::Telegram(TelegramConfig::default()),
            enabled: true,
            retention: RetentionDuration { seconds: 3600 },
        };
        let json = serde_json::to_string(&connection_source(connection)).unwrap();
        assert!(!json.contains(&credential.to_string()));
        assert!(!json.contains("credential"));
        assert!(!json.contains("transport"));
        assert!(!json.contains("retention"));
    }
}
