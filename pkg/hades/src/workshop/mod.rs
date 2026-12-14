mod actor;
// --- bill evidence (subtask 14) ---
mod bill_evidence;
mod bill_verify;
// --- project patch (subtask 13) ---
mod project_patch;
// --- acceptance (subtask 07) ---
mod accept;
// --- links (subtask 07) ---
mod apply;
mod apply_builds;
mod apply_stages;
mod apply_tasks;
mod builds;
mod links;
// --- context delivery (subtask 11) ---
mod apply_terrain;
mod drafts;
pub use drafts::JUST_DO_IT_SET;
// --- submissions (subtask 04) ---
mod direct_briefs;
mod domain;
mod forwarder;
mod handle;
mod messages;
mod permission_sets;
mod permission_store;
mod policy_port;
mod readiness;
mod records;
mod researchers;
mod submissions;
mod trials;
mod types;
// --- context trial (subtask 06) ---
mod observer;
mod trials_terrain;

pub use apply_builds::BuildValidationError;
pub(crate) use apply_builds::validate_build;
pub(crate) use domain::wake as wake_direct_briefs;
pub use domain::{WorkshopDomain, WorkshopSudoService};
pub use messages::DismissSuggestionInput;
pub use messages::WorkshopBroadcast;
pub use messages::{
    ApplyWorkshopPermissionVersionInput, AttachWorkshopPermissionSetInput, CreateWorkshopPermissionSetInput,
    DetachWorkshopPermissionSetInput, ListWorkshopPermissionSetsInput, ResolveWorkshopPermissionTargetInput,
    SaveWorkshopPermissionSetVersionInput, dispatch_create_workshop_permission_set,
    dispatch_list_workshop_permission_sets, dispatch_resolve_workshop_permission_target,
    dispatch_save_workshop_permission_set_version,
};
pub use messages::{
    ArchiveStageSetInput, MoveStageSetToDraftsInput, RestoreStageSetInput, dispatch_archive_stage_set,
    dispatch_move_stage_set_to_drafts, dispatch_restore_stage_set,
};
pub use messages::{CopyWorkInput, LinkWorkInput, ListWorkshopLinksInput, dispatch_list_workshop_links};
pub use messages::{
    DeleteBuildInput, ListProjectBuildsInput, SaveBuildInput, dispatch_delete_build, dispatch_list_project_builds,
    dispatch_save_build,
};
pub use messages::{
    DeleteWorkshopPermissionSetInput, RenameWorkshopPermissionSetInput, dispatch_delete_workshop_permission_set,
    dispatch_rename_workshop_permission_set,
};
pub use messages::{DirectBriefStoredOutput, StoreDirectBriefInput};
pub use messages::{
    DismissStageDraftInput, ListStageDraftsInput, SaveStageSetInput, dispatch_list_stage_drafts,
    dispatch_save_stage_set,
};
pub use messages::{
    GetJustDoItSetInput, SetJustDoItProviderInput, dispatch_get_just_do_it_set, dispatch_set_just_do_it_provider,
};
pub use messages::{ListLinkedStageDefinitionsInput, dispatch_list_linked_stage_definitions};
pub use messages::{
    ListWorkshopFinishedWorkInput, ListWorkshopResearchersInput, ListWorkshopSuggestionsInput, ListWorkshopTrialsInput,
    ListWorkshopWorkInput, dispatch_list_workshop_finished_work, dispatch_list_workshop_researchers,
    dispatch_list_workshop_suggestions, dispatch_list_workshop_trials, dispatch_list_workshop_work,
};
pub use messages::{OpenResearcherSessionInput, dispatch_open_researcher_session};
pub use messages::{PermissionAssignmentsReorderedOutput, ReorderWorkshopPermissionAssignmentsInput};
pub use messages::{
    PermissionSetAttachedOutput, PermissionSetCreatedOutput, PermissionSetDetachedOutput, PermissionSetsListedOutput,
    PermissionTargetResolvedOutput, PermissionVersionAppliedOutput, PermissionVersionSavedOutput,
};
pub use messages::{ProjectBuildsListedOutput, workshop_operation_descriptors_with_root_error};
pub use permission_sets::PermissionProjectResolution;
pub use permission_store::{PermissionAssignment, PermissionDefinition, PermissionTarget, PermissionVersion};
// --- context delivery (subtask 11) ---
pub use messages::{AcceptWorkshopTrialInput, RunTrialInput, SwitchWorkInput, UnlinkWorkInput};
pub use messages::{CheckWorkshopReadinessInput, dispatch_check_workshop_readiness};
pub use messages::{ProposeWorkshopTrialInput, dispatch_propose_workshop_trial};
// --- project patch (subtask 13) ---
pub use messages::{
    ApproveProjectPatchInput, DismissProjectPatchInput, ListWorkshopProjectPatchesInput,
    dispatch_list_workshop_project_patches,
};
pub use trials::trial_supports_acceptance;
pub(crate) use types::StageNodeKinds;
pub(crate) use types::build_placeholders;
pub use types::build_questions;
pub use types::{
    AppliedTarget, ApplyFailureReason, BuildPayload, BuildStep, ComparisonOutcome, LinkMode, LinkRow, LinkedStageSet,
    MissingInput, ProjectBuild, ProjectPatch, ProjectPatchRow, ProjectPatchStatus, PublicationStep,
    ROOM_PAYLOAD_VERSION, ReadinessCheck, ReadinessReport, RoomPayload, SetPayload, StageDraftRow, StagePayload,
    StageStep, SuggestionKind, SuggestionRow, SuggestionState, TerrainScope, TrialRow, TrialSource, TrialStatus,
    WorkItemRow, WorkItemState, WorkshopColleague, WorkshopError,
};

