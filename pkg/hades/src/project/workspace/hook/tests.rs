use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use uuid::Uuid;

use super::super::hook_release::{remove_execution_root, validate_release_root, verify_phase_tip};
use super::super::landing_worker;
use super::super::record::DESCRIPTOR_FORMAT_VERSION;
use super::super::roots::RootStore;
use super::{YachWorkspaceHook, enforce_task_owner, git_head, load_execution_root};
use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind, WorkspaceService,
};
use crate::project::{LandingOutcome, ProjectBroadcast};
use crate::ticket::ProjectId;
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
use arrow::array::Array as _;
use aves::bus::BusRpcContext;
use aves::flow::{
    FlowAppCheckpointContext, FlowAppCheckpointResult, FlowAppHookContext, FlowAppLandingContext,
    FlowAppRestoreContext, FlowAppTakeoffContext, FlowAppWorkspaceHook, FlowDefinition, FlowExecutionId,
    FlowExecutionStatus, FlowGraphAst, FlowId, FlowInvocationKind, FlowNodeId, GraphNode, LifecycleCorrelation,
    NodeExecutionId, NodeKind,
};
use aves::utils::database::connect_database;
use gix::config::tree::Committer;
use gix::object::tree::EntryKind;
use gix::refs::transaction::PreviousValue;
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use tokio::sync::mpsc;

async fn run_landing_worker(
    hook: std::sync::Arc<YachWorkspaceHook>,
    requests: mpsc::UnboundedReceiver<landing_worker::LandingWork>,
    sender: mpsc::UnboundedSender<landing_worker::LandingWork>,
    bus: BusRpcContext,
    config_dir: PathBuf,
) {
    let (_disable_sender, disable_receiver) = mpsc::channel(1);
    let weak = sender.downgrade();
    drop(sender);
    landing_worker::run_landing_worker_with_results(hook, requests, weak, disable_receiver, bus, config_dir).await;
}

#[test]
fn project_task_owner_fence_refuses_non_owner_and_queues_disable() {
    let flow_id = FlowId(Uuid::new_v4());
    let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
    assert!(matches!(
        enforce_task_owner(flow_id, Some("machine-a"), "machine-b", "trigger".into(), &sender),
        Err(WorkspaceError::TaskNotOwned)
    ));
    let (queued_flow, queued_trigger) = receiver.try_recv().unwrap();
    assert_eq!(queued_flow, flow_id);
    assert_eq!(queued_trigger, "trigger");
    assert!(enforce_task_owner(flow_id, Some("machine-a"), "machine-a", "trigger".into(), &sender).is_ok());
    assert!(receiver.try_recv().is_err());
}

#[tokio::test]
async fn landing_worker_startup_covers_authorized_controller_with_machine() {
    use std::sync::Arc;
    use std::time::Duration;

    use aves::auth::{Jwt, MachineIssuerId};
    use aves::bus::BusRpcContext;
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{
        ContentEnvelope, ContentHash, ContentRoot, MachineDomain, MachineInventory, MachineRecord, MachineStatus,
        OnlineState, PeerAvailability,
    };
    use aves::utils::test_support::MockBus;
    use serde_json::json;

    use super::super::publish::PublishedRecord;
    use crate::project::delegation::DelegationManifest;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
    let executor = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
    let graph = json!({"version": 1, "root": {"type": "Leaf", "node": {
        "node_kind": "EchoNode", "id": Uuid::new_v4(), "label": "echo",
        "constraints": {"runtime": {}, "capabilities": []},
        "data_space": {"code_paths": [], "state_paths": []},
        "configuration": {}, "inputs": [], "outputs": []
    }}});
    let manifest = DelegationManifest {
        purpose: Default::default(),
        project_id: "project".into(),
        controller: controller.clone(),
        executor: executor.clone(),
        flow_id: flow,
        base_commit: "a".repeat(40),
        definition: FlowDefinition {
            flow_id: flow,
            name: "flow".into(),
            revision: 1,
            graph: serde_json::from_value(graph).unwrap(),
            blackboard_defaults: json!({}),
            editor_metadata: json!({}),
            automatic_enabled: true,
            workspace_mappings: Vec::new(),
        },
        interactive_launch: None,
        interactive_subject: None,
        interactive_initial_prompt: None,
        session_name: None,
        transfer_grants: Vec::new(),
    };
    let ciphertext = b"ciphertext".to_vec();
    let hash = blake3::hash(&ciphertext).into();
    let producer = ContentEnvelope {
        signer: executor.clone(),
        recipient: executor.clone(),
        ciphertext_hash: ContentHash(hash),
        encapsulated_key: [0; 32],
        wrapped_key: vec![0; 48],
        signature: [0; 64],
    };
    let descriptor = PublishedRecord {
        root: ContentRoot::Raw(hash),
        execution_id: execution,
        format_version: 6,
        envelopes: vec![producer],
    };
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, captured_project_id, publication_descriptor_json) VALUES (?1, ?2, '', 1, 'done', 'project', ?3)",
            (execution.to_string(), flow.to_string(), serde_json::to_string(&descriptor).unwrap())).await.unwrap();
    connection
        .execute(
            "INSERT INTO project_delegations (id, manifest, phase, execution_id) VALUES (?1, ?2, 'landed', ?3)",
            (
                Uuid::new_v4().to_string(),
                serde_json::to_string(&manifest).unwrap(),
                serde_json::to_string(&execution).unwrap(),
            ),
        )
        .await
        .unwrap();
    let status = MachineStatus {
        inventory: MachineInventory {
            local: MachineRecord {
                machine_key: executor.to_string(),
                name: "executor".into(),
            },
        },
        transport_identity: executor.clone(),
        peers: PeerAvailability {
            admitted_remote_machines: vec![controller.to_string()],
            online: OnlineState::Unavailable,
        },
    };
    let (sender, mut bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let hook = Arc::new(YachWorkspaceHook::new(temp.path().to_path_buf(), settings()));
    let worker = tokio::spawn(run_landing_worker(
        hook,
        rx,
        tx.clone(),
        context,
        temp.path().to_path_buf(),
    ));
    let wait = Duration::from_secs(5);
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(wait)
        .await;
    assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
    request
        .reply_to
        .send(Ok(MachineResponse::MachineStatus { status: status.clone() }))
        .unwrap();
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(wait)
        .await;
    assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
    request
        .reply_to
        .send(Ok(MachineResponse::ContentBytes { bytes: ciphertext }))
        .unwrap();
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(wait)
        .await;
    let MachineRequestPayload::AddContentRecipient { mut content, recipient } = request.payload else {
        panic!("expected recipient addition")
    };
    assert_eq!(recipient, controller);
    content.envelopes.push(ContentEnvelope {
        signer: executor.clone(),
        recipient: controller.clone(),
        ciphertext_hash: ContentHash(hash),
        encapsulated_key: [1; 32],
        wrapped_key: vec![1; 48],
        signature: [1; 64],
    });
    request
        .reply_to
        .send(Ok(MachineResponse::ContentEncrypted { content }))
        .unwrap();
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(wait)
        .await;
    assert!(matches!(
        request.payload,
        MachineRequestPayload::ReadContentRecipients { .. }
    ));
    request
        .reply_to
        .send(Ok(MachineResponse::ContentRecipients {
            recipients: vec![executor.clone(), controller.clone()],
        }))
        .unwrap();
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(wait)
        .await;
    assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
    request
        .reply_to
        .send(Ok(MachineResponse::MachineStatus { status }))
        .unwrap();
    drop(tx);
    tokio::time::timeout(wait, worker).await.unwrap().unwrap();
    let mut rows = connection
        .query(
            "SELECT issued FROM job_record_coverage WHERE execution_id = ?1 AND recipient = ?2",
            (execution.to_string(), controller.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
}

fn project(root: &Path) -> String {
    let repo = gix::init(root).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "committed\n").unwrap();
    let blob = repo.write_blob(b"committed\n").unwrap().detach();
    let ignore = repo.write_blob(b"ignored.txt\n").unwrap().detach();
    let mut tree = repo
        .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
        .unwrap();
    tree.upsert("src/main.rs", EntryKind::Blob, blob).unwrap();
    tree.upsert(".gitignore", EntryKind::Blob, ignore).unwrap();
    let tree_id = tree.write().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "1700000000 +0000",
    };
    let id = repo
        .commit_as(
            signature,
            signature,
            "HEAD",
            "fixture",
            tree_id,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach()
        .to_string();
    repo.index_from_tree(&tree_id)
        .unwrap()
        .write(Default::default(), Default::default())
        .unwrap();
    id
}

#[test]
fn phase_ref_creation_replaces_only_the_generated_ref() {
    use super::super::git_link::create_phase_ref;

    let temp = TempDir::new().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let parent = project(&root);
    let repo = gix::open(&root).unwrap();
    let original = repo.head_id().unwrap().detach();
    create_phase_ref(&root, "yach/ticket-1/1", &parent, &settings()).unwrap();
    assert_eq!(
        repo.find_reference("refs/heads/yach/ticket-1/1")
            .unwrap()
            .id()
            .detach(),
        original
    );
    assert!(create_phase_ref(&root, "yach/../main", &parent, &settings()).is_err());
    assert_eq!(repo.head_id().unwrap().detach(), original);
}

#[tokio::test]
async fn legacy_record_does_not_gain_a_resaved_phase_marker() {
    let (temp, _project, context, hook, _) = workspace_fixture().await;
    let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.phase_branch = Some("yach/ticket-1/1".into());
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    let previous = RootStore::new(temp.path())
        .load_execution(context.flow_id, context.execution_id)
        .await
        .unwrap()
        .unwrap();
    let record = hook
        .takeoff_record(
            &context,
            &previous.project_root,
            &previous.scope,
            previous.commit_id.clone(),
            false,
            Some(previous.clone()),
        )
        .unwrap();
    assert_eq!(record.phase_branch, None);
    assert_eq!(record.root_id, previous.root_id);
}

#[tokio::test]
async fn marked_root_missing_jj_fails_without_creating_branch() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    let store = RootStore::new(temp.path());
    let mut root = store
        .load_execution(context.flow_id, context.execution_id)
        .await
        .unwrap()
        .unwrap();
    root.phase_branch = Some("yach/ticket-1/1".into());
    store.save(&root).await.unwrap();
    fs::remove_dir_all(context.execution_root.join(".jj")).unwrap();
    assert!(matches!(
        hook.takeoff_inner(context).await,
        Err(WorkspaceError::CommitBackIdentityMismatch)
    ));
    assert!(
        gix::open(project_root)
            .unwrap()
            .try_find_reference("refs/heads/yach/ticket-1/1")
            .unwrap()
            .is_none()
    );
}

async fn unstarted_phase_fixture() -> (TempDir, PathBuf, FlowAppHookContext, YachWorkspaceHook, String) {
    let (temp, project_root, context, hook, parent) = workspace_fixture().await;
    super::super::git_link::remove_worktree(&project_root, &context.execution_root).unwrap();
    if context.execution_root.exists() {
        fs::remove_dir_all(&context.execution_root).unwrap();
    }
    fs::create_dir(&context.execution_root).unwrap();
    RootStore::new(temp.path())
        .release_execution(context.execution_id)
        .await
        .unwrap();
    let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.phase_branch = Some("yach/ticket-1/1".into());
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    (temp, project_root, context, hook, parent)
}

#[tokio::test]
async fn first_phase_takeoff_attaches_branch_at_parent() {
    let (temp, project_root, context, hook, parent) = unstarted_phase_fixture().await;
    hook.takeoff_inner(context.clone()).await.unwrap();
    let root = RootStore::new(temp.path())
        .load_execution(context.flow_id, context.execution_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(root.phase_branch.as_deref(), Some("yach/ticket-1/1"));
    let repo = gix::open(&context.execution_root).unwrap();
    assert_eq!(repo.head_id().unwrap().to_string(), parent);
    assert_eq!(
        fs::read(repo.git_dir().join("HEAD")).unwrap(),
        b"ref: refs/heads/yach/ticket-1/1\n"
    );
    assert!(repo.git_dir().join("index").is_file());
    assert_eq!(git_head(&project_root).unwrap(), parent);
}

async fn occupied_phase_fixture() -> (
    TempDir,
    PathBuf,
    FlowAppHookContext,
    YachWorkspaceHook,
    String,
    gix::ObjectId,
) {
    let (temp, root, context, hook, parent) = unstarted_phase_fixture().await;
    let repo = gix::open(&root).unwrap();
    let old = gix::ObjectId::from_hex(parent.as_bytes()).unwrap();
    let tree = repo.find_commit(old).unwrap().tree_id().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "1700000001 +0000",
    };
    let tip = repo
        .commit_as(
            signature,
            signature,
            "refs/heads/yach/ticket-1/1",
            "occupied",
            tree,
            [old],
        )
        .unwrap()
        .detach();
    let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.source = WorkspaceIntentSource::GitCommit {
        root: HandedOverProjectRoot::new(&root).unwrap(),
        commit_id: parent.clone(),
    };
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    (temp, root, context, hook, parent, tip)
}

#[tokio::test]
async fn first_phase_replaces_unheld_ref() {
    let (_temp, root, context, hook, parent, tip) = occupied_phase_fixture().await;
    hook.takeoff_inner(context).await.unwrap();
    let repo = gix::open(root).unwrap();
    let actual = repo
        .find_reference("refs/heads/yach/ticket-1/1")
        .unwrap()
        .id()
        .detach();
    assert_ne!(actual, tip);
    assert_eq!(actual.to_string(), parent);
}

