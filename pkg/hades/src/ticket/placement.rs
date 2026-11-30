//! Stage placement: which paired machine an unstarted stage runs on.
//!
//! An absent placement means the ticket's local default. Explicit placement is written
//! only before its stage starts, and the local machine is always stored as absent.

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;

use super::actor::Actor;
use super::messages::{GetTicketInput, dispatch_get_ticket};
use super::types::{EntryStatus, ProjectId, SequenceDefinition, TicketError, TicketId, TicketState};
use crate::project::{GetProjectInput, dispatch_get_project};
use crate::utils::database::open_local_db;

const GET_STAGE_PLACEMENT: &str = include_str!("queries/get_stage_placement.sql");
const SET_STAGE_PLACEMENT: &str = include_str!("queries/set_stage_placement.sql");

impl Actor {
    /// Select a stage's takeoff branch.
    pub(super) async fn set_takeoff_override(
        &self,
        ticket_id: TicketId,
        stage_number: u32,
        branch: String,
    ) -> Result<(), TicketError> {
        let ticket = self.get_ticket(&ticket_id).await?;
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
            .ok_or(TicketError::StageNumberInvalid)?;
        if ticket.state != TicketState::Active
            || entry.status != EntryStatus::Upcoming
            || entry.definition.user_workspace()
        {
            return Err(TicketError::StageFrozen);
        }
        let project = dispatch_get_project(
            &self.bus_context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        let root = project
            .local_root()
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .to_path_buf();
        let commit = local_branch_commit(root, branch.clone()).await?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(turso::transaction::TransactionBehavior::Immediate)
            .await?;
        let mut rows = tx
            .query(GET_STAGE_PLACEMENT, (ticket_id.0.as_str(), i64::from(stage_number)))
            .await?;
        let row = rows.next().await?.ok_or(TicketError::StageFrozen)?;
        let machine: Option<String> = row.get(0)?;
        let base: Option<String> = row.get(1)?;
        drop(rows);
        let definition = serde_json::to_string(&entry.definition)?;
        if tx
            .execute(
                SET_STAGE_PLACEMENT,
                (
                    machine.as_deref(),
                    base.as_deref(),
                    ticket_id.0.as_str(),
                    i64::from(stage_number),
                    definition.as_str(),
                    0_i64,
                    None::<&str>,
                ),
            )
            .await?
            != 1
        {
            return Err(TicketError::StageFrozen);
        }
        tx.execute(
            super::queries::TAKEOFF_RECORD_UPSERT,
            (
                ticket_id.0.as_str(),
                i64::from(stage_number),
                Some(branch.as_str()),
                Some(commit.as_str()),
                1_i64,
            ),
        )
        .await?;
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(super::messages::TicketBroadcast::TicketChanged { ticket_id })
            .await;
        Ok(())
    }
}

/// Read a local branch tip without confusing repository failures with a missing ref.
pub(super) async fn local_branch_commit(root: std::path::PathBuf, branch: String) -> Result<String, TicketError> {
    let name = gix::refs::FullName::try_from(["refs/heads/", branch.as_str()].concat())
        .map_err(|_| TicketError::TakeoffBranchMissing)?;
    tokio::task::spawn_blocking(move || {
        if !crate::project::workspace::supported_root(&root) {
            return Err(crate::project::workspace::WorkspaceError::CommitBackProjectInvalid);
        }
        let repo = gix::open::Options::isolated()
            .open(root)
            .map_err(|error| crate::project::workspace::WorkspaceError::Jj(Box::new(error)))?
            .to_thread_local();
        let reference = repo
            .try_find_reference(name.as_ref())
            .map_err(|error| crate::project::workspace::WorkspaceError::Jj(Box::new(error)))?;
        Ok(reference.and_then(|reference| reference.try_id().map(|id| id.to_string())))
    })
    .await
    .map_err(|error| {
        TicketError::ProjectValidation(Box::new(
            crate::project::workspace::WorkspaceError::JobRecordWorker(error).into(),
        ))
    })?
    .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?
    .ok_or(TicketError::TakeoffBranchMissing)
}

/// One validated request to place an unstarted stage.
pub(super) struct PlacementInput {
    pub(super) ticket_id: TicketId,
    pub(super) stage_number: u32,
    /// `None` restores the local default; the local machine is also normalized to `None`.
    pub(super) machine: Option<MachineIssuerId>,
    pub(super) expected_machine: Option<MachineIssuerId>,
}

/// Validates an explicit placement and durably writes it. Refuses any launch in flight
/// and any stage that is not an unstarted stage of an active ticket, before any write.
pub(super) async fn set(
    config_dir: &Path,
    context: &BusRpcContext,
    launch_busy: bool,
    input: PlacementInput,
) -> Result<(), TicketError> {
    if launch_busy {
        return Err(TicketError::LaunchBusy);
    }
    let ticket = dispatch_get_ticket(
        context,
        GetTicketInput {
            ticket_id: input.ticket_id.clone(),
        },
    )
    .await?
    .ticket;
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == input.stage_number)
        .ok_or(TicketError::StageNumberInvalid)?;
    if ticket.state != TicketState::Active || entry.status != EntryStatus::Upcoming {
        return Err(TicketError::StageFrozen);
    }
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| TicketError::PlacementMachineUnavailable)?
        .status;
    let target = match input.machine {
        None => None,
        Some(machine) if machine == status.transport_identity => None,
        Some(machine) => {
            let key = machine.to_string();
            if !status.peers.admitted_remote_machines.contains(&key) {
                return Err(TicketError::PlacementMachineUnknown);
            }
            Some(machine)
        }
    };
    validate_workspace(&entry.definition, target.is_some())?;
    let known_base = match &target {
        None => None,
        Some(_) => Some(committed_base(context, &ticket.project_id).await?),
    };
    write_placement(
        config_dir,
        &input.ticket_id,
        input.stage_number,
        target.map(|machine| machine.to_string()),
        known_base,
        &serde_json::to_string(&entry.definition)?,
        input.expected_machine.map(|machine| machine.to_string()),
    )
    .await
}