#[cfg(feature = "qa")]
use crate::gate::GatePolicySelection;
#[cfg(feature = "qa")]
use crate::tasks::StageTaskSetup;
#[cfg(feature = "qa")]
use crate::ticket::{StageWorkspace, qa_single_node};
#[cfg(feature = "qa")]
use crate::utils::database::open_local_db;
#[cfg(feature = "qa")]
use aves::flow::{FlowDefinition, FlowId, GraphNode, RuntimeConstraints};
#[cfg(feature = "qa")]
use aves::utils::database::connect_database;
#[cfg(feature = "qa")]
use chrono::Utc;
#[cfg(feature = "qa")]
use std::path::Path;
#[cfg(feature = "qa")]
use types::{Attribution, WorkshopRoom};
#[cfg(feature = "qa")]
use uuid::Uuid;

#[cfg(feature = "qa")]
const QA_INSERT_TRIAL: &str = include_str!("queries/insert_proposed_trial.sql");
#[cfg(feature = "qa")]
const QA_CLAIM_TRIAL: &str = include_str!("queries/claim_trial.sql");
#[cfg(feature = "qa")]
const QA_FINISH_TRIAL: &str = include_str!("queries/finish_trial_comparison.sql");
#[cfg(feature = "qa")]
const QA_INSERT_ITEM: &str = include_str!("queries/accept_insert_item.sql");
#[cfg(feature = "qa")]
const QA_INSERT_REVISION: &str = include_str!("queries/accept_insert_revision.sql");
#[cfg(feature = "qa")]
const QA_INSERT_DRAFT: &str = include_str!("queries/insert_stage_draft.sql");