#[tokio::test]
async fn first_phase_refuses_primary_checkout_holding_ref() {
    let (_temp, root, context, hook, _parent, tip) = occupied_phase_fixture().await;
    let repo = gix::open(&root).unwrap();
    fs::write(repo.git_dir().join("HEAD"), b"ref: refs/heads/yach/ticket-1/1\n").unwrap();
    fs::write(root.join("src/main.rs"), b"local changes\n").unwrap();
    let head = fs::read(repo.git_dir().join("HEAD")).unwrap();
    let index = fs::read(repo.git_dir().join("index")).unwrap();
    let mut files = Vec::new();
    worktree_files(&root, &root, &mut files);
    assert!(hook.takeoff_inner(context.clone()).await.is_err());
    assert_eq!(
        repo.find_reference("refs/heads/yach/ticket-1/1")
            .unwrap()
            .id()
            .detach(),
        tip
    );
    assert_eq!(fs::read(repo.git_dir().join("HEAD")).unwrap(), head);
    assert_eq!(fs::read(repo.git_dir().join("index")).unwrap(), index);
    let mut after = Vec::new();
    worktree_files(&root, &root, &mut after);
    assert_eq!(after, files);
    assert!(!super::super::git_link::worktree_is_registered(&root, &context.execution_root).unwrap());
}

#[tokio::test]
async fn first_phase_refuses_linked_checkout_holding_ref() {
    let (temp, root, context, hook, _parent, tip) = occupied_phase_fixture().await;
    let linked = temp.path().join("existing-worktree");
    super::super::git_link::register_branch_worktree(&root, &linked, "yach/ticket-1/1").unwrap();
    super::super::git_link::initialize_worktree_index(&linked, &tip.to_string(), &[]).unwrap();
    fs::write(linked.join("local.txt"), b"local changes").unwrap();
    let repo = gix::open(&root).unwrap();
    let linked_repo = gix::open(&linked).unwrap();
    let primary_head = fs::read(repo.git_dir().join("HEAD")).unwrap();
    let primary_index = fs::read(repo.git_dir().join("index")).unwrap();
    let head = fs::read(linked_repo.git_dir().join("HEAD")).unwrap();
    let index = fs::read(linked_repo.git_dir().join("index")).unwrap();
    let mut files = Vec::new();
    worktree_files(&linked, &linked, &mut files);
    assert!(hook.takeoff_inner(context.clone()).await.is_err());
    assert_eq!(
        repo.find_reference("refs/heads/yach/ticket-1/1")
            .unwrap()
            .id()
            .detach(),
        tip
    );
    assert_eq!(fs::read(repo.git_dir().join("HEAD")).unwrap(), primary_head);
    assert_eq!(fs::read(repo.git_dir().join("index")).unwrap(), primary_index);
    assert_eq!(fs::read(linked_repo.git_dir().join("HEAD")).unwrap(), head);
    assert_eq!(fs::read(linked_repo.git_dir().join("index")).unwrap(), index);
    let mut after = Vec::new();
    worktree_files(&linked, &linked, &mut after);
    assert_eq!(after, files);
    assert!(super::super::git_link::worktree_is_registered(&root, &linked).unwrap());
    assert!(!super::super::git_link::worktree_is_registered(&root, &context.execution_root).unwrap());
}

#[tokio::test]
async fn marked_retry_preserves_branch_tip_and_workspace() {
    let (temp, project_root, context, hook, parent) = unstarted_phase_fixture().await;
    hook.takeoff_inner(context.clone()).await.unwrap();
    let repo = gix::open(&project_root).unwrap();
    let old = gix::ObjectId::from_hex(parent.as_bytes()).unwrap();
    let tree = repo.find_commit(old).unwrap().tree_id().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "1700000001 +0000",
    };
    let tip = repo
        .commit_as(signature, signature, "refs/heads/yach/ticket-1/1", "agent", tree, [old])
        .unwrap()
        .detach();
    fs::write(context.execution_root.join("agent.txt"), b"uncommitted").unwrap();
    hook.takeoff_inner(context.clone()).await.unwrap();
    assert_eq!(
        repo.find_reference("refs/heads/yach/ticket-1/1")
            .unwrap()
            .id()
            .detach(),
        tip
    );
    assert_eq!(
        fs::read(context.execution_root.join("agent.txt")).unwrap(),
        b"uncommitted"
    );
    assert_eq!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .unwrap()
            .phase_branch
            .as_deref(),
        Some("yach/ticket-1/1")
    );
}

#[tokio::test]
async fn marked_retry_rejects_missing_branch() {
    let (_temp, project_root, context, hook, _) = unstarted_phase_fixture().await;
    hook.takeoff_inner(context.clone()).await.unwrap();
    fs::remove_file(project_root.join(".git/refs/heads/yach/ticket-1/1")).unwrap();
    assert!(matches!(
        hook.takeoff_inner(context).await,
        Err(WorkspaceError::CommitBackIdentityMismatch)
    ));
}