/// User-workspace stages must remain on the machine that owns the project folder.
fn validate_workspace(definition: &SequenceDefinition, remote: bool) -> Result<(), TicketError> {
    if remote && definition.user_workspace() {
        return Err(TicketError::UserWorkspaceLocalOnly);
    }
    Ok(())
}

/// The project's committed HEAD object, read through gix and never the working checkout.
pub(super) async fn committed_base(context: &BusRpcContext, project_id: &ProjectId) -> Result<String, TicketError> {
    let root = dispatch_get_project(
        context,
        GetProjectInput {
            project_id: project_id.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .project;
    let root = root
        .local_root()
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .to_path_buf();
    tokio::task::spawn_blocking(move || -> Option<String> {
        let repository = gix::open(&root).ok()?;
        Some(repository.head_id().ok()?.to_string())
    })
    .await
    .ok()
    .flatten()
    .ok_or(TicketError::KnownBaseUnavailable)
}

/// Durably writes a stage's placement. The SQL refuses any stage with a claimed launch,
/// so a placement can never change once a stage has started.
async fn write_placement(
    config_dir: &Path,
    ticket_id: &TicketId,
    stage_number: u32,
    machine: Option<String>,
    known_base_commit: Option<String>,
    definition: &str,
    expected_machine: Option<String>,
) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let changed = connection
        .execute(
            SET_STAGE_PLACEMENT,
            (
                machine.as_deref(),
                known_base_commit.as_deref(),
                ticket_id.0.as_str(),
                i64::from(stage_number),
                definition,
                i64::from(expected_machine.is_some()),
                expected_machine.as_deref(),
            ),
        )
        .await?;
    if changed != 1 {
        return Err(TicketError::StageFrozen);
    }
    Ok(())
}

/// Refresh the base for the current remote placement without changing its machine.
pub(super) async fn refresh(
    config_dir: &Path,
    context: &BusRpcContext,
    launch_busy: bool,
    ticket_id: TicketId,
    stage_number: u32,
) -> Result<(), TicketError> {
    if launch_busy {
        return Err(TicketError::LaunchBusy);
    }
    let (machine, _) = read_placement(config_dir, &ticket_id, stage_number).await?;
    let machine = machine.ok_or(TicketError::KnownBaseUnavailable)?;
    set(
        config_dir,
        context,
        launch_busy,
        PlacementInput {
            ticket_id,
            stage_number,
            machine: Some(machine.clone()),
            expected_machine: Some(machine),
        },
    )
    .await
}

/// Read the durable placement for the existing stage detail; malformed identities fail closed.
pub(super) async fn read_placement(
    config_dir: &Path,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<(Option<MachineIssuerId>, Option<String>), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_STAGE_PLACEMENT, (ticket_id.0.as_str(), i64::from(stage_number)))
        .await?;
    let row = rows.next().await?.ok_or(TicketError::StageFrozen)?;
    let machine = row
        .get::<Option<String>>(0)?
        .map(|value| serde_json::from_value(serde_json::Value::String(value)))
        .transpose()?;
    Ok((machine, row.get(1)?))
}

