//! Receiver-side preparation of the Git parent for a delegated launch.
//!
//! This does not authorize or start a flow: the pinned manifest, assets, local
//! bindings and execution policy must be validated before the start boundary.

use std::future::Future;
use std::path::Path;

use agent_client_protocol::v1::schema::McpServer;
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use aves::flow::GraphNode;
use aves::machine::ContentPeer;
use aves::utils::database::connect_database;
use corv::{DiscussSettings, SessionLaunchConfig};
use gix::ObjectId;
use serde_json::Value;
use uuid::Uuid;

use super::{
    DelegationError, DelegationManifest, DelegationPhase, DelegationPurpose, DelegationTerminalEvidence, advance, read,
};
use crate::application_ui::labels::project as labels;
use crate::project::ProjectError;
use crate::project::transfer::{
    FetchError, FetchPackRequest, PackIdentity, PackSource, PublishedRepositoryPack, TransferError, TransferOutcome,
    fetch_from_peer, publish_pack, store_path,
};
use crate::project::workspace::{
    WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner, WorkspaceOwnerKind,
};
use crate::project::{GetProjectInput, dispatch_get_project};
use crate::ticket::{CapabilitySubject, ProjectId};
use crate::utils::database::open_local_db;

const TERMINAL_CHECKPOINT: &str = include_str!("queries/terminal_checkpoint.sql");
const RESULT_FREEZE: &str = include_str!("queries/result_freeze_terminal.sql");
const RESULT_PUBLISH: &str = include_str!("queries/result_publish.sql");
const RESULT_READ: &str = include_str!("queries/read.sql");
const TRIAL_TERMINAL: &str = include_str!("queries/trial_terminal.sql");
const TRIAL_FINISH: &str = include_str!("queries/trial_finish.sql");