#[tokio::test]
async fn first_phase_rejects_occupied_destination() {
    let (_temp, project_root, context, hook, _) = unstarted_phase_fixture().await;
    fs::write(context.execution_root.join("occupied"), b"keep").unwrap();
    assert!(matches!(
        hook.takeoff_inner(context.clone()).await,
        Err(WorkspaceError::CommitBackIdentityMismatch)
    ));
    assert_eq!(fs::read(context.execution_root.join("occupied")).unwrap(), b"keep");
    assert!(
        gix::open(project_root)
            .unwrap()
            .try_find_reference("refs/heads/yach/ticket-1/1")
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn legacy_missing_jj_still_rebuilds_fresh_workspace() {
    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    fs::remove_dir_all(context.execution_root.join(".jj")).unwrap();
    hook.takeoff_inner(context.clone()).await.unwrap();
    assert!(context.execution_root.join(".jj").is_dir());
    assert_eq!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .unwrap()
            .phase_branch,
        None
    );
}

#[tokio::test]
async fn phase_release_guard_rejects_missing_or_moved_ref() {
    use super::super::roots::{RootAssemblyRecord, RootKind};

    let temp = TempDir::new().unwrap();
    let project_root = temp.path().join("project");
    fs::create_dir(&project_root).unwrap();
    let tip = project(&project_root);
    let mut repo = gix::open(&project_root).unwrap();
    {
        let mut config = repo.config_snapshot_mut();
        config.set_value(&Committer::NAME, "Fixture").unwrap();
        config
            .set_value(&Committer::EMAIL, "fixture@example.invalid")
            .unwrap();
        config.commit().unwrap();
    }
    let oid = gix::ObjectId::from_hex(tip.as_bytes()).unwrap();
    repo.reference("refs/heads/yach/phase", oid, PreviousValue::MustNotExist, "fixture")
        .unwrap();
    let root = RootAssemblyRecord {
        root_id: "root".into(),
        execution_id: FlowExecutionId(Uuid::new_v4()),
        flow_id: FlowId(Uuid::new_v4()),
        kind: RootKind::FreshCheckout,
        project_root,
        mount_point: temp.path().join("execution"),
        managed_parent: None,
        commit_id: tip.clone(),
        scope: Vec::new(),
        phase_branch: Some("yach/phase".into()),
    };
    assert!(verify_phase_tip(&root, &tip).await.is_ok());
    assert!(matches!(
        verify_phase_tip(&root, &"0".repeat(40)).await,
        Err(WorkspaceError::CommitBackIdentityMismatch)
    ));
    let mut missing = root;
    missing.phase_branch = Some("yach/missing".into());
    assert!(matches!(
        verify_phase_tip(&missing, &tip).await,
        Err(WorkspaceError::CommitBackIdentityMismatch)
    ));
}

async fn release_ticket_fixture() -> (TempDir, PathBuf, FlowAppHookContext, YachWorkspaceHook, String) {
    use super::super::jj::JjLanding;
    use super::super::landing;
    use jj_lib::backend::CommitId;

    let (temp, project_root, context, hook, tip) = unstarted_phase_fixture().await;
    hook.takeoff_inner(context.clone()).await.unwrap();
    landing::begin(temp.path(), context.flow_id, context.execution_id)
        .await
        .unwrap();
    landing::decide(temp.path(), context.execution_id, LandingOutcome::Accepted, None)
        .await
        .unwrap();
    landing::set_identity(
        temp.path(),
        context.execution_id,
        &JjLanding::Git {
            commit_id: CommitId::try_from_hex(&tip).unwrap(),
        },
    )
    .await
    .unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    connect_database(&db)
        .await
        .unwrap()
        .execute(
            "UPDATE job_records SET landing_phase = 'done' WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    (temp, project_root, context, hook, tip)
}

#[tokio::test]
async fn ticket_release_distinguishes_moved_frozen_tip() {
    use crate::project::{LandedReleaseRefusal, LandedReleaseStatus};
    let (_temp, project_root, context, hook, tip) = release_ticket_fixture().await;
    let repo = gix::open(&project_root).unwrap();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "1700000000 +0000",
    };
    repo.commit_as(
        signature,
        signature,
        "refs/heads/yach/ticket-1/1",
        "moved",
        gix::ObjectId::empty_tree(repo.object_hash()),
        [gix::ObjectId::from_hex(tip.as_bytes()).unwrap()],
    )
    .unwrap();
    assert!(matches!(
        hook.release_landed_for_ticket(context.flow_id, context.execution_id)
            .await
            .unwrap(),
        LandedReleaseStatus::Refused {
            reason: LandedReleaseRefusal::PhaseTipMoved
        }
    ));
    assert!(context.execution_root.exists());
}

#[tokio::test]
async fn ticket_release_preserves_unexpected_error_source() {
    use std::error::Error;
    let (_temp, project_root, context, hook, _) = release_ticket_fixture().await;
    fs::rename(project_root.join(".git"), project_root.join("git-hidden")).unwrap();
    let error = hook
        .release_landed_for_ticket(context.flow_id, context.execution_id)
        .await
        .unwrap_err();
    assert!(matches!(error, WorkspaceError::RootRecord(_)));
    assert!(error.source().is_some());
    let error: crate::project::ProjectError = error.into();
    assert!(matches!(error, crate::project::ProjectError::Workspace(_)));
    assert!(error.source().is_some());
}

fn worktree_files(root: &Path, current: &Path, output: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
    for item in fs::read_dir(current).unwrap() {
        let item = item.unwrap();
        if item.file_name() == ".git" {
            continue;
        }
        let path = item.path();
        if item.file_type().unwrap().is_dir() {
            worktree_files(root, &path, output);
        } else if item.file_type().unwrap().is_file() {
            output.push((path.strip_prefix(root).unwrap().to_path_buf(), fs::read(path).unwrap()));
        }
    }
    output.sort_by(|a, b| a.0.cmp(&b.0));
}

fn settings() -> UserSettings {
    let mut user = ConfigLayer::empty(ConfigSource::User);
    user.set_value("user.name", "Fixture").unwrap();
    user.set_value("user.email", "fixture@example.invalid")
        .unwrap();
    let mut config = StackedConfig::with_defaults();
    config.add_layer(user);
    UserSettings::from_config_and_home_dir(config, None).unwrap()
}

async fn respond_machine_status(bus: &mut aves::utils::test_support::MockBus) -> aves::auth::MachineIssuerId {
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{MachineDomain, MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};

    let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(std::time::Duration::from_secs(5))
        .await;
    assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
    request
        .reply_to
        .send(Ok(MachineResponse::MachineStatus {
            status: MachineStatus {
                inventory: MachineInventory {
                    local: MachineRecord {
                        machine_key: machine.to_string(),
                        name: "fixture".into(),
                    },
                },
                transport_identity: machine.clone(),
                peers: PeerAvailability {
                    admitted_remote_machines: Vec::new(),
                    online: OnlineState::Unavailable,
                },
            },
        }))
        .unwrap();
    machine
}

fn producer_envelope(machine: aves::auth::MachineIssuerId, ciphertext: &[u8]) -> aves::machine::ContentEnvelope {
    aves::machine::ContentEnvelope {
        signer: machine.clone(),
        recipient: machine,
        ciphertext_hash: aves::machine::ContentHash(blake3::hash(ciphertext).into()),
        encapsulated_key: [0; 32],
        wrapped_key: vec![0; 48],
        signature: [0; 64],
    }
}

async fn respond_failed_publication(
    bus: &mut aves::utils::test_support::MockBus,
    execution: FlowExecutionId,
    ciphertext: &[u8],
    check_import: bool,
) {
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{EncryptedContent, MachineDomain, MachineError};
    use std::time::Duration;

    let recipient = respond_machine_status(bus).await;
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
        .await;
    assert!(
        matches!(&request.payload, MachineRequestPayload::EncryptContent { recipients, .. } if recipients == &vec![recipient.clone()])
    );
    request
        .reply_to
        .send(Ok(MachineResponse::ContentEncrypted {
            content: EncryptedContent {
                execution_id: execution.to_string(),
                format_version: 6,
                ciphertext: ciphertext.to_vec(),
                envelopes: vec![producer_envelope(recipient, ciphertext)],
            },
        }))
        .unwrap();
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
        .await;
    if check_import {
        assert!(matches!(request.payload, MachineRequestPayload::ImportContent { .. }));
    }
    request
        .reply_to
        .send(Err(MachineError::ContentUnavailable))
        .unwrap();
}

async fn respond_prepared_import(bus: &mut aves::utils::test_support::MockBus, ciphertext: &[u8], message: &str) {
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{ContentRoot, MachineDomain};
    use std::time::Duration;

    respond_machine_status(bus).await;
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
        .await;
    match request.payload {
        MachineRequestPayload::ImportContent { bytes, .. } => assert_eq!(bytes, ciphertext),
        _ => panic!("{message}"),
    }
    request
        .reply_to
        .send(Ok(MachineResponse::ContentImported {
            root: ContentRoot::Raw(blake3::hash(ciphertext).into()),
        }))
        .unwrap();
}

fn start_test_landing_worker(
    hook: std::sync::Arc<YachWorkspaceHook>,
    config_dir: &Path,
) -> (aves::utils::test_support::MockBus, tokio::task::JoinHandle<()>) {
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::utils::test_support::MockBus;

    let (handoff, receiver) = tokio::sync::mpsc::unbounded_channel();
    hook.set_landing_handoff(handoff.clone());
    let (sender, bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
    let worker = tokio::spawn(run_landing_worker(
        hook,
        receiver,
        handoff,
        context,
        config_dir.to_path_buf(),
    ));
    (bus, worker)
}

#[tokio::test]
async fn landing_refuses_a_recorded_project_root_before_discard() {
    use super::super::landing::{self, FrozenDiscard};
    use super::super::record::{CaptureAbsentReason, LandingCapture};
    use super::super::roots::{RootAssemblyRecord, RootKind};

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    fs::create_dir(&project_root).unwrap();
    fs::create_dir(project_root.join(".jj")).unwrap();
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: flow,
            project_id: None,
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    RootStore::new(temp.path())
        .save(&RootAssemblyRecord {
            root_id: "root".into(),
            execution_id: execution,
            flow_id: flow,
            kind: RootKind::FreshCheckout,
            project_root: project_root.clone(),
            mount_point: project_root.clone(),
            managed_parent: None,
            commit_id: "commit".into(),
            scope: Vec::new(),
            phase_branch: None,
        })
        .await
        .unwrap();
    landing::begin(temp.path(), flow, execution).await.unwrap();
    landing::decide(
        temp.path(),
        execution,
        LandingOutcome::Discarded,
        Some(FrozenDiscard {
            discarded_at: 100,
            deadline: i64::MAX,
        }),
    )
    .await
    .unwrap();
    landing::freeze_capture(
        temp.path(),
        execution,
        &LandingCapture::Absent {
            reason: CaptureAbsentReason::NoTicketAssociation,
        },
    )
    .await
    .unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    assert!(matches!(
        hook.decide_landing(
            &aves::bus::BusRpcContext::unavailable(),
            execution,
            LandingOutcome::Discarded,
            None,
        )
        .await,
        Err(WorkspaceError::JobRecordPathInvalid)
    ));
    assert!(project_root.join(".jj").is_dir());
}

#[tokio::test]
async fn landing_message_override_and_mechanical_format() {
    let temp = TempDir::new().unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    let message = "Edited subject\n\nBody\n".to_owned();
    assert_eq!(
        hook.commit_message(flow, execution, Some(message.clone()), true)
            .await,
        Some(message)
    );
    assert_eq!(hook.commit_message(flow, execution, None, true).await, None);
    assert_eq!(super::mechanical_commit_message("Ticket", "Phase"), "Ticket | Phase");
}

#[tokio::test]
async fn git_landing_message_uses_verbatim_workbook_or_falls_back() {
    use crate::ticket::{TicketError, TicketRequestPayload, TicketResponse, test_service_channel};
    use aves::runtime::ServiceReader;

    let temp = TempDir::new().unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    let (service, mut requests) = test_service_channel();
    hook.set_ticket_reader(ServiceReader::from_published_test_service(service));
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    for message in [Some("  Subject\n\nBody\n"), Some(" \n"), None] {
        let read = hook.commit_message(flow, execution, None, true);
        let respond = async {
            let request = requests.recv().await.unwrap();
            assert!(
                matches!(request.payload, TicketRequestPayload::ReadWorkbookMessage { flow_id, execution_id } if flow_id == flow && execution_id == execution)
            );
            request
                .reply_to
                .send(Ok(TicketResponse::WorkbookMessageRead {
                    message: message.map(str::to_owned),
                }))
                .unwrap();
            if message != Some("  Subject\n\nBody\n") {
                let request = requests.recv().await.unwrap();
                assert!(matches!(request.payload, TicketRequestPayload::CaptureLanding { .. }));
                request
                    .reply_to
                    .send(Ok(TicketResponse::LandingCaptured { capture: None }))
                    .unwrap();
            }
        };
        let (result, ()) = tokio::join!(read, respond);
        assert_eq!(result.as_deref(), message.filter(|value| !value.trim().is_empty()));
    }
    let read = hook.commit_message(flow, execution, None, true);
    let respond = async {
        requests
            .recv()
            .await
            .unwrap()
            .reply_to
            .send(Err(TicketError::ChannelSend {
                target_domain: "ticket".into(),
                operation: "read workbook message".into(),
                cause: "fixture failure".into(),
            }))
            .unwrap();
        requests
            .recv()
            .await
            .unwrap()
            .reply_to
            .send(Ok(TicketResponse::LandingCaptured { capture: None }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(read, respond);
    assert_eq!(result, None);
    assert_eq!(
        hook.commit_message(flow, execution, Some("override".into()), true)
            .await
            .as_deref(),
        Some("override")
    );
    assert!(requests.try_recv().is_err());
    let read = hook.commit_message(flow, execution, None, false);
    let respond = async {
        let request = requests.recv().await.unwrap();
        assert!(matches!(request.payload, TicketRequestPayload::CaptureLanding { .. }));
        request
            .reply_to
            .send(Ok(TicketResponse::LandingCaptured { capture: None }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(read, respond);
    assert_eq!(result, None);
}

async fn discarded_landing_fixture() -> (TempDir, FlowId, FlowExecutionId, PathBuf) {
    use super::super::landing::{self, FrozenDiscard};
    use super::super::roots::{RootAssemblyRecord, RootKind};
    use serde_json::json;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    let project_root = temp.path().join("project");
    let execution_root = temp
        .path()
        .join("flows/executions")
        .join(execution.to_string());
    fs::create_dir(&project_root).unwrap();
    fs::create_dir_all(&execution_root).unwrap();
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: flow,
            project_id: None,
            source: WorkspaceIntentSource::RecordedRoot {
                reference: "fixture".into(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    RootStore::new(temp.path())
        .save(&RootAssemblyRecord {
            root_id: "root".into(),
            execution_id: execution,
            flow_id: flow,
            kind: RootKind::FreshCheckout,
            project_root,
            mount_point: execution_root.clone(),
            managed_parent: Some(execution_root.parent().unwrap().canonicalize().unwrap()),
            commit_id: "commit".into(),
            scope: Vec::new(),
            phase_branch: None,
        })
        .await
        .unwrap();
    fs::create_dir(execution_root.join(".jj")).unwrap();
    landing::begin(temp.path(), flow, execution).await.unwrap();
    landing::decide(
        temp.path(),
        execution,
        LandingOutcome::Discarded,
        Some(FrozenDiscard {
            discarded_at: 100,
            deadline: i64::MAX,
        }),
    )
    .await
    .unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(
            "INSERT INTO workspace_finished_evidence (execution_id, flow_id, status_json, correlations_json) VALUES (?1, ?2, ?3, ?4)",
            (execution.to_string(), flow.to_string(), serde_json::to_string(&FlowExecutionStatus::Failed).unwrap(), "[]"),
        ).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('project-1', '.')",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_slot_definitions (project_id, name, schema_json) VALUES ('project-1', 'issue', ?1)",
            (json!({"type": "string"}).to_string(),),
        )
        .await
        .unwrap();
    let tab = json!({"page": "original", "flyover": null});
    let scripts = json!({"version": 4, "context": tab});
    connection
        .execute(
            "INSERT INTO project_canvas_scripts (owner_key, scripts_json) VALUES ('project-1', ?1)",
            (scripts.to_string(),),
        )
        .await
        .unwrap();
    (temp, flow, execution, execution_root)
}

fn assert_discarded_parquet(parquet: &Path) {
    use super::super::record::read_columns;
    use serde_json::json;

    let columns = read_columns(parquet, "yach.job_record.schema_version").unwrap();
    assert_eq!(columns.columns["outcome"], vec![Some("Failed".into())]);
    assert_eq!(columns.columns["project_schema_version"], vec![Some("2".into())]);
    let schemas: serde_json::Value =
        serde_json::from_str(columns.columns["slot_schemas"][0].as_ref().unwrap()).unwrap();
    assert_eq!(schemas, json!({"issue": {"type": "string"}}));
    assert_eq!(
        columns.columns["ticket_values"],
        vec![Some("{\"issue\":\"original\"}".into())]
    );
    let saved_scripts: serde_json::Value =
        serde_json::from_str(columns.columns["canvas_scripts"][0].as_ref().unwrap()).unwrap();
    assert_eq!(saved_scripts["context"]["page"], "original");
    assert_eq!(
        columns.columns["slot_schemas"],
        vec![Some("{\"issue\":{\"type\":\"string\"}}".into())]
    );
    assert_eq!(columns.columns["work_state_id"], vec![None]);
}

#[tokio::test]
async fn discarded_worker_prepares_frozen_record_and_reuses_ciphertext_after_import_failure() {
    use super::super::landing;
    use super::super::record::{LandingCapture, hex_id};
    use crate::ticket::{TicketRequestPayload, TicketResponse, test_service_channel};
    use aves::runtime::ServiceReader;
    use serde_json::json;
    use std::time::Duration;

    let (temp, flow, execution, execution_root) = discarded_landing_fixture().await;
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let hook = std::sync::Arc::new(YachWorkspaceHook::new(temp.path().to_path_buf(), settings()));
    let (ticket_service, mut ticket_requests) = test_service_channel();
    hook.set_ticket_reader(ServiceReader::from_published_test_service(ticket_service));
    let (mut bus, worker) = start_test_landing_worker(hook.clone(), temp.path());
    let first = hook.hand_off_landing(execution, LandingOutcome::Discarded);
    let ciphertext = b"immutable-ciphertext".to_vec();
    let respond = async {
        let request = tokio::time::timeout(Duration::from_secs(5), ticket_requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(request.payload, TicketRequestPayload::CaptureLanding { flow_id, execution_id } if flow_id == flow && execution_id == execution)
        );
        request.reply_to.send(Ok(TicketResponse::LandingCaptured {
                capture: Some(serde_json::from_value(json!({
                    "ticket_id": "ticket-1", "project_id": "project-1", "stage_number": 1, "values": {"issue": "original"},
                    "ticket": {"id":"ticket-1", "projectId":"project-1", "title":"Fixture", "state":"active", "currentStage":1, "entries":[]}
                })).unwrap()),
            })).unwrap();
        respond_failed_publication(&mut bus, execution, &ciphertext, true).await;
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(first, respond) })
        .await
        .unwrap();
    assert!(matches!(result, Err(WorkspaceError::PublishMachine(_))));
    assert!(execution_root.join(".jj").is_dir());
    let frozen_first = landing::frozen_record(temp.path(), flow, execution)
        .await
        .unwrap();
    let actual_scripts = match frozen_first.capture.as_ref().unwrap() {
        LandingCapture::Captured {
            scripts: Some(scripts), ..
        } => (**scripts).clone(),
        _ => panic!("landing must capture the project scripts"),
    };
    let capture = LandingCapture::Captured {
        stage_ref: None,
        project_id: Some("project-1".into()),
        ticket_id: Some("ticket-1".into()),
        stage_number: Some(1),
        schema_version_id: Some(2),
        ticket_shape: match frozen_first.capture.as_ref().unwrap() {
            LandingCapture::Captured { ticket_shape, .. } => ticket_shape.clone(),
            _ => None,
        },
        scripts: Some(Box::new(actual_scripts)),
        schemas: Box::new(json!({"issue": {"type": "string"}})),
        values: Box::new(json!({"issue": "original"})),
    };
    assert_eq!(frozen_first.capture.as_ref(), Some(&capture));
    assert!(frozen_first.record.unwrap().work.is_none());
    // The failed publication already wrote the complete record; release removes it once landing is done.
    let parquet = temp
        .path()
        .join("job_records")
        .join([hex_id(&execution.to_string()).as_str(), ".parquet"].concat());
    assert_discarded_parquet(&parquet);
    connection
        .execute(
            "UPDATE project_slot_definitions SET schema_json = '{\"type\":\"number\"}' WHERE project_id = 'project-1'",
            (),
        )
        .await
        .unwrap();
    connection
        .execute("DELETE FROM project_canvas_scripts WHERE owner_key = 'project-1'", ())
        .await
        .unwrap();
    let retry = hook.hand_off_landing(execution, LandingOutcome::Discarded);
    let respond = respond_prepared_import(
        &mut bus,
        &ciphertext,
        "retry must import the prepared ciphertext without encrypting",
    );
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(retry, respond) })
        .await
        .unwrap();
    assert!(result.is_ok());
    assert!(!execution_root.join(".jj").exists());
    // The worker releases a done landing at once: local payload and frozen inputs go, the descriptor stays.
    let frozen = landing::frozen_record(temp.path(), flow, execution)
        .await
        .unwrap();
    assert!(frozen.capture.is_none() && frozen.record.is_none());
    let descriptor = frozen.descriptor.unwrap();
    assert!(ticket_requests.try_recv().is_err());
    assert!(!parquet.exists() && !parquet.with_extension("prepared.json").exists());
    assert!(
        tokio::time::timeout(
            Duration::from_secs(5),
            hook.hand_off_landing(execution, LandingOutcome::Discarded)
        )
        .await
        .unwrap()
        .is_ok()
    );
    assert!(ticket_requests.try_recv().is_err());
    assert_eq!(
        landing::frozen_record(temp.path(), flow, execution)
            .await
            .unwrap()
            .descriptor,
        Some(descriptor)
    );
    let mut rows = connection.query("SELECT landing_phase, landing_result_json, publication_descriptor_json FROM job_records WHERE execution_id = ?1", (execution.to_string(),)).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "done");
    let result: serde_json::Value = serde_json::from_str(&row.get::<String>(1).unwrap()).unwrap();
    assert_eq!(result["execution_id"], execution.to_string());
    assert!(row.get::<Option<String>>(2).unwrap().is_some());
    drop(rows);
    connection.execute("UPDATE job_records SET landing_capture_json = NULL, landing_record_json = NULL, publication_descriptor_json = NULL, record_location = '', discard_retention_deadline = 1 WHERE execution_id = ?1", (execution.to_string(),)).await.unwrap();
    assert!(
        hook.hand_off_landing(execution, LandingOutcome::Discarded)
            .await
            .is_ok()
    );
    assert!(matches!(
        hook.hand_off_landing(execution, LandingOutcome::Accepted)
            .await,
        Err(WorkspaceError::LandingDecisionFrozen)
    ));
    let expired = landing::frozen_record(temp.path(), flow, execution)
        .await
        .unwrap();
    assert!(expired.capture.is_none() && expired.record.is_none() && expired.descriptor.is_none());
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
}

async fn prepare_accepted_landing(temp: &TempDir, context: &FlowAppHookContext, hook: &YachWorkspaceHook) {
    use super::super::landing;
    use super::super::record::LandingCapture;
    use serde_json::json;
    let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.owner = Some(WorkspaceOwner {
        kind: WorkspaceOwnerKind::TicketStage,
        reference: context.flow_id.to_string(),
    });
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    fs::write(context.execution_root.join("src/main.rs"), "accepted work\n").unwrap();
    hook.landing(landing_context(context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    landing::freeze_capture(
        temp.path(),
        context.execution_id,
        &LandingCapture::Captured {
            stage_ref: Some("yach/ticket-1/1".into()),
            scripts: None,
            project_id: None,
            ticket_id: None,
            stage_number: None,
            schema_version_id: None,
            ticket_shape: None,
            schemas: Box::new(json!({})),
            values: Box::new(json!({})),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn accepted_worker_creates_stage_ref_after_publication_retry_and_successor_starts_from_it() {
    use super::super::landing;
    use std::time::Duration;

    let (temp, project_root, context, hook, initial_commit) = workspace_fixture().await;
    let original_index = fs::read(project_root.join(".git/index")).unwrap();
    prepare_accepted_landing(&temp, &context, &hook).await;
    let store = RootStore::new(temp.path());
    let hook = std::sync::Arc::new(hook);
    let (mut bus, worker) = start_test_landing_worker(hook.clone(), temp.path());
    let ciphertext = b"accepted-ciphertext".to_vec();
    let first = hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted);
    let respond = respond_failed_publication(&mut bus, context.execution_id, &ciphertext, false);
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(first, respond) })
        .await
        .unwrap();
    assert!(matches!(result, Err(WorkspaceError::PublishMachine(_))));
    let retry = hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted);
    let respond = respond_prepared_import(&mut bus, &ciphertext, "retry must reuse prepared ciphertext");
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(retry, respond) })
        .await
        .unwrap();
    assert!(result.is_ok());
    let repo = gix::open(&project_root).unwrap();
    let reference = repo.find_reference("refs/heads/yach/ticket-1/1").unwrap();
    let frozen = landing::frozen_record(temp.path(), context.flow_id, context.execution_id)
        .await
        .unwrap();
    let record = frozen.record.unwrap();
    assert_eq!(reference.id().detach().to_string(), record.work.unwrap().state);
    assert_eq!(git_head(&project_root).unwrap(), initial_commit);
    assert_eq!(fs::read(project_root.join("src/main.rs")).unwrap(), b"committed\n");
    assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), original_index);
    assert!(matches!(
        hook.hand_off_landing(context.execution_id, LandingOutcome::Discarded)
            .await,
        Err(WorkspaceError::LandingDecisionFrozen)
    ));
    // The worker releases the landed workspace itself; Flow's later release is a no-op.
    assert!(
        store
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!context.execution_root.exists());
    hook.release_artifacts(context.clone()).await.unwrap();
    assert!(
        !temp
            .path()
            .join("work")
            .join(context.execution_id.to_string())
            .exists()
    );
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
            ("successor-project", "Project", 1_i64),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
            ("successor-project", project_root.to_str().unwrap()),
        )
        .await
        .unwrap();
    let next_execution = FlowExecutionId(Uuid::new_v4());
    let next = FlowAppHookContext {
        execution_id: next_execution,
        flow_id: FlowId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: temp
            .path()
            .join("flows/executions")
            .join(next_execution.to_string()),
        invocation_kind: FlowInvocationKind::Manual,
    };
    fs::create_dir_all(&next.execution_root).unwrap();
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: next.flow_id,
            project_id: Some(ProjectId("successor-project".into())),
            source: WorkspaceIntentSource::RecordedLanding {
                flow_id: context.flow_id,
                execution_id: context.execution_id,
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    hook.takeoff(takeoff_context(&next)).await.unwrap();
    assert_eq!(
        fs::read(next.execution_root.join("src/main.rs")).unwrap(),
        b"accepted work\n"
    );
    assert_eq!(git_head(&project_root).unwrap(), initial_commit);
    assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), original_index);
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn accepted_non_ticket_work_keeps_execution_ref_after_release() {
    use super::super::landing;
    use super::super::record::{CaptureAbsentReason, LandingCapture, hex_id};
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{ContentRoot, EncryptedContent, MachineDomain};
    use aves::utils::test_support::MockBus;
    use std::sync::Arc;
    use std::time::Duration;

    let (temp, project_root, context, hook, initial_commit) = workspace_fixture().await;
    fs::write(context.execution_root.join("src/main.rs"), "task work\n").unwrap();
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    landing::freeze_capture(
        temp.path(),
        context.execution_id,
        &LandingCapture::Absent {
            reason: CaptureAbsentReason::NoTicketAssociation,
        },
    )
    .await
    .unwrap();
    let hook = Arc::new(hook);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    hook.set_landing_handoff(tx.clone());
    let (sender, mut bus) = MockBus::new(4);
    let bus_context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
    let worker = tokio::spawn(run_landing_worker(
        hook.clone(),
        rx,
        tx,
        bus_context,
        temp.path().to_path_buf(),
    ));
    let ciphertext = b"task-ciphertext".to_vec();
    let landing = hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted);
    let respond = async {
        let recipient = respond_machine_status(&mut bus).await;
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(
            matches!(&request.payload, MachineRequestPayload::EncryptContent { recipients, .. } if recipients == &vec![recipient.clone()])
        );
        request
            .reply_to
            .send(Ok(MachineResponse::ContentEncrypted {
                content: EncryptedContent {
                    execution_id: context.execution_id.to_string(),
                    format_version: DESCRIPTOR_FORMAT_VERSION,
                    ciphertext: ciphertext.clone(),
                    envelopes: vec![producer_envelope(recipient, &ciphertext)],
                },
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        request
            .reply_to
            .send(Ok(MachineResponse::ContentImported {
                root: ContentRoot::Raw(blake3::hash(&ciphertext).into()),
            }))
            .unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(landing, respond) })
        .await
        .unwrap();
    assert!(result.is_ok());
    let record = landing::frozen_record(temp.path(), context.flow_id, context.execution_id)
        .await
        .unwrap()
        .record
        .unwrap();
    let expected = record.work.unwrap().state;
    hook.release_artifacts(context.clone()).await.unwrap();
    let reference = [
        "refs/heads/yach/commit-back/",
        &hex_id(&context.execution_id.to_string()),
    ]
    .concat();
    let repo = gix::open(&project_root).unwrap();
    assert_eq!(
        repo.find_reference(reference.as_str())
            .unwrap()
            .id()
            .detach()
            .to_string(),
        expected
    );
    assert_eq!(git_head(&project_root).unwrap(), initial_commit);
    assert!(
        !temp
            .path()
            .join("work")
            .join(context.execution_id.to_string())
            .exists()
    );
    worker.abort();
}

fn test_definition(flow_id: FlowId) -> FlowDefinition {
    FlowDefinition {
        flow_id,
        name: "workspace-test".to_owned(),
        revision: 1,
        graph: FlowGraphAst {
            version: 1,
            root: GraphNode::Sequence { children: Vec::new() },
        },
        blackboard_defaults: serde_json::json!({}),
        editor_metadata: serde_json::json!({}),
        automatic_enabled: false,
        workspace_mappings: Vec::new(),
    }
}

fn takeoff_context(context: &FlowAppHookContext) -> FlowAppTakeoffContext {
    FlowAppTakeoffContext {
        execution: context.clone(),
        definition: test_definition(context.flow_id),
        pulse: serde_json::json!({}),
    }
}

#[tokio::test]
async fn takeoff_refuses_standard_debate_before_workspace_preparation() {
    use serde_json::json;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    for nested in [false, true] {
        for with_intent in [false, true] {
            let execution = FlowAppHookContext {
                flow_id: FlowId(Uuid::new_v4()),
                execution_id: FlowExecutionId(Uuid::new_v4()),
                definition_revision: 1,
                execution_root: temp.path().join("execution"),
                invocation_kind: FlowInvocationKind::Manual,
            };
            if with_intent {
                WorkspaceIntent::save(
                    temp.path(),
                    WorkspaceIntent {
                        flow_id: execution.flow_id,
                        project_id: None,
                        source: WorkspaceIntentSource::Project {
                            root: HandedOverProjectRoot::new(temp.path()).unwrap(),
                        },
                        scope: None,
                        agent_identity: None,
                        team: None,
                        cancel_mode: WorkspaceCancelMode::Discard,
                        owner: None,
                        controller: None,
                        review_parent: None,
                        phase_branch: None,
                    },
                )
                .await
                .unwrap();
            }
            let leaf = json!({"type":"Leaf", "node": {
                "node_kind":"DebateNode", "id":Uuid::new_v4(), "label":"debate",
                "constraints":{"runtime":{},"capabilities":[]},
                "data_space":{"code_paths":[],"state_paths":[]},
                "configuration":{}, "inputs":[], "outputs":[]
            }});
            let root = if nested {
                json!({"type":"Sequence", "children":[{"type":"AlwaysSucceed", "child":leaf}]})
            } else {
                leaf
            };
            let mut request = takeoff_context(&execution);
            request.definition.graph = serde_json::from_value(json!({"version":1,"root":root})).unwrap();
            assert!(hook.takeoff(request).await.is_err());
            assert!(!execution.execution_root.exists());
        }
    }
}

#[tokio::test]
async fn takeoff_allows_gate_debate_without_a_workspace_intent() {
    use serde_json::json;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    let execution = FlowAppHookContext {
        flow_id: FlowId(Uuid::new_v4()),
        execution_id: FlowExecutionId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: temp.path().join("execution"),
        invocation_kind: FlowInvocationKind::Manual,
    };
    let mut request = takeoff_context(&execution);
    request.definition.graph = serde_json::from_value(json!({"version":1, "root": {
        "type":"Leaf", "node": {
            "node_kind":"GateDebate", "id":Uuid::new_v4(), "label":"gate debate",
            "constraints":{"runtime":{},"capabilities":[]},
            "data_space":{"code_paths":[],"state_paths":[]},
            "configuration":{}, "inputs":[], "outputs":[]
        }
    }}))
    .unwrap();
    assert_eq!(
        hook.takeoff(request).await.unwrap().execution_root,
        execution.execution_root
    );
}

fn checkpoint_context(context: &FlowAppHookContext) -> FlowAppCheckpointContext {
    FlowAppCheckpointContext {
        execution: context.clone(),
        previous_entries: Default::default(),
        sequence: 1,
    }
}

fn restore_context(context: &FlowAppHookContext) -> FlowAppRestoreContext {
    FlowAppRestoreContext {
        execution: context.clone(),
        definition: test_definition(context.flow_id),
        workspace_checkpoint: None,
        workspace_entries: Default::default(),
        imported_workspace_root: None,
    }
}

async fn workspace_fixture() -> (TempDir, PathBuf, FlowAppHookContext, YachWorkspaceHook, String) {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let execution_root = temp
        .path()
        .join("flows/executions")
        .join(execution_id.to_string());
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&execution_root).unwrap();
    let project_commit = project(&project_root);
    let context = FlowAppHookContext {
        execution_id,
        flow_id: FlowId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: execution_root.clone(),
        invocation_kind: FlowInvocationKind::Manual,
    };
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: context.flow_id,
            project_id: None,
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    hook.takeoff(takeoff_context(&context)).await.unwrap();
    (temp, project_root, context, hook, project_commit)
}

struct LandingWorkerFixture {
    hook: std::sync::Arc<YachWorkspaceHook>,
    bus: aves::utils::test_support::MockBus,
    context: BusRpcContext,
    worker: tokio::task::JoinHandle<()>,
}

impl LandingWorkerFixture {
    fn new(hook: YachWorkspaceHook, config_dir: &Path) -> Self {
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::utils::test_support::MockBus;

        let hook = std::sync::Arc::new(hook);
        let (handoff, receiver) = tokio::sync::mpsc::unbounded_channel();
        hook.set_landing_handoff(handoff.clone());
        let (sender, bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let worker = tokio::spawn(run_landing_worker(
            hook.clone(),
            receiver,
            handoff,
            context.clone(),
            config_dir.to_path_buf(),
        ));
        Self {
            hook,
            bus,
            context,
            worker,
        }
    }

    async fn decide(
        &mut self,
        execution: FlowExecutionId,
        decision: LandingOutcome,
        first: bool,
        fail_import: bool,
    ) -> Result<(), WorkspaceError> {
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{ContentRoot, EncryptedContent, MachineDomain, MachineError};
        use std::time::Duration;

        let ciphertext = b"landing-fixture-ciphertext".to_vec();
        // The ceremony alone, without the worker's release, so tests can inspect what landing leaves behind.
        let decision_future = self
            .hook
            .decide_landing(&self.context, execution, decision, None);
        let respond = async {
            if first && decision == LandingOutcome::Discarded {
                use aves::config::{ConfigDomain, ConfigRequest, ConfigRequestPayload, ConfigResponse};

                let request = self
                    .bus
                    .expect_request::<ConfigDomain, ConfigRequest>(Duration::from_secs(5))
                    .await;
                assert!(matches!(request.payload, ConfigRequestPayload::GetConfigSection { .. }));
                request
                    .reply_to
                    .send(Ok(ConfigResponse::ConfigSection {
                        value: serde_json::json!({"discarded_record_retention_days": 7}),
                    }))
                    .unwrap();
            }
            let recipient = respond_machine_status(&mut self.bus).await;
            if first {
                let request = self
                    .bus
                    .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                    .await;
                assert!(
                    matches!(&request.payload, MachineRequestPayload::EncryptContent { recipients, .. } if recipients == &vec![recipient.clone()])
                );
                request
                    .reply_to
                    .send(Ok(MachineResponse::ContentEncrypted {
                        content: EncryptedContent {
                            execution_id: execution.to_string(),
                            format_version: DESCRIPTOR_FORMAT_VERSION,
                            ciphertext: ciphertext.clone(),
                            envelopes: vec![producer_envelope(recipient, &ciphertext)],
                        },
                    }))
                    .unwrap();
            }
            let request = self
                .bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            match request.payload {
                MachineRequestPayload::ImportContent { bytes, .. } => assert_eq!(bytes, ciphertext),
                _ => panic!("landing must import the prepared ciphertext"),
            }
            let result = if fail_import {
                Err(MachineError::ContentUnavailable)
            } else {
                Ok(MachineResponse::ContentImported {
                    root: ContentRoot::Raw(blake3::hash(&ciphertext).into()),
                })
            };
            request.reply_to.send(result).unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(decision_future, respond)
        })
        .await
        .unwrap();
        result
    }
}

impl Drop for LandingWorkerFixture {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[tokio::test]
async fn trait_selects_and_reuses_confined_root_from_empty_context() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    project(&project_root);
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    let mut context = FlowAppHookContext {
        execution_id: FlowExecutionId(Uuid::new_v4()),
        flow_id: FlowId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: PathBuf::new(),
        invocation_kind: FlowInvocationKind::Manual,
    };
    assert!(
        hook.execution_root(context.clone())
            .await
            .unwrap()
            .as_os_str()
            .is_empty()
    );
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: context.flow_id,
            project_id: None,
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    let selected = hook.execution_root(context.clone()).await.unwrap();
    assert_eq!(
        selected,
        temp.path()
            .canonicalize()
            .unwrap()
            .join("flows/executions")
            .join(context.execution_id.to_string())
    );
    assert!(!selected.exists());
    context.execution_root = selected.clone();
    assert_eq!(
        hook.takeoff(takeoff_context(&context))
            .await
            .unwrap()
            .execution_root,
        selected
    );
    let mut empty = context.clone();
    empty.execution_root = PathBuf::new();
    assert_eq!(hook.execution_root(empty).await.unwrap(), selected);
    hook.checkpoint(checkpoint_context(&context)).await.unwrap();
    fs::remove_dir_all(&selected).unwrap();
    assert_eq!(hook.restore(restore_context(&context)).await.unwrap(), selected);
    assert!(selected.join(".jj").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn selected_root_rejects_symlinked_execution_parent() {
    let temp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    project(&project_root);
    fs::create_dir(temp.path().join("flows")).unwrap();
    symlink(outside.path(), temp.path().join("flows/executions")).unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    let mut context = FlowAppHookContext {
        execution_id: FlowExecutionId(Uuid::new_v4()),
        flow_id: FlowId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: PathBuf::new(),
        invocation_kind: FlowInvocationKind::Manual,
    };
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: context.flow_id,
            project_id: None,
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    context.execution_root = hook.execution_root(context.clone()).await.unwrap();
    assert!(hook.takeoff(takeoff_context(&context)).await.is_err());
    assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn local_legacy_landing_keeps_workspace_files_outside_the_capture() {
    use super::super::landing::{decode_identity, read_row};
    use super::super::task_capture::{read_close, write_close};

    let (temp, project_root, context, hook, base) = workspace_fixture().await;
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let execution = context.execution_id.to_string();
    // A frozen capture with none of the subsequent workspace edits.
    write_close(&connection, &execution, Some(&base), 1)
        .await
        .unwrap();
    fs::write(context.execution_root.join("outside-task-list.rs"), "// reviewed\n").unwrap();
    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();
    LandingWorkerFixture::new(hook, temp.path())
        .decide(context.execution_id, LandingOutcome::Accepted, true, false)
        .await
        .unwrap();

    let row = read_row(temp.path(), context.execution_id)
        .await
        .unwrap()
        .unwrap();
    let identity = decode_identity(row.identity.as_deref().unwrap()).unwrap();
    let landed = gix::ObjectId::from_hex(identity.commit_id().hex().as_bytes()).unwrap();
    let repository = gix::open(project_root).unwrap();
    let entry = repository
        .find_commit(landed)
        .unwrap()
        .tree()
        .unwrap()
        .lookup_entry_by_path("outside-task-list.rs")
        .unwrap()
        .expect("landing must include the reviewed workspace file");
    assert_eq!(entry.object().unwrap().data.as_slice(), b"// reviewed\n");
    assert_eq!(read_close(&connection, &execution).await.unwrap(), Some(Some(base)));
}

#[tokio::test]
async fn landing_notifies_project_only_after_record_is_durable() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: context.flow_id,
            project_id: Some(ProjectId("project-1".to_owned())),
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
    hook.set_project_broadcasts(sender);
    fs::write(context.execution_root.join("src/main.rs"), "notification work\n").unwrap();
    hook.checkpoint(checkpoint_context(&context)).await.unwrap();
    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();
    let mut worker = LandingWorkerFixture::new(hook, temp.path());
    assert!(matches!(
        worker
            .decide(context.execution_id, LandingOutcome::Accepted, true, true)
            .await,
        Err(WorkspaceError::PublishMachine(_))
    ));
    assert!(receiver.try_recv().is_err());
    let row = super::super::landing::read_row(temp.path(), context.execution_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(row.phase, "done");
    worker
        .decide(context.execution_id, LandingOutcome::Accepted, false, false)
        .await
        .unwrap();
    let row = super::super::landing::read_row(temp.path(), context.execution_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.phase, "done");
    assert!(
        matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
    );
    worker
        .hook
        .hand_off_landing(context.execution_id, LandingOutcome::Accepted)
        .await
        .unwrap();
    assert!(receiver.try_recv().is_err());
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT landing_marker FROM job_records WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
}

#[tokio::test]
async fn takeoff_notifies_project_after_root_is_durable() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let execution_root = temp
        .path()
        .join("flows/executions")
        .join(execution_id.to_string());
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&execution_root).unwrap();
    project(&project_root);
    let context = FlowAppHookContext {
        execution_id,
        flow_id: FlowId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: execution_root.clone(),
        invocation_kind: FlowInvocationKind::Manual,
    };
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: context.flow_id,
            project_id: Some(ProjectId("project-1".to_owned())),
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
    hook.set_project_broadcasts(sender);
    hook.takeoff(takeoff_context(&context)).await.unwrap();
    assert!(
        matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
    );
    assert!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn lifecycle_hooks_without_intent_do_not_create_workspace_artifacts() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let mut user = ConfigLayer::empty(ConfigSource::User);
    user.set_value("user.name", "Fixture").unwrap();
    user.set_value("user.email", "fixture@example.invalid")
        .unwrap();
    let mut config = StackedConfig::with_defaults();
    config.add_layer(user);
    let hook = YachWorkspaceHook::new(
        temp.path().to_path_buf(),
        UserSettings::from_config_and_home_dir(config, None).unwrap(),
    );
    let context = FlowAppHookContext {
        execution_id: FlowExecutionId(Uuid::new_v4()),
        flow_id: FlowId(Uuid::new_v4()),
        definition_revision: 1,
        execution_root: temp.path().join("execution"),
        invocation_kind: FlowInvocationKind::Manual,
    };
    hook.takeoff(takeoff_context(&context)).await.unwrap();
    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();
    hook.release_artifacts(context.clone()).await.unwrap();
    assert!(!context.execution_root.exists());
    assert!(!temp.path().join("work").exists());
    assert!(!temp.path().join("job_records").exists());
}

#[tokio::test]
async fn release_after_landing_is_repeatable_and_removes_archive_record_and_roots() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let execution_root = temp
        .path()
        .join("flows/executions")
        .join(execution_id.to_string());
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&execution_root).unwrap();
    let project_commit = project(&project_root);
    let initial_head = gix::open(&project_root)
        .unwrap()
        .head_id()
        .unwrap()
        .to_string();
    let initial_head_name = gix::open(&project_root)
        .unwrap()
        .head_name()
        .unwrap()
        .unwrap()
        .to_string();
    let mut initial_files = Vec::new();
    worktree_files(&project_root, &project_root, &mut initial_files);
    let initial_index = fs::read(project_root.join(".git/index")).unwrap();
    let initial_config = fs::read(project_root.join(".git/config")).unwrap();
    let flow_id = FlowId(Uuid::new_v4());
    let context = FlowAppHookContext {
        execution_id,
        flow_id,
        definition_revision: 1,
        execution_root: execution_root.clone(),
        invocation_kind: FlowInvocationKind::Manual,
    };
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id,
            project_id: None,
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    hook.takeoff(takeoff_context(&context)).await.unwrap();
    assert!(execution_root.join(".git").is_file());
    assert!(!project_root.join(".jj").exists());
    fs::write(execution_root.join("src/main.rs"), "agent edit\n").unwrap();
    assert_eq!(
        hook.checkpoint(checkpoint_context(&context)).await.unwrap(),
        FlowAppCheckpointResult::default()
    );
    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();
    let mut worker = LandingWorkerFixture::new(hook, temp.path());
    worker
        .decide(execution_id, LandingOutcome::Accepted, true, false)
        .await
        .unwrap();
    let archive = temp.path().join("work").join(execution_id.to_string());
    assert!(archive.is_dir());
    assert!(!archive.join(".git").exists());
    let record_file = temp.path().join("job_records").join(
        [
            super::super::record::hex_id(&execution_id.to_string()).as_str(),
            ".parquet",
        ]
        .concat(),
    );
    let mut reader = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(&record_file).unwrap())
        .unwrap()
        .build()
        .unwrap();
    let batch = reader.next().unwrap().unwrap();
    let work_id_index = batch.schema().index_of("work_state_id").unwrap();
    let landed_commit = batch
        .column(work_id_index)
        .as_any()
        .downcast_ref::<arrow::array::StringArray>()
        .unwrap()
        .value(0)
        .to_owned();
    let service = WorkspaceService::new(temp.path().to_path_buf(), settings());
    let result = service
        .commit_back(&project_root, &[execution_id], Some("yach/review-f4"))
        .await
        .unwrap();
    let project_repo = gix::open(&project_root).unwrap();
    let landed_ref = project_repo
        .find_reference("refs/heads/yach/review-f4")
        .unwrap();
    assert_eq!(landed_ref.id().to_string(), landed_commit);
    assert_eq!(result.final_commit_id.hex(), landed_commit);
    assert_eq!(project_repo.head_id().unwrap().to_string(), initial_head);
    assert_eq!(
        project_repo.head_name().unwrap().unwrap().to_string(),
        initial_head_name
    );
    let landed_object = project_repo.find_object(landed_ref.id()).unwrap();
    let landed = landed_object.try_into_commit().unwrap();
    let parents = landed
        .parent_ids()
        .map(|parent| parent.to_string())
        .collect::<Vec<_>>();
    assert_eq!(parents, std::slice::from_ref(&project_commit));
    let mut final_files = Vec::new();
    worktree_files(&project_root, &project_root, &mut final_files);
    assert_eq!(final_files, initial_files);
    assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), initial_index);
    assert_eq!(fs::read(project_root.join(".git/config")).unwrap(), initial_config);
    assert!(
        service
            .commit_back(&project_root, &[execution_id], Some("yach/review-f4"))
            .await
            .is_ok()
    );
    let mut occupied_project = gix::open(&project_root).unwrap();
    {
        let mut config = occupied_project.config_snapshot_mut();
        config.set_value(&Committer::NAME, "Fixture").unwrap();
        config
            .set_value(&Committer::EMAIL, "fixture@example.invalid")
            .unwrap();
        config.commit().unwrap();
    }
    let baseline = gix::ObjectId::from_hex(project_commit.as_bytes()).unwrap();
    occupied_project
        .reference(
            "refs/heads/yach/occupied",
            baseline,
            PreviousValue::MustNotExist,
            "fixture",
        )
        .unwrap();
    assert!(
        service
            .commit_back(&project_root, &[execution_id], Some("yach/occupied"))
            .await
            .is_err()
    );
    assert_eq!(
        gix::open(&project_root)
            .unwrap()
            .find_reference("refs/heads/yach/occupied")
            .unwrap()
            .id()
            .detach(),
        baseline
    );
    worker
        .hook
        .landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();
    let root = load_execution_root(temp.path(), execution_id)
        .await
        .unwrap();
    assert_eq!(root.commit_id, project_commit);
    worker
        .hook
        .release_artifacts(context.clone())
        .await
        .unwrap();
    worker.hook.release_artifacts(context).await.unwrap();
    assert!(!archive.exists());
    assert!(
        gix::open(&project_root)
            .unwrap()
            .find_commit(landed_ref.id().detach())
            .is_ok()
    );
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    // Release retains the durable projection for landing reads after payload removal.
    let mut record_rows = connection
        .query("SELECT execution_id, landing_result_json FROM job_records", ())
        .await
        .unwrap();
    let record_row = record_rows.next().await.unwrap().unwrap();
    assert_eq!(record_row.get::<String>(0).unwrap(), execution_id.to_string());
    assert!(record_row.get::<Option<String>>(1).unwrap().is_some());
    assert!(record_rows.next().await.unwrap().is_none());
    let mut root_rows = connection
        .query("SELECT execution_id FROM workspace_roots", ())
        .await
        .unwrap();
    assert!(root_rows.next().await.unwrap().is_none());
    assert!(!execution_root.exists());
    assert!(!record_file.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn checkpoint_commits_symlink_and_skips_ignored_file() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    symlink("src/main.rs", context.execution_root.join("source-link")).unwrap();
    fs::write(context.execution_root.join("ignored.txt"), "must not land\n").unwrap();

    assert_eq!(
        hook.checkpoint(checkpoint_context(&context)).await.unwrap(),
        FlowAppCheckpointResult::default()
    );

    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    let commit = row.get::<String>(0).unwrap();
    let repo = gix::open(&project_root).unwrap();
    let object_id = gix::ObjectId::from_hex(commit.as_bytes()).unwrap();
    let landed = repo.find_commit(object_id).unwrap();
    let tree = landed.tree().unwrap();
    assert!(tree.lookup_entry_by_path("source-link").unwrap().is_some());
    assert!(tree.lookup_entry_by_path("ignored.txt").unwrap().is_none());
}