/// Seeds representative Workshop records for a QA profile, without replacing existing work.
#[cfg(feature = "qa")]
pub async fn write_qa_workshop(config_dir: &Path) -> Result<(), WorkshopError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    // The built-in Just do it set exists as soon as a harness is chosen; it is not seeded work.
    let mut rows = transaction
        .query(
            "SELECT 1 FROM workshop_work_items WHERE id <> ?1 LIMIT 1",
            (JUST_DO_IT_SET.to_string(),),
        )
        .await?;
    if rows.next().await?.is_some() {
        return Ok(());
    }
    drop(rows);
    let now = Utc::now().timestamp();
    let accepted_trial = Uuid::new_v4().to_string();
    let attribution = serde_json::to_string(&Attribution {
        session_id: None,
        provider: Some("opencode".to_owned()),
        agent: Some(WorkshopRoom::Stages.researcher().agent_id().to_owned()),
    })?;
    let first = StagePayload {
        payload_version: ROOM_PAYLOAD_VERSION,
        name: "Two planning sessions".to_owned(),
        stages: vec![
            qa_stage(
                "Explore, plan and architect",
                &[
                    ("YachInteractiveSession", "Plan session"),
                    ("YachInteractiveSession", "Review session"),
                ],
            )?,
            qa_stage(
                "Engineer and verify",
                &[("AgentNode", "Engineer"), ("ShellNode", "Run checks")],
            )?,
            qa_stage("Document", &[("AgentNode", "Write docs")])?,
        ],
        publication: None,
    };
    let second = StagePayload {
        payload_version: ROOM_PAYLOAD_VERSION,
        name: "One planning session".to_owned(),
        stages: vec![
            qa_stage("Plan", &[("YachInteractiveSession", "Plan session")])?,
            qa_stage("Build", &[("AgentNode", "Engineer")])?,
        ],
        publication: None,
    };
    for (id, payload) in [(accepted_trial.clone(), &first), (Uuid::new_v4().to_string(), &second)] {
        let payload_json = serde_json::to_string(&RoomPayload::Stages(payload.clone()))?;
        transaction
            .execute(
                QA_INSERT_TRIAL,
                (
                    id.as_str(),
                    payload_json,
                    i64::from(ROOM_PAYLOAD_VERSION),
                    None::<String>,
                    None::<String>,
                    attribution.as_str(),
                    now,
                ),
            )
            .await?;
    }
    transaction
        .execute(QA_CLAIM_TRIAL, (accepted_trial.as_str(), None::<String>))
        .await?;
    transaction
        .execute(QA_FINISH_TRIAL, (accepted_trial.as_str(),))
        .await?;
    for (payload, trial) in [(&first, Some(accepted_trial.as_str())), (&second, None)] {
        let item = Uuid::new_v4().to_string();
        let json = serde_json::to_string(&RoomPayload::Stages(payload.clone()))?;
        transaction
            .execute(QA_INSERT_ITEM, (item.as_str(), WorkshopRoom::Stages.as_str(), now))
            .await?;
        transaction
            .execute(
                QA_INSERT_REVISION,
                (
                    Uuid::new_v4().to_string(),
                    item.as_str(),
                    1_i64,
                    json,
                    i64::from(ROOM_PAYLOAD_VERSION),
                    trial,
                    now,
                ),
            )
            .await?;
    }
    let draft = StagePayload {
        payload_version: ROOM_PAYLOAD_VERSION,
        name: "Release flow".to_owned(),
        stages: vec![
            qa_stage("Prepare release", &[("AgentNode", "Prepare release")])?,
            qa_stage("Release", &[("ShellNode", "Release")])?,
        ],
        publication: None,
    };
    transaction
        .execute(
            QA_INSERT_DRAFT,
            (
                Uuid::new_v4().to_string(),
                "Add a release stage",
                serde_json::to_string(&vec![draft])?,
                1_i64,
                None::<String>,
                attribution,
                now,
            ),
        )
        .await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(feature = "qa")]
fn qa_stage(name: &str, nodes: &[(&str, &str)]) -> Result<StageStep, WorkshopError> {
    let mut leaves = Vec::new();
    let mut definition: Option<FlowDefinition> = None;
    for (kind, label) in nodes {
        let mut flow = qa_single_node(
            FlowId(Uuid::new_v4()),
            kind,
            serde_json::to_value(std::collections::BTreeMap::<String, String>::new())?,
            RuntimeConstraints::default(),
            *kind == "YachInteractiveSession",
        );
        if let GraphNode::Leaf { node } = &mut flow.graph.root {
            node.label = (*label).to_owned();
        }
        leaves.push(flow.graph.root.clone());
        definition = Some(flow);
    }
    let mut child = definition.ok_or(WorkshopError::InvalidInput)?;
    child.name = name.to_owned();
    if leaves.len() > 1 {
        child.graph.root = GraphNode::Sequence { children: leaves };
    }
    Ok(StageStep {
        name: Some(name.to_owned()),
        child,
        gate: GatePolicySelection::UserOpen,
        task: StageTaskSetup::Unconfigured,
        workspace: StageWorkspace::Agent,
        workbook: None,
        global_workbooks: Vec::new(),
        review_schema_id: None,
        merge_back: None,
        commit_preparation: None,
    })
}
