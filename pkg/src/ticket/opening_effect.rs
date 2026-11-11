use std::path::Path;

use aves::utils::database::connect_database;

use crate::project::workspace::WorkspaceError;
use crate::project::{
    CommitBackStageInput, ProjectError, ProjectLandingState, ProjectSudoService, ReadStageLandingInput,
};
use crate::utils::database::open_local_db;

use super::types::{OpeningEffectOutcome, PendingOpeningEffect, StageLandingState, TicketError};

const FINISH_OPENING_EFFECT: &str = include_str!("queries/finish_opening_effect.sql");

/// Process one exact run; an unavailable landing stays pending for another reconcile.
pub(super) async fn process(
    config_dir: &Path,
    project: &dyn ProjectSudoService,
    project_id: &str,
    effect: &PendingOpeningEffect,
) -> Result<bool, TicketError> {
    let landing = project
        .read_stage_landing(ReadStageLandingInput {
            flow_id: effect.flow_id,
            execution_id: effect.execution_id,
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .state;

    let (landing, state, outcome) = match landing {
        ProjectLandingState::Unavailable => return Ok(false),
        ProjectLandingState::NotLanded { reason } => (
            StageLandingState::NotLanded { reason: reason.clone() },
            "blocked",
            OpeningEffectOutcome::LandingAbsent { reason },
        ),
        ProjectLandingState::Landed { landing } => {
            let work_commit = landing.work.map(|work| work.state);
            let has_work = work_commit.is_some();
            let evidence = StageLandingState::Landed {
                record_location: landing.record_location,
                has_work,
            };
            if !has_work {
                (evidence, "blocked", OpeningEffectOutcome::NoWork)
            } else {
                let result = project
                    .commit_back_stage(CommitBackStageInput {
                        project_id: project_id.to_owned(),
                        ticket_id: effect.ticket_id.0.clone(),
                        stage_number: effect.stage_number,
                        flow_id: effect.flow_id,
                        execution_id: effect.execution_id,
                    })
                    .await;
                match result {
                    Ok(result) if Some(&result.result.commit_id) == work_commit.as_ref() => (
                        evidence,
                        "done",
                        OpeningEffectOutcome::Done {
                            local_ref: result.result.local_ref,
                            commit_id: result.result.commit_id,
                        },
                    ),
                    Ok(_) => (evidence, "error", OpeningEffectOutcome::CommitIdentityMismatch),
                    Err(ProjectError::Workspace(error)) if matches!(*error, WorkspaceError::CommitBackRefOccupied) => {
                        (evidence, "error", OpeningEffectOutcome::RefOccupied)
                    }
                    Err(error) => (
                        evidence,
                        "error",
                        OpeningEffectOutcome::CommitBackFailed {
                            code: error.rpc_code().to_owned(),
                        },
                    ),
                }
            }
        }
    };
    let database = open_local_db(config_dir).await?;
    let changed = connect_database(&database)
        .await?
        .execute(
            FINISH_OPENING_EFFECT,
            (
                effect.ticket_id.0.as_str(),
                i64::from(effect.stage_number),
                effect.flow_id.to_string(),
                effect.execution_id.to_string(),
                state,
                serde_json::to_string(&outcome)?,
                serde_json::to_string(&landing)?,
            ),
        )
        .await?;
    Ok(changed != 0)
}