#[tokio::test]
async fn restore_brings_back_checkpoint_into_fresh_root() {
    let (_temp, _project_root, context, hook, _) = workspace_fixture().await;
    fs::write(context.execution_root.join("src/main.rs"), "checkpointed\n").unwrap();
    hook.checkpoint(checkpoint_context(&context)).await.unwrap();
    fs::remove_dir_all(&context.execution_root).unwrap();
    fs::create_dir_all(&context.execution_root).unwrap();

    hook.restore(restore_context(&context)).await.unwrap();

    assert_eq!(
        fs::read(context.execution_root.join("src/main.rs")).unwrap(),
        b"checkpointed\n"
    );
    assert!(context.execution_root.join(".jj").is_dir());
}

#[tokio::test]
async fn release_before_landing_refuses_and_keeps_every_artifact() {
    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    hook.checkpoint(checkpoint_context(&context)).await.unwrap();
    let archive = temp
        .path()
        .join("work")
        .join(context.execution_id.to_string());
    fs::create_dir_all(&archive).unwrap();
    fs::write(archive.join("marker"), b"retained").unwrap();

    let error = hook.release_artifacts(context.clone()).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<WorkspaceError>(),
        Some(WorkspaceError::LandingIncomplete)
    ));

    assert!(context.execution_root.join(".jj").is_dir());
    assert_eq!(fs::read(archive.join("marker")).unwrap(), b"retained");
    assert!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_some()
    );
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_some());
    let records = temp.path().join("job_records");
    assert!(!records.exists() || fs::read_dir(&records).unwrap().next().is_none());
}