/// Failures while preparing the receiver's locally owned Git store.
#[derive(Debug, thiserror::Error)]
pub enum ReceiverPreparationError {
    /// Reading or advancing the delegation journal failed.
    #[error(transparent)]
    Journal(#[from] DelegationError),
    /// Fetching the required pack from a peer failed.
    #[error(transparent)]
    Fetch(#[from] FetchError),
    /// Preparing the execution workspace failed.
    #[error(transparent)]
    Workspace(#[from] WorkspaceError),
    /// Required project, binding, or preparation data is invalid or unavailable.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    Invalid,
    /// The flow definition or its required configuration is invalid.
    #[error("{}", labels::DELEGATION_DEFINITION_INVALID)]
    Definition,
    /// Delegated input contains unsafe paths or configuration values.
    #[error("{}", labels::DELEGATION_UNSAFE_INPUT)]
    UnsafeInput,
    /// Provider settings are unavailable or a required provider is missing.
    #[error("{}", labels::DELEGATION_PROVIDER_UNAVAILABLE)]
    Provider,
}

/// Validate local project, provider, path and configuration facts before handing the Flow to Aves.
pub(crate) async fn validate_manifest(
    context: &BusRpcContext,
    manifest: &DelegationManifest,
    session_only_allowed: bool,
) -> Result<(), ReceiverPreparationError> {
    let project = dispatch_get_project(
        context,
        GetProjectInput {
            project_id: manifest.project_id.clone(),
        },
    )
    .await
    .map_err(|_| ReceiverPreparationError::Invalid)?
    .project;
    if project
        .local_binding
        .as_ref()
        .and_then(|binding| binding.root.as_ref())
        .is_none()
        && !session_only_allowed
    {
        return Err(ReceiverPreparationError::Invalid);
    }
    if manifest.definition.flow_id != manifest.flow_id || manifest.definition.revision <= 0 {
        return Err(ReceiverPreparationError::Definition);
    }
    if matches!(manifest.purpose, DelegationPurpose::WorkshopTrial { .. })
        && (manifest.interactive_launch.is_some()
            || manifest.interactive_subject.is_some()
            || manifest.session_name.is_some()
            || manifest.context.is_some())
    {
        return Err(ReceiverPreparationError::Invalid);
    }
    manifest
        .definition
        .graph
        .validate()
        .map_err(|_| ReceiverPreparationError::Definition)?;
    validate_interactive_inputs(
        manifest.interactive_launch.as_ref(),
        manifest.interactive_subject.as_ref(),
    )?;
    if let Some(delegated) = &manifest.context
        && (!matches!(&manifest.interactive_subject, Some(CapabilitySubject::Team(base)) if *base == delegated.leader_base)
            || delegated.skills.is_empty()
            || delegated.skills.iter().any(|skill| {
                Uuid::parse_str(&skill.work_item_id).is_err()
                    || skill.revision <= 0
                    || skill.payload.payload_version != crate::workshop::ROOM_PAYLOAD_VERSION
                    || skill.skill_id
                        != [
                            "workshop-context-",
                            &skill.work_item_id,
                            "-r",
                            &skill.revision.to_string(),
                        ]
                        .concat()
            }))
    {
        return Err(ReceiverPreparationError::Invalid);
    }
    let settings = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: "discuss".into(),
        },
    )
    .await
    .map_err(|_| ReceiverPreparationError::Provider)?;
    let settings: DiscussSettings =
        serde_json::from_value(settings.value).map_err(|_| ReceiverPreparationError::Provider)?;
    for mapping in &manifest.definition.workspace_mappings {
        if !safe_path(&mapping.directory) || (!mapping.destination.is_empty() && !safe_path(&mapping.destination)) {
            return Err(ReceiverPreparationError::UnsafeInput);
        }
    }
    let mut pending = vec![&manifest.definition.graph.root];
    while let Some(graph) = pending.pop() {
        match graph {
            GraphNode::AlwaysSucceed { child } => pending.push(child),
            GraphNode::Sequence { children }
            | GraphNode::Selector { children }
            | GraphNode::Fallback { children }
            | GraphNode::Parallel { children, .. } => pending.extend(children),
            GraphNode::Leaf { node } => {
                if !safe_value(&node.configuration)
                    || node
                        .data_space
                        .code_paths
                        .iter()
                        .chain(&node.data_space.state_paths)
                        .any(|path| !safe_path(&path.path))
                {
                    return Err(ReceiverPreparationError::UnsafeInput);
                }
                let kind = node.node_kind.as_str();
                let provider = if kind == "AgentNode" {
                    Some(
                        node.configuration
                            .get("providerName")
                            .and_then(Value::as_str)
                            .ok_or(ReceiverPreparationError::Definition)?
                            .to_owned(),
                    )
                } else if kind == "YachInteractiveSession" {
                    Some(
                        node.configuration
                            .get("provider")
                            .and_then(Value::as_str)
                            .ok_or(ReceiverPreparationError::Definition)?
                            .to_owned(),
                    )
                } else {
                    None
                };
                if provider
                    .as_ref()
                    .is_some_and(|provider| !settings.agents.contains_key(provider))
                {
                    return Err(ReceiverPreparationError::Provider);
                }
            }
        }
    }
    Ok(())
}

fn safe_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['/', '\\'])
        && !(value.as_bytes().get(1) == Some(&b':'))
        && !value.split(['/', '\\']).any(|part| part == "..")
}

fn safe_text(value: &str) -> bool {
    value.is_empty() || safe_path(value)
}

fn validate_interactive_inputs(
    launch: Option<&SessionLaunchConfig>,
    subject: Option<&CapabilitySubject>,
) -> Result<(), ReceiverPreparationError> {
    let subject_safe = subject.is_none_or(|subject| match subject {
        CapabilitySubject::Agent(id) | CapabilitySubject::Team(id) => safe_text(id),
    });
    let launch_safe = launch.is_none_or(|launch| {
        launch
            .plugin_references
            .iter()
            .all(|value| safe_text(value))
            && launch
                .cli_tools
                .iter()
                .all(|tool| tool.command.to_str().is_some_and(safe_path))
            && launch.mcp_servers.iter().all(safe_mcp_server)
    });
    if subject_safe && launch_safe {
        Ok(())
    } else {
        Err(ReceiverPreparationError::UnsafeInput)
    }
}