#[cfg(test)]
mod tests {
    use aves::auth::MachineIssuerId;
    use aves::utils::database::connect_database;
    use serde::Serialize;
    use tempfile::tempdir;
    use uuid::Uuid;

    use super::{read_placement, validate_workspace, write_placement};
    use crate::gate::GatePolicySelection;
    use crate::tasks::StageTaskSetup;
    use crate::ticket::capabilities::CapabilitySubject;
    use crate::ticket::settle::record_cancel_request;
    use crate::ticket::types::{
        ChildSource, InteractiveConfig, SequenceDefinition, StageDefinition, StageWorkspace, TicketError, TicketId,
    };
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    const CLAIM: &str = include_str!("queries/claim_stage_launch.sql");

    #[tokio::test]
    async fn instruction_bearing_interactive_stage_accepts_remote_placement() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut definition = SequenceDefinition::Stage {
            stage: Box::new(StageDefinition {
                name: None,
                child: ChildSource::Interactive {
                    config: InteractiveConfig {
                        provider: "provider".into(),
                        subject: None,
                        tooling: Default::default(),
                        response_id: None,
                    },
                },
                gate: GatePolicySelection::UserOpen,
                task: StageTaskSetup::Unconfigured,
                permission_set_ids: Vec::new(),
                workspace: StageWorkspace::Agent,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                merge_back: None,
                commit_preparation: None,
            }),
        };
        let json = serde_json::to_string(&definition).unwrap();
        connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path, work_instruction) VALUES ('interactive', 'p', 't', '\"active\"', 1, '', 'do the work')", ()).await.unwrap();
        connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('interactive', 1, ?1, '\"upcoming\"')", (json.as_str(),)).await.unwrap();
        validate_workspace(&definition, true).unwrap();
        let machine = MachineIssuerId::from(iroh::SecretKey::generate().public());
        let ticket = TicketId("interactive".into());
        write_placement(
            directory.path(),
            &ticket,
            1,
            Some(machine.to_string()),
            Some("base".into()),
            &json,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            read_placement(directory.path(), &ticket, 1).await.unwrap(),
            (Some(machine), Some("base".into()))
        );
        if let SequenceDefinition::Stage { stage } = &mut definition {
            stage.workspace = StageWorkspace::User;
        }
        assert!(matches!(
            validate_workspace(&definition, true),
            Err(TicketError::UserWorkspaceLocalOnly)
        ));
    }

    #[test]
    fn interactive_config_preserves_legacy_json_without_response() {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct LegacyConfig {
            provider: String,
            subject: Option<CapabilitySubject>,
            tooling: corv::SessionLaunchConfig,
        }

        let legacy = LegacyConfig {
            provider: "provider".into(),
            subject: None,
            tooling: Default::default(),
        };
        let json = serde_json::to_string(&legacy).unwrap();
        let mut config: InteractiveConfig = serde_json::from_str(&json).unwrap();
        assert!(config.response_id.is_none());
        assert_eq!(serde_json::to_string(&config).unwrap(), json);

        let id = Uuid::from_u128(1);
        config.response_id = Some(id);
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["responseId"], id.to_string());
        assert_eq!(
            serde_json::from_value::<InteractiveConfig>(value)
                .unwrap()
                .response_id,
            Some(id)
        );
    }

    #[tokio::test]
    async fn remote_claim_persists_delegation_before_retry() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 't', '\"active\"', 1, '')", ()).await.unwrap();
        connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, placement_machine, known_base_commit) VALUES ('t', 1, 'shape', '\"upcoming\"', 'remote', 'old-base')", ()).await.unwrap();
        let claim = include_str!("queries/claim_remote_stage_launch.sql");
        assert_eq!(
            connection
                .execute(claim, ("t", 1_i64, "flow", "shape", "remote", "head-at-claim"))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(claim, ("t", 1_i64, "flow", "shape", "remote", "later-head"))
                .await
                .unwrap(),
            0
        );
        let mut base_rows = connection
            .query(
                "SELECT known_base_commit FROM ticket_stages WHERE ticket_id = 't' AND stage_number = 1",
                (),
            )
            .await
            .unwrap();
        assert_eq!(
            base_rows
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "head-at-claim"
        );
        drop(base_rows);
        assert!(matches!(
            write_placement(
                directory.path(),
                &TicketId("t".into()),
                1,
                Some("remote".into()),
                Some("later-head".into()),
                "shape",
                Some("remote".into())
            )
            .await,
            Err(TicketError::StageFrozen)
        ));
        let id = Uuid::new_v4().to_string();
        let set = include_str!("queries/set_stage_delegation.sql");
        assert_eq!(
            connection
                .execute(set, ("t", 1_i64, id.as_str(), "flow"))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(set, ("t", 1_i64, Uuid::new_v4().to_string(), "flow"))
                .await
                .unwrap(),
            0
        );
        let mut rows = connection
            .query(include_str!("queries/get_stage_delegation.sql"), ("t", 1_i64))
            .await
            .unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            id
        );
    }

    #[tokio::test]
    async fn placement_and_launch_claim_are_mutually_exclusive_in_both_orders() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        for id in ["placed", "claimed"] {
            connection.execute(
                "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, 'p', 't', '\"active\"', 1, '')",
                (id,),
            ).await.unwrap();
            connection.execute(
                "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES (?1, 1, 'shape', '\"upcoming\"')",
                (id,),
            ).await.unwrap();
        }
        let machine = MachineIssuerId::from(iroh::SecretKey::generate().public());
        let placed = TicketId("placed".into());
        write_placement(
            directory.path(),
            &placed,
            1,
            Some(machine.to_string()),
            Some("base".into()),
            "shape",
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            connection
                .execute(CLAIM, ("placed", 1_i64, "flow", "shape"))
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            read_placement(directory.path(), &placed, 1).await.unwrap(),
            (Some(machine), Some("base".into()))
        );

        assert_eq!(
            connection
                .execute(CLAIM, ("claimed", 1_i64, "flow", "shape"))
                .await
                .unwrap(),
            1
        );
        let claimed = TicketId("claimed".into());
        assert!(matches!(
            write_placement(
                directory.path(),
                &claimed,
                1,
                Some("remote".into()),
                Some("base".into()),
                "shape",
                Some("remote".into())
            )
            .await,
            Err(TicketError::StageFrozen)
        ));
        assert_eq!(
            read_placement(directory.path(), &claimed, 1).await.unwrap(),
            (None, None)
        );
    }

    #[tokio::test]
    async fn cancellation_and_shape_changes_freeze_a_pending_placement() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 't', '\"active\"', 1, '')", ()).await.unwrap();
        connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('t', 1, 'new-shape', '\"upcoming\"')", ()).await.unwrap();
        let ticket = TicketId("t".into());
        assert!(matches!(
            write_placement(
                directory.path(),
                &ticket,
                1,
                Some("remote".into()),
                Some("base".into()),
                "old-shape",
                None
            )
            .await,
            Err(TicketError::StageFrozen)
        ));
        let machine = MachineIssuerId::from(iroh::SecretKey::generate().public());
        write_placement(
            directory.path(),
            &ticket,
            1,
            Some(machine.to_string()),
            Some("base".into()),
            "new-shape",
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            record_cancel_request(directory.path(), &ticket, Uuid::new_v4())
                .await
                .unwrap(),
            1
        );
        assert!(matches!(
            write_placement(
                directory.path(),
                &ticket,
                1,
                Some("remote".into()),
                Some("base".into()),
                "new-shape",
                None
            )
            .await,
            Err(TicketError::StageFrozen)
        ));
        assert_eq!(
            read_placement(directory.path(), &ticket, 1).await.unwrap(),
            (Some(machine), Some("base".into()))
        );
    }
}