#[tokio::test]
async fn removal_deletes_session_files_and_is_retryable() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("execution");
    std::fs::create_dir_all(root.join("team")).unwrap();
    std::fs::write(root.join("team").join("bundle"), b"private").unwrap();
    std::fs::write(root.join("log"), b"private").unwrap();
    remove_execution_root(&root).await.unwrap();
    assert!(!root.exists());
    remove_execution_root(&root).await.unwrap();
}

#[tokio::test]
async fn release_rejects_project_or_unconfined_session_roots() {
    let (temp, project, context, _hook, _) = workspace_fixture().await;
    let mut root = load_execution_root(temp.path(), context.execution_id)
        .await
        .unwrap();
    root.mount_point = project.canonicalize().unwrap();
    assert!(validate_release_root(&project, &root).await.is_err());
    let outside = TempDir::new().unwrap();
    root.mount_point = outside.path().canonicalize().unwrap();
    assert!(validate_release_root(outside.path(), &root).await.is_err());
    assert!(project.join("src/main.rs").exists());
}

#[tokio::test]
async fn delegated_release_waits_for_ack_then_unpins_once() {
    use super::super::publish::PublishedRecord;
    use super::super::record::hex_id;
    use crate::project::delegation::DelegationManifest;
    use crate::project::transfer::{PublishedRepositoryPack, pin_delegation_result, store_path};
    use aves::auth::{Jwt, MachineIssuerId};
    use aves::bus::BusRpcContext;
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{ContentRoot, MachineDomain};
    use aves::utils::test_support::MockBus;
    use serde_json::json;

    let (temp, _, context, hook, _) = workspace_fixture().await;
    let id = Uuid::new_v4();
    let transfer = Uuid::new_v4();
    let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
    let executor = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
    let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.controller = Some(controller.to_string());
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    let store = store_path(temp.path());
    fs::create_dir_all(&store).unwrap();
    let repo = gix::init_bare(&store).unwrap();
    let sig = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "0 +0000",
    };
    let commit = repo
        .commit_as(
            sig,
            sig,
            "refs/heads/fixture",
            "result",
            gix::ObjectId::empty_tree(repo.object_hash()),
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach()
        .to_string();
    pin_delegation_result(temp.path(), id, &commit).unwrap();
    let reference = ["refs/heads/yach/delegation-results/", &id.to_string()].concat();
    let graph = json!({"version": 1, "root": {"type":"Leaf", "node": {
        "node_kind":"EchoNode", "id":Uuid::new_v4(), "label":"echo",
        "constraints":{"runtime":{},"capabilities":[]}, "data_space":{"code_paths":[],"state_paths":[]},
        "configuration":{}, "inputs":[], "outputs":[]
    }}});
    let manifest = DelegationManifest {
        purpose: Default::default(),
        project_id: "project".into(),
        controller,
        executor,
        flow_id: context.flow_id,
        base_commit: commit.clone(),
        definition: FlowDefinition {
            flow_id: context.flow_id,
            name: "flow".into(),
            revision: 1,
            graph: serde_json::from_value(graph).unwrap(),
            blackboard_defaults: json!({}),
            editor_metadata: json!({}),
            automatic_enabled: true,
            workspace_mappings: Vec::new(),
        },
        interactive_launch: None,
        interactive_subject: None,
        interactive_initial_prompt: None,
        session_name: None,
        transfer_grants: Vec::new(),
    };
    let pack = PublishedRepositoryPack {
        delegation_id: id,
        transfer_id: transfer,
        root: ContentRoot::Raw(blake3::hash(b"pack").into()),
        format_version: 1,
        envelopes: Vec::new(),
    };
    let directory = temp.path().join("job_records");
    fs::create_dir_all(&directory).unwrap();
    let parquet = directory.join([hex_id(&context.execution_id.to_string()).as_str(), ".parquet"].concat());
    fs::write(&parquet, b"record").unwrap();
    let descriptor = PublishedRecord {
        root: ContentRoot::Raw(blake3::hash(b"record").into()),
        execution_id: context.execution_id,
        format_version: DESCRIPTOR_FORMAT_VERSION,
        envelopes: Vec::new(),
    };
    let landing = crate::project::types::ProjectLanding {
        flow_id: context.flow_id,
        execution_id: context.execution_id,
        record_location: parquet.to_str().unwrap().into(),
        root_id: "fixture".into(),
        workspace_path: context.execution_root.clone(),
        work: None,
    };
    let db = open_local_db(temp.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("INSERT INTO project_delegations (id, manifest, phase, execution_id, result_commit, result_transfer_id, result_descriptor_json) VALUES (?1, ?2, 'finished', ?3, ?4, ?5, ?6)",
            (id.to_string(), serde_json::to_string(&manifest).unwrap(), serde_json::to_string(&context.execution_id).unwrap(), commit, transfer.to_string(), serde_json::to_string(&pack).unwrap())).await.unwrap();
    conn.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, discard_retention_deadline, publication_descriptor_json, landing_result_json) VALUES (?1, ?2, ?3, 1, 'done', 'discarded', 9999999999, ?4, ?5)",
            (context.execution_id.to_string(), context.flow_id.to_string(), parquet.to_str().unwrap(), serde_json::to_string(&descriptor).unwrap(), serde_json::to_string(&landing).unwrap())).await.unwrap();
    assert!(matches!(
        hook.release_inner(context.clone()).await,
        Err(super::WorkspaceError::ResultNotAcknowledged)
    ));
    assert!(
        repo.try_find_reference(reference.as_str())
            .unwrap()
            .is_some()
    );
    conn.execute(
        "UPDATE project_delegations SET result_acknowledged = 1 WHERE id = ?1",
        (id.to_string(),),
    )
    .await
    .unwrap();
    let (sender, mut bus) = MockBus::new(4);
    let bus_context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
    let (disable, _receiver) = tokio::sync::mpsc::channel(1);
    hook.set_task_fence(bus_context, disable);
    let responder = async {
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(std::time::Duration::from_secs(5))
            .await;
        assert!(
            matches!(request.payload, MachineRequestPayload::UnpinContent { tag } if tag == ["yach-pack-", &id.to_string(), "-", &transfer.to_string()].concat())
        );
        request.reply_to.send(Ok(MachineResponse::Success)).unwrap();
    };
    let (released, ()) = tokio::join!(hook.release_inner(context.clone()), responder);
    released.unwrap();
    assert!(
        repo.try_find_reference(reference.as_str())
            .unwrap()
            .is_none()
    );
    hook.release_inner(context).await.unwrap();
}