fn safe_mcp_server(server: &McpServer) -> bool {
    match server {
        McpServer::Stdio(server) => {
            safe_text(&server.name)
                && server.command.to_str().is_some_and(safe_path)
                && server.args.iter().all(|arg| safe_text(arg))
                && server.env.is_empty()
                && safe_meta(&server.meta)
        }
        McpServer::Http(server) => {
            safe_text(&server.name)
                && safe_endpoint(&server.url)
                && server.headers.is_empty()
                && safe_meta(&server.meta)
        }
        McpServer::Sse(server) => {
            safe_text(&server.name)
                && safe_endpoint(&server.url)
                && server.headers.is_empty()
                && safe_meta(&server.meta)
        }
        McpServer::Acp(server) => safe_text(&server.name) && safe_text(&server.server_id.0) && safe_meta(&server.meta),
        _ => false,
    }
}

fn safe_endpoint(url: &str) -> bool {
    safe_text(url) && !url.contains(['@', '?', '#'])
}

fn safe_meta(meta: &Option<serde_json::Map<String, Value>>) -> bool {
    meta.as_ref().is_none_or(|meta| meta.is_empty())
}

fn safe_value(value: &Value) -> bool {
    match value {
        Value::Object(entries) => entries.iter().all(|(key, value)| {
            let key = key.to_ascii_lowercase();
            !key.starts_with("env")
                && ![
                    "secret",
                    "password",
                    "token",
                    "api_key",
                    "apikey",
                    "credential",
                    "private_key",
                ]
                .iter()
                .any(|term| key.contains(term))
                && safe_value(value)
        }),
        Value::Array(values) => values.iter().all(safe_value),
        Value::String(value) => value.is_empty() || safe_path(value),
        _ => true,
    }
}

/// Determine the complete wanted set exclusively from the persisted grant.
fn authorized_parent(
    manifest: &DelegationManifest,
    local_machine: &MachineIssuerId,
    peer: ContentPeer,
    transfer_id: Uuid,
) -> Result<(Vec<ObjectId>, ObjectId), ReceiverPreparationError> {
    if &manifest.executor != local_machine || manifest.controller != MachineIssuerId::from(peer.0) {
        return Err(ReceiverPreparationError::Invalid);
    }
    let grant = manifest
        .transfer_grants
        .iter()
        .find(|grant| grant.transfer_id == transfer_id && &grant.requester == local_machine)
        .ok_or(ReceiverPreparationError::Invalid)?;
    let wanted = grant
        .authorized_wants
        .iter()
        .map(|value| ObjectId::from_hex(value.as_bytes()).map_err(|_| ReceiverPreparationError::Invalid))
        .collect::<Result<Vec<_>, _>>()?;
    let target = ObjectId::from_hex(manifest.base_commit.as_bytes()).map_err(|_| ReceiverPreparationError::Invalid)?;
    if !wanted.contains(&target) {
        return Err(ReceiverPreparationError::Invalid);
    }
    Ok((wanted, target))
}

/// Fetch the frozen parent into Yach's own store, without touching a project root.
/// The caller must supply the authenticated local machine identity, not a peer claim.
pub(crate) async fn fetch_launch_parent(
    config_dir: &Path,
    context: &BusRpcContext,
    local_machine: &MachineIssuerId,
    peer: ContentPeer,
    delegation_id: Uuid,
    transfer_id: Uuid,
    descriptor: PublishedRepositoryPack,
) -> Result<TransferOutcome, ReceiverPreparationError> {
    let record = read(config_dir, delegation_id)
        .await?
        .ok_or(DelegationError::NotFound)?;
    if record.phase != DelegationPhase::Prepared {
        return Err(ReceiverPreparationError::Invalid);
    }
    let (wanted, target) = authorized_parent(&record.manifest, local_machine, peer, transfer_id)?;
    let ref_name = [
        "yach/delegation/",
        &delegation_id.to_string(),
        "/",
        &transfer_id.to_string(),
    ]
    .concat();
    Ok(fetch_from_peer(
        config_dir,
        context,
        FetchPackRequest {
            peer,
            delegation_id,
            transfer_id,
            descriptor,
            wanted,
            target,
            ref_name,
        },
    )
    .await?)
}