#[tokio::test]
async fn release_preserves_discard_descriptor_and_deadline_across_retries() {
    use super::super::publish::PublishedRecord;
    use super::super::record::hex_id;
    use aves::machine::ContentRoot;

    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    let execution = context.execution_id.to_string();
    fs::write(context.execution_root.join("session-secret"), b"discarded work").unwrap();
    let dir = temp.path().join("job_records");
    fs::create_dir_all(&dir).unwrap();
    let parquet = dir.join([hex_id(&execution).as_str(), ".parquet"].concat());
    let prepared = parquet.with_extension("prepared.json");
    let temporary = dir.join([".", hex_id(&execution).as_str(), ".partial.tmp"].concat());
    fs::write(&parquet, b"plaintext").unwrap();
    fs::write(&prepared, b"ciphertext preparation").unwrap();
    fs::write(&temporary, b"partial record").unwrap();
    let archive = temp.path().join("work").join(&execution);
    fs::create_dir_all(&archive).unwrap();
    fs::write(archive.join("auxiliary"), b"work").unwrap();
    let descriptor = PublishedRecord {
        root: ContentRoot::Raw(blake3::hash(b"ciphertext").into()),
        execution_id: context.execution_id,
        format_version: DESCRIPTOR_FORMAT_VERSION,
        envelopes: Vec::new(),
    };
    let json = serde_json::to_string(&descriptor).unwrap();
    let result = serde_json::to_string(&crate::project::types::ProjectLanding {
        flow_id: context.flow_id,
        execution_id: context.execution_id,
        record_location: parquet.to_str().unwrap().into(),
        root_id: "discard-root".into(),
        workspace_path: context.execution_root.clone(),
        work: None,
    })
    .unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, publication_descriptor_json, discard_retention_deadline, landing_result_json, landing_capture_json, landing_record_json) VALUES (?1, ?2, ?3, 1, 'chain_submitted', 'discarded', ?4, 123456, ?5, 'capture', 'record')",
            (execution.as_str(), context.flow_id.to_string(), parquet.to_str().unwrap(), json.as_str(), result.as_str()),
        ).await.unwrap();
    assert!(hook.release_inner(context.clone()).await.is_err());
    assert!(parquet.exists() && prepared.exists() && temporary.exists() && archive.exists());
    assert!(context.execution_root.join("session-secret").exists());
    connection
        .execute(
            "UPDATE job_records SET landing_phase = 'done' WHERE execution_id = ?1",
            (execution.as_str(),),
        )
        .await
        .unwrap();
    connection
        .execute(
            "UPDATE job_records SET publication_descriptor_json = NULL WHERE execution_id = ?1",
            (execution.as_str(),),
        )
        .await
        .unwrap();
    assert!(hook.release_inner(context.clone()).await.is_err());
    assert!(parquet.exists() && prepared.exists() && temporary.exists() && archive.exists());
    assert!(context.execution_root.join("session-secret").exists());
    connection
        .execute(
            "UPDATE job_records SET publication_descriptor_json = ?2 WHERE execution_id = ?1",
            (execution.as_str(), json.as_str()),
        )
        .await
        .unwrap();
    hook.release_inner(context.clone()).await.unwrap();
    hook.release_inner(context.clone()).await.unwrap();
    assert!(!parquet.exists() && !prepared.exists() && !temporary.exists() && !archive.exists());
    assert!(!context.execution_root.exists());
    assert!(project_root.join("src/main.rs").exists());
    assert!(matches!(
        super::super::record::JobRecordStore::new(temp.path())
            .read_landing(context.flow_id, context.execution_id)
            .await
            .unwrap(),
        crate::project::ProjectLandingState::Landed { .. }
    ));
    let mut rows = connection.query("SELECT publication_descriptor_json, discard_retention_deadline, landing_result_json, landing_capture_json, landing_record_json FROM job_records WHERE execution_id = ?1", (execution.as_str(),)).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), json);
    assert_eq!(row.get::<i64>(1).unwrap(), 123456);
    assert_eq!(row.get::<String>(2).unwrap(), result);
    assert!(row.get::<Option<String>>(3).unwrap().is_none());
    assert!(row.get::<Option<String>>(4).unwrap().is_none());
    drop(rows);
    connection
        .execute(
            "UPDATE job_records SET publication_descriptor_json = NULL, record_location = '' WHERE execution_id = ?1",
            (execution.as_str(),),
        )
        .await
        .unwrap();
    hook.release_inner(context).await.unwrap();
}