/// Build an intent for the existing jj hook only after the exact parent ref was ingested.
/// The caller must serialize intent installation against other writers for this Flow.
pub(crate) async fn prepare_workspace_intent(
    config_dir: &Path,
    local_machine: &MachineIssuerId,
    delegation_id: Uuid,
    transfer_id: Uuid,
) -> Result<WorkspaceIntent, ReceiverPreparationError> {
    let record = read(config_dir, delegation_id)
        .await?
        .ok_or(DelegationError::NotFound)?;
    if record.phase != DelegationPhase::Prepared || &record.manifest.executor != local_machine {
        return Err(ReceiverPreparationError::Invalid);
    }
    let grant = record
        .manifest
        .transfer_grants
        .iter()
        .find(|grant| grant.transfer_id == transfer_id && &grant.requester == local_machine)
        .ok_or(ReceiverPreparationError::Invalid)?;
    if !grant
        .authorized_wants
        .contains(&record.manifest.base_commit)
    {
        return Err(ReceiverPreparationError::Invalid);
    }
    let store = store_path(config_dir);
    let check_store = store.clone();
    let commit = record.manifest.base_commit.clone();
    let ref_name = [
        "refs/heads/yach/delegation/",
        &delegation_id.to_string(),
        "/",
        &transfer_id.to_string(),
    ]
    .concat();
    tokio::task::spawn_blocking(move || {
        let target = ObjectId::from_hex(commit.as_bytes()).map_err(|_| ReceiverPreparationError::Invalid)?;
        let repo = gix::open(check_store).map_err(|_| ReceiverPreparationError::Invalid)?;
        let reference = repo
            .find_reference(&ref_name)
            .map_err(|_| ReceiverPreparationError::Invalid)?;
        if reference.try_id().map(|id| id.detach()) != Some(target) {
            return Err(ReceiverPreparationError::Invalid);
        }
        repo.find_commit(target)
            .map_err(|_| ReceiverPreparationError::Invalid)?;
        Ok::<(), ReceiverPreparationError>(())
    })
    .await
    .map_err(|_| ReceiverPreparationError::Invalid)??;
    Ok(WorkspaceIntent {
        flow_id: record.manifest.flow_id,
        project_id: Some(ProjectId(record.manifest.project_id)),
        source: WorkspaceIntentSource::TransferCommit {
            commit_id: record.manifest.base_commit,
        },
        scope: None,
        agent_identity: None,
        team: None,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(match record.manifest.purpose {
            DelegationPurpose::Stage => WorkspaceOwner {
                kind: WorkspaceOwnerKind::TicketStage,
                reference: record.manifest.flow_id.to_string(),
            },
            DelegationPurpose::WorkshopTrial { trial_id } => WorkspaceOwner {
                kind: WorkspaceOwnerKind::WorkshopTrial,
                reference: trial_id.to_string(),
            },
        }),
        controller: Some(record.manifest.controller.to_string()),
        review_parent: None,
    })
}

/// Publish the persisted terminal checkpoint using a stable, create-only transfer identity.
pub(crate) async fn publish_terminal_result(
    config_dir: &Path,
    context: &BusRpcContext,
    id: Uuid,
) -> Result<(), ProjectError> {
    publish_terminal_with(config_dir, id, |transfer, commit, controller| async move {
        let dir = config_dir.to_path_buf();
        let pinned_commit = commit.clone();
        tokio::task::spawn_blocking(move || crate::project::transfer::pin_delegation_result(&dir, id, &pinned_commit))
            .await
            .map_err(|error| ProjectError::Transfer(Box::new(TransferError::Worker(error))))?
            .map_err(|error| ProjectError::Transfer(Box::new(error)))?;
        publish_pack(
            config_dir,
            context,
            PackSource::TransferStore,
            PackIdentity {
                delegation_id: id,
                transfer_id: transfer,
                recipient: controller,
                wants: vec![commit],
                haves: Vec::new(),
            },
        )
        .await
        .map_err(|error| ProjectError::Transfer(Box::new(error)))
    })
    .await
}