#[tokio::test]
async fn accepted_release_keeps_publication_and_result_identity() {
    use super::super::publish::PublishedRecord;
    use super::super::record::hex_id;
    use aves::machine::ContentRoot;

    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    let execution = context.execution_id.to_string();
    let directory = temp.path().join("job_records");
    fs::create_dir_all(&directory).unwrap();
    let parquet = directory.join([hex_id(&execution).as_str(), ".parquet"].concat());
    fs::write(&parquet, b"plaintext").unwrap();
    let json = serde_json::to_string(&PublishedRecord {
        root: ContentRoot::Raw(blake3::hash(b"accepted ciphertext").into()),
        execution_id: context.execution_id,
        format_version: DESCRIPTOR_FORMAT_VERSION,
        envelopes: Vec::new(),
    })
    .unwrap();
    let result = serde_json::to_string(&crate::project::types::ProjectLanding {
        flow_id: context.flow_id,
        execution_id: context.execution_id,
        record_location: parquet.to_str().unwrap().into(),
        root_id: "accepted-root".into(),
        workspace_path: context.execution_root.clone(),
        work: Some(crate::project::types::ProjectWorkIdentity {
            logical: "change".into(),
            state: "commit".into(),
            physical: "workspace".into(),
            restart: None,
        }),
    })
    .unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, publication_descriptor_json, landing_result_json) VALUES (?1, ?2, ?3, 1, 'done', 'accepted', ?4, ?5)",
            (execution.as_str(), context.flow_id.to_string(), parquet.to_str().unwrap(), json.as_str(), result.as_str()),
        ).await.unwrap();
    let store = super::super::record::JobRecordStore::new(temp.path());
    connection
        .execute(
            "UPDATE job_records SET landing_result_json = NULL WHERE execution_id = ?1",
            (execution.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .read_landing(context.flow_id, context.execution_id)
            .await,
        Err(WorkspaceError::LandingIncomplete)
    ));
    assert!(hook.release_inner(context.clone()).await.is_err());
    assert!(parquet.exists());
    connection
        .execute(
            "UPDATE job_records SET landing_result_json = 'not-json' WHERE execution_id = ?1",
            (execution.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .read_landing(context.flow_id, context.execution_id)
            .await,
        Err(WorkspaceError::CommitBackRecordInvalid)
    ));
    assert!(hook.release_inner(context.clone()).await.is_err());
    let mut wrong: crate::project::types::ProjectLanding = serde_json::from_str(&result).unwrap();
    wrong.execution_id = FlowExecutionId(Uuid::new_v4());
    let wrong = serde_json::to_string(&wrong).unwrap();
    connection
        .execute(
            "UPDATE job_records SET landing_result_json = ?2 WHERE execution_id = ?1",
            (execution.as_str(), wrong.as_str()),
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .read_landing(context.flow_id, context.execution_id)
            .await,
        Err(WorkspaceError::JobRecordExecutionMismatch)
    ));
    assert!(hook.release_inner(context.clone()).await.is_err());
    assert!(matches!(
        store
            .read_landing(FlowId(Uuid::new_v4()), context.execution_id)
            .await,
        Err(WorkspaceError::JobRecordExecutionMismatch)
    ));
    connection
        .execute(
            "UPDATE job_records SET landing_result_json = ?2 WHERE execution_id = ?1",
            (execution.as_str(), result.as_str()),
        )
        .await
        .unwrap();
    hook.release_inner(context.clone()).await.unwrap();
    hook.release_inner(context.clone()).await.unwrap();
    assert!(!parquet.exists());
    let state = store
        .read_landing(context.flow_id, context.execution_id)
        .await
        .unwrap();
    let crate::project::ProjectLandingState::Landed { landing } = state else {
        panic!("expected landed")
    };
    assert_eq!(landing.flow_id, context.flow_id);
    assert_eq!(landing.execution_id, context.execution_id);
    assert_eq!(landing.root_id, "accepted-root");
    assert_eq!(landing.workspace_path, context.execution_root);
    assert_eq!(landing.record_location, parquet.to_str().unwrap());
    let work = landing.work.unwrap();
    assert_eq!(
        (work.logical.as_str(), work.state.as_str(), work.physical.as_str()),
        ("change", "commit", "workspace")
    );
    let mut rows = connection
        .query(
            "SELECT publication_descriptor_json, landing_result_json FROM job_records WHERE execution_id = ?1",
            (execution.as_str(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), json);
    assert_eq!(row.get::<String>(1).unwrap(), result);
}

#[tokio::test]
async fn landed_record_survives_release_and_repeated_release() {
    use super::super::landing;
    use super::super::publish::PublishedRecord;
    use super::super::record::{CaptureAbsentReason, JobRecord, JobRecordStore, LandingCapture, WorkIdentity};
    use aves::machine::ContentRoot;

    let (temp, _project, context, hook, _) = workspace_fixture().await;
    landing::begin(temp.path(), context.flow_id, context.execution_id)
        .await
        .unwrap();
    landing::decide(temp.path(), context.execution_id, LandingOutcome::Accepted, None)
        .await
        .unwrap();
    let root = load_execution_root(temp.path(), context.execution_id)
        .await
        .unwrap();
    let record = JobRecord {
        execution_id: context.execution_id,
        flow_id: context.flow_id,
        outcome: FlowExecutionStatus::Succeeded,
        agents: Vec::new(),
        agent_identity_available: false,
        node_correlations: Vec::new(),
        scope: root.scope.clone(),
        root,
        work: Some(WorkIdentity {
            logical: "change".into(),
            state: "commit".into(),
            physical: "workspace".into(),
        }),
        capture: LandingCapture::Absent {
            reason: CaptureAbsentReason::NoTicketAssociation,
        },
    };
    landing::freeze_record(temp.path(), context.execution_id, &record)
        .await
        .unwrap();
    let store = JobRecordStore::new(temp.path());
    store.land(&record).await.unwrap();
    store.freeze_landing_result(&record).await.unwrap();
    store.freeze_landing_result(&record).await.unwrap();
    let descriptor = PublishedRecord {
        root: ContentRoot::Raw(blake3::hash(b"ciphertext").into()),
        execution_id: context.execution_id,
        format_version: DESCRIPTOR_FORMAT_VERSION,
        envelopes: Vec::new(),
    };
    landing::freeze_descriptor(temp.path(), context.execution_id, &descriptor)
        .await
        .unwrap();
    assert!(hook.release_inner(context.clone()).await.is_err());
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "UPDATE job_records SET landing_phase = 'done' WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    fs::write(context.execution_root.join("unfinished-cleanup"), b"artifact").unwrap();
    hook.release_inner(context.clone()).await.unwrap();
    assert!(!context.execution_root.exists());
    let mut rows = connection
        .query(
            "SELECT cleanup_id FROM workspace_cleanup WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    let id = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get::<String>(0)
        .unwrap();
    drop(rows);
    let pending = context.execution_root.with_file_name(id);
    assert!(pending.join("unfinished-cleanup").exists());
    fs::remove_file(pending.join("unfinished-cleanup")).unwrap();
    let restarted = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
    restarted.drain_cleanup().await.unwrap();
    assert!(!pending.exists());
    let mut rows = connection
        .query("SELECT 1 FROM workspace_cleanup", ())
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_none());
    drop(rows);
    let state = store
        .read_landing(context.flow_id, context.execution_id)
        .await
        .unwrap();
    let crate::project::ProjectLandingState::Landed { landing } = state else {
        panic!("expected landed")
    };
    assert_eq!(landing.root_id, record.root.root_id);
    assert_eq!(landing.workspace_path, record.root.mount_point);
    assert_eq!(landing.work.unwrap().state, "commit");
    assert!(!Path::new(&landing.record_location).exists());
    hook.release_inner(context.clone()).await.unwrap();
    assert!(matches!(
        store
            .read_landing(context.flow_id, context.execution_id)
            .await
            .unwrap(),
        crate::project::ProjectLandingState::Landed { .. }
    ));
}

#[tokio::test]
async fn success_landing_records_last_checkpoint_without_extra_commit() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    fs::write(context.execution_root.join("src/main.rs"), "landed state\n").unwrap();
    hook.checkpoint(checkpoint_context(&context)).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    let checkpoint_id = rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get::<String>(0)
        .unwrap();

    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();

    let mut worker = LandingWorkerFixture::new(hook, temp.path());
    worker
        .decide(context.execution_id, LandingOutcome::Accepted, true, false)
        .await
        .unwrap();

    let archive = temp
        .path()
        .join("work")
        .join(context.execution_id.to_string());
    let landing = super::super::jj::load_landing(&archive.join("landing.json")).unwrap();
    assert_eq!(landing.commit_id().hex(), checkpoint_id);
    let record = temp.path().join("job_records").join(
        [
            super::super::record::hex_id(&context.execution_id.to_string()).as_str(),
            ".parquet",
        ]
        .concat(),
    );
    let mut batches = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(record).unwrap())
        .unwrap()
        .build()
        .unwrap();
    let batch = batches.next().unwrap().unwrap();
    let state = batch
        .column(batch.schema().index_of("work_state_id").unwrap())
        .as_any()
        .downcast_ref::<arrow::array::StringArray>()
        .unwrap();
    assert_eq!(state.value(0), checkpoint_id);
    assert!(
        gix::open(&project_root)
            .unwrap()
            .find_commit(gix::ObjectId::from_hex(checkpoint_id.as_bytes()).unwrap())
            .is_ok()
    );
}

#[tokio::test]
async fn aborted_landing_tears_down_and_commit_back_rejects() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    fs::write(context.execution_root.join("src/main.rs"), "discard me\n").unwrap();

    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Aborted,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();

    let mut worker = LandingWorkerFixture::new(hook, temp.path());
    worker
        .decide(context.execution_id, LandingOutcome::Discarded, true, false)
        .await
        .unwrap();

    assert!(!context.execution_root.join(".jj").exists());
    assert!(!context.execution_root.exists());
    let archive = temp
        .path()
        .join("work")
        .join(context.execution_id.to_string());
    assert!(!archive.exists());
    let record = temp.path().join("job_records").join(
        [
            super::super::record::hex_id(&context.execution_id.to_string()).as_str(),
            ".parquet",
        ]
        .concat(),
    );
    let mut batches = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(record).unwrap())
        .unwrap()
        .build()
        .unwrap();
    let batch = batches.next().unwrap().unwrap();
    let text = |name: &str| {
        batch
            .column(batch.schema().index_of(name).unwrap())
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap()
    };
    assert_eq!(text("outcome").value(0), "Aborted");
    assert!(text("work_logical_id").is_null(0));
    assert!(text("work_state_id").is_null(0));
    assert!(text("work_physical_id").is_null(0));
    assert!(matches!(
        WorkspaceService::new(temp.path().to_path_buf(), settings())
            .commit_back(&project_root, &[context.execution_id], Some("yach/aborted"))
            .await,
        Err(WorkspaceError::CommitBackNoWork)
    ));
}

#[tokio::test]
async fn landing_keeps_first_evidence_and_rejects_status_mismatch() {
    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    let first = vec![lifecycle(&context)];
    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: first.clone(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();
    hook.landing(FlowAppLandingContext {
        execution: context.clone(),
        status: FlowExecutionStatus::Succeeded,
        correlations: Vec::new(),
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    })
    .await
    .unwrap();
    let mismatch = hook
        .landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Aborted,
            correlations: Vec::new(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await;
    assert!(mismatch.is_err());
    assert_eq!(
        evidence_rows(temp.path(), context.execution_id).await,
        vec![("\"succeeded\"".to_owned(), serde_json::to_string(&first).unwrap())]
    );
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT status_json FROM workspace_finished_evidence WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "\"succeeded\""
    );
}

fn landing_context(
    context: &FlowAppHookContext,
    status: FlowExecutionStatus,
    correlations: Vec<LifecycleCorrelation>,
) -> FlowAppLandingContext {
    FlowAppLandingContext {
        execution: context.clone(),
        status,
        correlations,
        workspace_mappings: Vec::new(),
        imported_workspace_root: None,
    }
}

fn lifecycle(context: &FlowAppHookContext) -> LifecycleCorrelation {
    LifecycleCorrelation {
        node_kind: NodeKind::parse("AgentNode").unwrap(),
        flow_id: context.flow_id,
        flow_node_id: FlowNodeId(Uuid::new_v4()),
        flow_execution_id: context.execution_id,
        node_execution_id: NodeExecutionId(Uuid::new_v4()),
    }
}

#[tokio::test]
async fn correlated_finish_allows_empty_cleanup_replay_then_release() {
    use super::super::landing::{self, FrozenDiscard};
    use super::super::publish::PublishedRecord;
    use super::super::record::hex_id;
    use aves::machine::ContentRoot;

    let (temp, _, context, hook, _) = workspace_fixture().await;
    let correlations = vec![lifecycle(&context)];
    hook.landing(landing_context(
        &context,
        FlowExecutionStatus::Succeeded,
        correlations.clone(),
    ))
    .await
    .unwrap();
    let before = evidence_rows(temp.path(), context.execution_id).await;
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    assert_eq!(evidence_rows(temp.path(), context.execution_id).await, before);
    assert!(
        hook.landing(landing_context(
            &context,
            FlowExecutionStatus::Succeeded,
            vec![lifecycle(&context)]
        ))
        .await
        .is_err()
    );
    assert!(
        hook.landing(landing_context(&context, FlowExecutionStatus::Failed, Vec::new()))
            .await
            .is_err()
    );
    assert_eq!(evidence_rows(temp.path(), context.execution_id).await, before);
    landing::decide(
        temp.path(),
        context.execution_id,
        LandingOutcome::Discarded,
        Some(FrozenDiscard {
            discarded_at: 1,
            deadline: i64::MAX,
        }),
    )
    .await
    .unwrap();
    let directory = temp.path().join("job_records");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join([hex_id(&context.execution_id.to_string()).as_str(), ".parquet"].concat());
    fs::write(&path, b"local record").unwrap();
    let descriptor = PublishedRecord {
        root: ContentRoot::Raw(blake3::hash(b"ciphertext").into()),
        execution_id: context.execution_id,
        format_version: DESCRIPTOR_FORMAT_VERSION,
        envelopes: Vec::new(),
    };
    let result = crate::project::types::ProjectLanding {
        flow_id: context.flow_id,
        execution_id: context.execution_id,
        record_location: path.to_str().unwrap().to_owned(),
        root_id: "root".into(),
        workspace_path: context.execution_root.clone(),
        work: None,
    };
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute("UPDATE job_records SET record_location = ?2, landing_marker = 1, landing_phase = 'done', publication_descriptor_json = ?3, landing_result_json = ?4 WHERE execution_id = ?1",
            (context.execution_id.to_string(), path.to_str().unwrap(), serde_json::to_string(&descriptor).unwrap(), serde_json::to_string(&result).unwrap())).await.unwrap();
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    hook.release_artifacts(context.clone()).await.unwrap();
    hook.release_artifacts(context.clone()).await.unwrap();
    assert!(!context.execution_root.exists());
    assert_eq!(evidence_rows(temp.path(), context.execution_id).await, before);
    assert!(matches!(
        super::super::record::JobRecordStore::new(temp.path())
            .read_landing(context.flow_id, context.execution_id)
            .await
            .unwrap(),
        crate::project::ProjectLandingState::Landed { .. }
    ));
}

/// Replaces the saved intent with one that carries an execution owner, keeping the fixture's source.
async fn own_execution(
    config: &Path,
    context: &FlowAppHookContext,
    project_root: &Path,
    owner: WorkspaceOwner,
    cancel_mode: WorkspaceCancelMode,
) {
    WorkspaceIntent::save(
        config,
        WorkspaceIntent {
            flow_id: context.flow_id,
            project_id: None,
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(project_root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode,
            owner: Some(owner),
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
}

async fn evidence_rows(config: &Path, execution_id: FlowExecutionId) -> Vec<(String, String)> {
    let database = open_local_db(config).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT status_json, correlations_json FROM workspace_finished_evidence WHERE execution_id = ?1",
            (execution_id.to_string(),),
        )
        .await
        .unwrap();
    let mut found = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        found.push((row.get::<String>(0).unwrap(), row.get::<String>(1).unwrap()));
    }
    found
}

fn files_with_extension(directory: &Path, extension: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_with_extension(&path, extension, found);
        } else if path.extension().and_then(|value| value.to_str()) == Some(extension) {
            found.push(path);
        }
    }
}

#[tokio::test]
async fn first_terminal_evidence_wins_over_later_live_finish() {
    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    let first = vec![lifecycle(&context)];
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, first.clone()))
        .await
        .unwrap();
    hook.landing(landing_context(
        &context,
        FlowExecutionStatus::Aborted,
        vec![lifecycle(&context)],
    ))
    .await
    .unwrap_err();
    assert_eq!(
        evidence_rows(temp.path(), context.execution_id).await,
        vec![("\"succeeded\"".to_owned(), serde_json::to_string(&first).unwrap())]
    );
}

#[tokio::test]
async fn repeated_landing_preserves_recorded_correlations() {
    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    let recorded = vec![lifecycle(&context), lifecycle(&context)];
    hook.landing(landing_context(
        &context,
        FlowExecutionStatus::Succeeded,
        recorded.clone(),
    ))
    .await
    .unwrap();
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    assert_eq!(
        evidence_rows(temp.path(), context.execution_id).await,
        vec![("\"succeeded\"".to_owned(), serde_json::to_string(&recorded).unwrap())]
    );
}

#[tokio::test]
async fn first_landing_with_empty_correlations_records_evidence() {
    let (temp, _project_root, context, hook, _) = workspace_fixture().await;
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    assert_eq!(
        evidence_rows(temp.path(), context.execution_id).await,
        vec![("\"succeeded\"".to_owned(), "[]".to_owned())]
    );
}

#[tokio::test]
async fn removed_intent_makes_abort_landing_return_without_handoff() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    own_execution(
        temp.path(),
        &context,
        &project_root,
        WorkspaceOwner {
            kind: WorkspaceOwnerKind::Publication,
            reference: "publication".into(),
        },
        WorkspaceCancelMode::Discard,
    )
    .await;
    let (handoff, mut requests) = tokio::sync::mpsc::unbounded_channel();
    hook.set_landing_handoff(handoff);
    let database = open_local_db(temp.path()).await.unwrap();
    let db = connect_database(&database).await.unwrap();
    db.execute(
        "DELETE FROM workspace_intents WHERE flow_id = ?1",
        (context.flow_id.to_string(),),
    )
    .await
    .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        hook.landing(landing_context(&context, FlowExecutionStatus::Aborted, Vec::new())),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn retired_flow_cleanup_removes_managed_root_and_is_idempotent() {
    let (temp, project_root, context, _hook, _) = workspace_fixture().await;
    assert!(context.execution_root.exists());
    super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
        .await
        .unwrap();
    assert!(!context.execution_root.exists());
    assert!(project_root.exists());
    assert!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_none()
    );
    super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
        .await
        .unwrap();
}

#[tokio::test]
async fn retired_flow_resumes_renamed_checkout_even_without_root_record() {
    for remove_root in [false, true] {
        let (temp, project_root, context, _hook, _) = workspace_fixture().await;
        let root = load_execution_root(temp.path(), context.execution_id)
            .await
            .unwrap();
        let cleanup_id = Uuid::new_v4().to_string();
        let sibling = context.execution_root.with_file_name(&cleanup_id);
        let database = open_local_db(temp.path()).await.unwrap();
        let db = connect_database(&database).await.unwrap();
        db.execute(
            "INSERT INTO workspace_cleanup (execution_id, cleanup_id, record_json) VALUES (?1, ?2, ?3)",
            (
                context.execution_id.to_string(),
                cleanup_id,
                serde_json::to_string(&root).unwrap(),
            ),
        )
        .await
        .unwrap();
        fs::rename(&context.execution_root, &sibling).unwrap();
        if remove_root {
            db.execute(
                "DELETE FROM workspace_roots WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        }
        super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
            .await
            .unwrap();
        assert!(!sibling.exists());
        assert!(project_root.exists());
        let mut rows = db
            .query(
                "SELECT 1 FROM workspace_cleanup WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        assert!(rows.next().await.unwrap().is_none());
    }
}

#[tokio::test]
async fn retired_flow_cleanup_refuses_unproven_parent() {
    let (temp, project_root, context, _hook, _) = workspace_fixture().await;
    let mut root = load_execution_root(temp.path(), context.execution_id)
        .await
        .unwrap();
    root.managed_parent = None;
    let database = open_local_db(temp.path()).await.unwrap();
    let db = connect_database(&database).await.unwrap();
    db.execute(
        "UPDATE workspace_roots SET record_json = ?1 WHERE execution_id = ?2",
        (serde_json::to_string(&root).unwrap(), context.execution_id.to_string()),
    )
    .await
    .unwrap();
    let error = super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
        .await
        .unwrap_err();
    assert!(!error.database_failed);
    assert!(context.execution_root.exists());
    assert!(project_root.exists());
    assert!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn retired_flow_cleans_safe_artifacts_after_unsafe_artifact() {
    let (temp, project_root, unsafe_context, hook, _) = workspace_fixture().await;
    let mut safe_context = unsafe_context.clone();
    safe_context.execution_id = FlowExecutionId(Uuid::new_v4());
    safe_context.execution_root = unsafe_context
        .execution_root
        .with_file_name(safe_context.execution_id.to_string());
    fs::create_dir_all(&safe_context.execution_root).unwrap();
    hook.takeoff(takeoff_context(&safe_context)).await.unwrap();

    let mut root = load_execution_root(temp.path(), unsafe_context.execution_id)
        .await
        .unwrap();
    root.managed_parent = None;
    let database = open_local_db(temp.path()).await.unwrap();
    let db = connect_database(&database).await.unwrap();
    db.execute(
        "UPDATE workspace_roots SET record_json = ?1 WHERE execution_id = ?2",
        (
            serde_json::to_string(&root).unwrap(),
            unsafe_context.execution_id.to_string(),
        ),
    )
    .await
    .unwrap();

    assert!(
        super::super::hook_release::cleanup_my_day_workspaces(temp.path(), unsafe_context.flow_id)
            .await
            .is_err()
    );
    assert!(unsafe_context.execution_root.exists());
    assert!(!safe_context.execution_root.exists());
    assert!(project_root.exists());
    let roots = RootStore::new(temp.path());
    assert!(
        roots
            .load_execution(unsafe_context.flow_id, unsafe_context.execution_id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        roots
            .load_execution(safe_context.flow_id, safe_context.execution_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn retired_flow_retries_after_root_clear_fails() {
    let (temp, _project, context, _hook, _) = workspace_fixture().await;
    let database = open_local_db(temp.path()).await.unwrap();
    let db = connect_database(&database).await.unwrap();
    db.execute(
        "CREATE TRIGGER reject_root_delete BEFORE DELETE ON workspace_roots BEGIN SELECT RAISE(ABORT, 'fixture'); END",
        (),
    )
    .await
    .unwrap();
    let error = super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
        .await
        .unwrap_err();
    assert!(error.database_failed);
    assert!(!context.execution_root.exists());
    assert!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_some()
    );
    db.execute("DROP TRIGGER reject_root_delete", ())
        .await
        .unwrap();
    super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
        .await
        .unwrap();
    assert!(
        RootStore::new(temp.path())
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn retired_flow_cleans_landed_root_without_removing_job_record() {
    let (temp, _project, context, _hook, _) = workspace_fixture().await;
    let database = open_local_db(temp.path()).await.unwrap();
    let db = connect_database(&database).await.unwrap();
    db.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase) VALUES (?1, ?2, 'saved-record', 1, 'done')", (context.execution_id.to_string(), context.flow_id.to_string())).await.unwrap();
    super::super::hook_release::cleanup_my_day_workspaces(temp.path(), context.flow_id)
        .await
        .unwrap();
    assert!(!context.execution_root.exists());
    let mut rows = db
        .query(
            "SELECT record_location FROM job_records WHERE execution_id = ?1",
            (context.execution_id.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "saved-record"
    );
}

#[tokio::test]
async fn mismatched_status_fails_closed_and_keeps_first_evidence() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
        .await
        .unwrap();
    own_execution(
        temp.path(),
        &context,
        &project_root,
        WorkspaceOwner {
            kind: WorkspaceOwnerKind::Publication,
            reference: "publish-1".into(),
        },
        WorkspaceCancelMode::Discard,
    )
    .await;
    let (handoff, mut requests) = tokio::sync::mpsc::unbounded_channel();
    hook.set_landing_handoff(handoff);
    let error = hook
        .landing(landing_context(&context, FlowExecutionStatus::Aborted, Vec::new()))
        .await
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<WorkspaceError>(),
        Some(WorkspaceError::FinishedEvidenceMismatch)
    ));
    assert!(requests.try_recv().is_err());
    assert_eq!(
        evidence_rows(temp.path(), context.execution_id).await,
        vec![("\"succeeded\"".to_owned(), "[]".to_owned())]
    );
}

#[tokio::test]
async fn finished_defers_archive_discard_refs_and_parquet_until_gate_decision() {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    own_execution(
        temp.path(),
        &context,
        &project_root,
        WorkspaceOwner {
            kind: WorkspaceOwnerKind::TicketStage,
            reference: "stage-1".into(),
        },
        WorkspaceCancelMode::Archive,
    )
    .await;
    let head_before = git_head(&project_root);
    let (broadcasts, mut receiver) = tokio::sync::mpsc::channel(2);
    hook.set_project_broadcasts(broadcasts);
    let (handoff, mut requests) = tokio::sync::mpsc::unbounded_channel();
    hook.set_landing_handoff(handoff);
    hook.landing(landing_context(
        &context,
        FlowExecutionStatus::Aborted,
        vec![lifecycle(&context)],
    ))
    .await
    .unwrap();
    assert!(requests.try_recv().is_err());
    assert!(receiver.try_recv().is_err());
    assert_eq!(git_head(&project_root), head_before);
    assert!(context.execution_root.exists());
    assert!(!temp.path().join("work").exists());
    assert!(!temp.path().join("job_records").exists());
    let mut parquet = Vec::new();
    files_with_extension(temp.path(), "parquet", &mut parquet);
    assert!(parquet.is_empty());
    assert_eq!(evidence_rows(temp.path(), context.execution_id).await.len(), 1);
}

/// Runs one publication execution and returns whether Project received an accepted decision.
/// The observer checks that no archive exists at the moment the decision request arrives.
async fn publication_decision(status: FlowExecutionStatus) -> bool {
    let (temp, project_root, context, hook, _) = workspace_fixture().await;
    own_execution(
        temp.path(),
        &context,
        &project_root,
        WorkspaceOwner {
            kind: WorkspaceOwnerKind::Publication,
            reference: "publish-1".into(),
        },
        WorkspaceCancelMode::Archive,
    )
    .await;
    let (handoff, mut requests) = tokio::sync::mpsc::unbounded_channel();
    hook.set_landing_handoff(handoff);
    let archive = temp
        .path()
        .join("work")
        .join(context.execution_id.to_string());
    let observer = tokio::spawn(async move {
        let landing_worker::LandingWork::Landing(request) = requests.recv().await.expect("landing request") else {
            panic!("expected landing request");
        };
        assert!(!archive.exists());
        let accepted = matches!(request.decision, LandingOutcome::Accepted);
        let _ = request.reply.send(Ok(()));
        accepted
    });
    hook.landing(landing_context(&context, status, vec![lifecycle(&context)]))
        .await
        .unwrap();
    observer.await.unwrap()
}

#[tokio::test]
async fn succeeded_publication_is_accepted_only_at_handoff() {
    assert!(publication_decision(FlowExecutionStatus::Succeeded).await);
}

#[tokio::test]
async fn aborted_publication_is_discarded_at_handoff() {
    assert!(!publication_decision(FlowExecutionStatus::Aborted).await);
}