async fn publish_terminal_with<F, Fut>(config_dir: &Path, id: Uuid, produce: F) -> Result<(), ProjectError>
where
    F: FnOnce(Uuid, String, MachineIssuerId) -> Fut,
    Fut: Future<Output = Result<PublishedRepositoryPack, ProjectError>>,
{
    let record = read(config_dir, id)
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .ok_or(ProjectError::NotFound)?;
    if matches!(record.manifest.purpose, DelegationPurpose::WorkshopTrial { .. }) {
        if record.phase == DelegationPhase::Finished {
            return record
                .trial_terminal
                .map(|_| ())
                .ok_or(ProjectError::TaskDataInvalid);
        }
        if record.phase != DelegationPhase::Running {
            return Err(ProjectError::TaskDataInvalid);
        }
        let execution = record
            .execution_id
            .ok_or(ProjectError::StartOutcomeUnknown)?;
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(TRIAL_TERMINAL, (execution.to_string(),))
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::StartOutcomeUnknown)?;
        let terminal = DelegationTerminalEvidence {
            flow_id: record.manifest.flow_id,
            execution_id: execution,
            status: serde_json::from_str(&row.get::<String>(1)?)?,
            correlations: serde_json::from_str(&row.get::<String>(2)?)?,
        };
        if row.get::<String>(0)? != terminal.flow_id.to_string()
            || !terminal.matches(record.manifest.flow_id, execution)
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        drop(rows);
        if connection
            .execute(
                TRIAL_FINISH,
                (
                    id.to_string(),
                    serde_json::to_string(&execution)?,
                    serde_json::to_string(&terminal)?,
                ),
            )
            .await?
            != 1
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        return Ok(());
    }
    if matches!(record.phase, DelegationPhase::Finished | DelegationPhase::Landed) {
        return if record.result.is_some() {
            Ok(())
        } else {
            Err(ProjectError::TaskDataInvalid)
        };
    }
    if record.phase != DelegationPhase::Running {
        return Err(ProjectError::TaskDataInvalid);
    }
    let execution = record
        .execution_id
        .ok_or(ProjectError::StartOutcomeUnknown)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut evidence = connection
        .query(TERMINAL_CHECKPOINT, (execution.to_string(),))
        .await?;
    let row = evidence
        .next()
        .await?
        .ok_or(ProjectError::StartOutcomeUnknown)?;
    if row.get::<String>(0)? != record.manifest.flow_id.to_string() {
        return Err(ProjectError::TaskDataInvalid);
    }
    let commit: String = row.get(1)?;
    let terminal = DelegationTerminalEvidence {
        flow_id: record.manifest.flow_id,
        execution_id: execution,
        status: serde_json::from_str(&row.get::<String>(2)?)?,
        correlations: serde_json::from_str(&row.get::<String>(3)?)?,
    };
    if !terminal.matches(record.manifest.flow_id, execution) {
        return Err(ProjectError::TaskDataInvalid);
    }
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let execution_json = serde_json::to_string(&execution)?;
    if connection
        .execute(
            RESULT_FREEZE,
            (
                id.to_string(),
                commit.as_str(),
                Uuid::new_v4().to_string(),
                execution_json,
                serde_json::to_string(&terminal)?,
            ),
        )
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let mut rows = connection.query(RESULT_READ, (id.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
    if row.get::<Option<String>>(4)?.as_deref() != Some(commit.as_str()) {
        return Err(ProjectError::TaskDataInvalid);
    }
    let transfer = Uuid::parse_str(
        &row.get::<Option<String>>(5)?
            .ok_or(ProjectError::TaskDataInvalid)?,
    )
    .map_err(|_| ProjectError::TaskDataInvalid)?;
    let descriptor = produce(transfer, commit.clone(), record.manifest.controller).await?;
    if descriptor.delegation_id != id || descriptor.transfer_id != transfer {
        return Err(ProjectError::TaskDataInvalid);
    }
    let encoded = serde_json::to_string(&descriptor)?;
    if connection
        .execute(RESULT_PUBLISH, (id.to_string(), commit, transfer.to_string(), encoded))
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    advance(
        config_dir,
        id,
        DelegationPhase::Running,
        DelegationPhase::Finished,
        Some(execution),
    )
    .await
    .map_err(|_| ProjectError::TaskDataInvalid)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::v1::schema::{EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerStdio};
    use aves::auth::MachineIssuerId;
    use aves::flow::{FlowDefinition, FlowId};
    use aves::machine::ContentPeer;
    use serde_json::json;
    use uuid::Uuid;

    use super::{ReceiverPreparationError, authorized_parent, safe_path, safe_value, validate_interactive_inputs};
    use crate::project::delegation::{DelegationManifest, TransferGrant};

    fn fixture() -> (DelegationManifest, ContentPeer) {
        let controller = iroh::SecretKey::from_bytes(&[1; 32]).public();
        let executor = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
        let flow_id = FlowId(Uuid::from_u128(1));
        let graph = json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::from_u128(2), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}});
        (
            DelegationManifest {
                purpose: Default::default(),
                project_id: "project".into(),
                controller: MachineIssuerId::from(controller),
                executor: executor.clone(),
                flow_id,
                base_commit: "a".repeat(40),
                definition: FlowDefinition {
                    flow_id,
                    name: "child".into(),
                    revision: 1,
                    graph: serde_json::from_value(graph).unwrap(),
                    blackboard_defaults: json!({}),
                    editor_metadata: json!({}),
                    automatic_enabled: true,
                    workspace_mappings: Vec::new(),
                },
                interactive_launch: None,
                interactive_subject: None,
                context: None,
                session_name: None,
                transfer_grants: vec![TransferGrant {
                    transfer_id: Uuid::from_u128(3),
                    requester: executor,
                    authorized_wants: vec!["a".repeat(40)],
                }],
            },
            ContentPeer(controller),
        )
    }

    #[test]
    fn delegated_context_manifest_round_trips_and_defaults_when_absent() {
        use crate::project::delegation::{DelegatedContext, DelegatedContextSkill};
        use crate::workshop::ContextPayload;
        let (mut manifest, _) = fixture();
        let empty_roundtrip: DelegationManifest =
            serde_json::from_str(&serde_json::to_string(&manifest).unwrap()).unwrap();
        assert_eq!(manifest, empty_roundtrip);
        let mut legacy = serde_json::to_value(&manifest).unwrap();
        legacy.as_object_mut().unwrap().remove("context");
        assert!(
            serde_json::from_value::<DelegationManifest>(legacy)
                .unwrap()
                .context
                .is_none()
        );
        manifest.context = Some(DelegatedContext {
            leader_base: "leader".into(),
            skills: vec![DelegatedContextSkill {
                work_item_id: Uuid::from_u128(9).to_string(),
                revision: 1,
                skill_id: "skill".into(),
                payload: ContextPayload {
                    payload_version: 1,
                    instructions: "instructions".into(),
                    guidance: vec![],
                    knowledge_ids: vec![],
                },
            }],
        });
        let roundtrip: DelegationManifest = serde_json::from_str(&serde_json::to_string(&manifest).unwrap()).unwrap();
        assert_eq!(manifest, roundtrip);
        let mut changed = roundtrip;
        changed.context = None;
        assert_ne!(manifest, changed);
    }

    #[test]
    fn parent_requires_exact_controller_executor_grant_and_commit() {
        let (mut manifest, peer) = fixture();
        let executor = manifest.executor.clone();
        let transfer = Uuid::from_u128(3);
        let (wants, target) = authorized_parent(&manifest, &executor, peer, transfer).unwrap();
        assert_eq!(wants.len(), 1);
        assert_eq!(target.to_string(), "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(authorized_parent(&manifest, &manifest.controller, peer, transfer).is_err());
        assert!(
            authorized_parent(
                &manifest,
                &executor,
                ContentPeer(iroh::SecretKey::from_bytes(&[4; 32]).public()),
                transfer
            )
            .is_err()
        );
        assert!(authorized_parent(&manifest, &executor, peer, Uuid::from_u128(4)).is_err());
        manifest.base_commit = "b".repeat(40);
        assert!(authorized_parent(&manifest, &executor, peer, transfer).is_err());
    }

    #[test]
    fn unsafe_paths_and_values_are_rejected() {
        assert!(safe_path("src/main.rs"));
        assert!(!safe_path("../secret"));
        assert!(!safe_path("C:\\secret"));
        assert!(!safe_value(&json!({"environment": {"TOKEN": "value"}})));
        assert!(!safe_value(&json!({"nested": {"provider_secret": "value"}})));
        assert!(!safe_value(&json!({"nested": {"path": "../../outside"}})));
        assert!(safe_value(&json!({"provider": "local", "path": "src/main.rs"})));
    }

    #[test]
    fn stdio_launch_allows_empty_env_but_rejects_env_entries() {
        let mut launch = corv::SessionLaunchConfig::default();
        launch
            .mcp_servers
            .push(McpServer::Stdio(McpServerStdio::new("tools", "bin/server")));
        assert!(validate_interactive_inputs(Some(&launch), None).is_ok());

        launch.mcp_servers = vec![McpServer::Stdio(
            McpServerStdio::new("tools", "bin/server").env(vec![EnvVariable::new("TOKEN", "value")]),
        )];
        assert!(matches!(
            validate_interactive_inputs(Some(&launch), None),
            Err(ReceiverPreparationError::UnsafeInput)
        ));
    }

    #[test]
    fn launch_rejects_sender_paths_headers_and_metadata() {
        let mut launch = corv::SessionLaunchConfig::default();
        for command in ["/usr/bin/server", "../server", "C:\\server"] {
            launch.mcp_servers = vec![McpServer::Stdio(McpServerStdio::new("tools", command))];
            assert!(matches!(
                validate_interactive_inputs(Some(&launch), None),
                Err(ReceiverPreparationError::UnsafeInput)
            ));
        }
        launch.mcp_servers = vec![McpServer::Http(
            McpServerHttp::new("tools", "https://example.test/mcp")
                .headers(vec![HttpHeader::new("Authorization", "value")]),
        )];
        assert!(matches!(
            validate_interactive_inputs(Some(&launch), None),
            Err(ReceiverPreparationError::UnsafeInput)
        ));
        launch.mcp_servers = vec![McpServer::Stdio(
            McpServerStdio::new("tools", "server").meta(json!({"token": "value"}).as_object().unwrap().clone()),
        )];
        assert!(matches!(
            validate_interactive_inputs(Some(&launch), None),
            Err(ReceiverPreparationError::UnsafeInput)
        ));
    }

    // --- terrain trial (subtask 06) ---
    #[tokio::test]
    async fn trial_freezes_terminal_without_publishing_a_pack() {
        use crate::project::delegation::{DelegationPhase, DelegationPurpose, advance, create};
        use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
        use aves::flow::{FlowExecutionId, FlowExecutionStatus};
        use aves::utils::database::connect_database;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let (mut manifest, _) = fixture();
        manifest.purpose = DelegationPurpose::WorkshopTrial {
            trial_id: Uuid::new_v4(),
        };
        let id = Uuid::new_v4();
        let execution = FlowExecutionId(Uuid::new_v4());
        create(dir.path(), id, &manifest).await.unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::Prepared,
            DelegationPhase::StartAttempted,
            None,
        )
        .await
        .unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::StartAttempted,
            DelegationPhase::Running,
            Some(execution),
        )
        .await
        .unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO workspace_finished_evidence (execution_id, flow_id, status_json, correlations_json) VALUES (?1, ?2, ?3, ?4)",
            (execution.to_string(), manifest.flow_id.to_string(), "\"succeeded\"", "[]")).await.unwrap();
        super::publish_terminal_with(dir.path(), id, |_, _, _| async move {
            panic!("trial must not publish a pack")
        })
        .await
        .unwrap();
        let record = crate::project::delegation::control::read(dir.path(), &manifest.controller, id)
            .await
            .unwrap();
        assert_eq!(record.phase, DelegationPhase::Finished);
        assert!(record.result.is_none());
        let terminal = record.trial_terminal.unwrap();
        assert_eq!(terminal.flow_id, manifest.flow_id);
        assert_eq!(terminal.execution_id, execution);
        assert_eq!(terminal.status, FlowExecutionStatus::Succeeded);
        assert!(terminal.correlations.is_empty());
        assert!(!dir.path().join("transfer").exists());
    }

    #[tokio::test]
    async fn failed_producer_retries_same_transfer_and_finishes() {
        use crate::project::ProjectError;
        use crate::project::delegation::{DelegationPhase, advance, create, read, terminal_pending};
        use crate::project::transfer::PublishedRepositoryPack;
        use crate::utils::database::open_local_db;
        use crate::utils::migrations::apply_all_migrations;
        use aves::flow::FlowExecutionId;
        use aves::machine::ContentRoot;
        use aves::utils::database::connect_database;
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let (manifest, _) = fixture();
        let id = Uuid::new_v4();
        let execution = FlowExecutionId(Uuid::new_v4());
        create(dir.path(), id, &manifest).await.unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::Prepared,
            DelegationPhase::StartAttempted,
            None,
        )
        .await
        .unwrap();
        advance(
            dir.path(),
            id,
            DelegationPhase::StartAttempted,
            DelegationPhase::Running,
            Some(execution),
        )
        .await
        .unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO workspace_finished_evidence (execution_id, flow_id, status_json, correlations_json) VALUES (?1, ?2, ?3, ?4)",
            (execution.to_string(), manifest.flow_id.to_string(), "\"succeeded\"", "[]")).await.unwrap();
        connection
            .execute(
                "INSERT INTO workspace_checkpoints (execution_id, change_id, commit_id) VALUES (?1, ?2, ?3)",
                (execution.to_string(), "change", manifest.base_commit.as_str()),
            )
            .await
            .unwrap();
        let captured = Arc::new(Mutex::new(None));
        let first = captured.clone();
        let result = super::publish_terminal_with(dir.path(), id, move |transfer, _, _| async move {
            *first.lock().unwrap() = Some(transfer);
            Err(ProjectError::TaskDataInvalid)
        })
        .await;
        assert!(result.is_err());
        assert_eq!(terminal_pending(dir.path()).await.unwrap(), vec![id]);
        assert_eq!(
            read(dir.path(), id).await.unwrap().unwrap().phase,
            DelegationPhase::Running
        );
        let original = captured.lock().unwrap().unwrap();
        super::publish_terminal_with(dir.path(), id, |transfer, commit, controller| async move {
            assert_eq!(transfer, original);
            assert_eq!(commit, manifest.base_commit);
            assert_eq!(controller, manifest.controller);
            let hash = serde_json::from_value(json!(blake3::hash(b"ciphertext").to_hex().to_string())).unwrap();
            Ok(PublishedRepositoryPack {
                delegation_id: id,
                transfer_id: transfer,
                root: ContentRoot::Raw(hash),
                format_version: 1,
                envelopes: Vec::new(),
            })
        })
        .await
        .unwrap();
        let record = read(dir.path(), id).await.unwrap().unwrap();
        assert_eq!(record.phase, DelegationPhase::Finished);
        assert!(record.trial_terminal.is_none());
        assert_eq!(record.result.unwrap().transfer_id, original);
        assert!(terminal_pending(dir.path()).await.unwrap().is_empty());
    }
}
