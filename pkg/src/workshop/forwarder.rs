use super::messages::WorkshopRequestPayload;
use super::types::{Attribution, WorkshopError};
use crate::user::WorkshopRoom;
use crate::utils::database::open_local_db;
use crate::workshop::messages::WorkshopRequest;
use aves::auth::AuthProjection;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{DiscussIdentityService, ResolveSessionIdentityInput};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc;

const LIST_SONYA_RESERVED: &str = include_str!("queries/list_sonya_reserved_sessions.sql");
const LIST_RESEARCHER_RESERVED: &str = include_str!("queries/list_researcher_reserved_sessions.sql");
const SUBMISSION_TRIAL_ROOM: &str = include_str!("queries/submission_trial_room.sql");

/// The identity a future agent-submission request must prove.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ExpectedSubmitter {
    Sonya,
    Researcher(WorkshopRoom),
    // --- project patch (subtask 13) ---
    SonyaOrResearcher(WorkshopRoom),
}

pub(super) trait IdentityReader: Sync {
    fn identity_service(&self) -> Option<Arc<dyn DiscussIdentityService>>;
}

impl IdentityReader for ServiceReader<dyn DiscussIdentityService> {
    fn identity_service(&self) -> Option<Arc<dyn DiscussIdentityService>> {
        self.get()
    }
}

/// Keep this match exhaustive: submission operations must explicitly declare their submitter.
pub(super) async fn expected_submitter(
    payload: &WorkshopRequestPayload,
    config_dir: &Path,
) -> Result<Option<ExpectedSubmitter>, WorkshopError> {
    Ok(match payload {
        // --- submissions (subtask 04) ---
        WorkshopRequestPayload::SubmitWorkshopSuggestion { .. }
        // --- bill evidence (subtask 14) ---
        | WorkshopRequestPayload::SubmitRoomBillEvidence { .. } => Some(ExpectedSubmitter::Sonya),
        WorkshopRequestPayload::ProposeProjectPatch { room, .. } => Some(ExpectedSubmitter::SonyaOrResearcher(*room)),
        WorkshopRequestPayload::ProposeWorkshopTrial { payload, .. } => Some(ExpectedSubmitter::Researcher(payload.room())),
        WorkshopRequestPayload::RecordWorkshopTrialComparison { trial_id, .. } => {
            let database = open_local_db(config_dir).await?;
            let connection = connect_database(&database).await?;
            let mut rows = connection.query(SUBMISSION_TRIAL_ROOM, (trial_id.to_string(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
            Some(ExpectedSubmitter::Researcher(WorkshopRoom::from_db(&row.get::<String>(0)?)?))
        }
        WorkshopRequestPayload::ListWorkshopIntents
        | WorkshopRequestPayload::ListWorkshopProjectPatches { .. }
        | WorkshopRequestPayload::ApproveProjectPatch { .. }
        | WorkshopRequestPayload::DismissProjectPatch { .. }
        | WorkshopRequestPayload::StartIntent { .. }
        | WorkshopRequestPayload::StartSuggestedIntent { .. }
        | WorkshopRequestPayload::DismissSuggestion { .. }
        | WorkshopRequestPayload::CheckWorkshopReadiness { .. }
        | WorkshopRequestPayload::ListWorkshopSuggestions
        | WorkshopRequestPayload::ListWorkshopTrials { .. }
        | WorkshopRequestPayload::ListWorkshopWork { .. }
        | WorkshopRequestPayload::ListWorkshopFinishedWork { .. }
        | WorkshopRequestPayload::ListWorkshopLinks { .. }
        // --- stages apply (subtask 08) ---
        | WorkshopRequestPayload::ListLinkedStageDefinitions { .. }
        // --- context delivery (subtask 11) ---
        | WorkshopRequestPayload::GetLinkedContextTeam { .. }
        | WorkshopRequestPayload::RecordContextLaunch { .. }
        | WorkshopRequestPayload::RecordContextLaunchSession { .. }
        | WorkshopRequestPayload::MaterializeDelegatedContext { .. }
        // --- publication apply (subtask 10) ---
        | WorkshopRequestPayload::GetLinkedPublicationPin { .. }
        // --- terrain apply (subtask 12) ---
        | WorkshopRequestPayload::GetLinkedPlacement { .. }
        | WorkshopRequestPayload::ApplyLinkedPlacement { .. }
        | WorkshopRequestPayload::LinkWork { .. }
        | WorkshopRequestPayload::CopyWork { .. }
        | WorkshopRequestPayload::UnlinkWork { .. }
        | WorkshopRequestPayload::SwitchWork { .. }
        | WorkshopRequestPayload::ListWorkshopResearchers
        | WorkshopRequestPayload::OpenResearcherSession { .. }
        | WorkshopRequestPayload::AttributedSubmission { .. }
        | WorkshopRequestPayload::AcceptWorkshopTrial { .. }
        | WorkshopRequestPayload::RunTrial { .. } => None,
    })
}

/// Resolve and validate an authenticated caller against a locally reserved session and agent.
pub(super) async fn verify_submitter(
    projection: AuthProjection,
    identity: &dyn IdentityReader,
    config_dir: &Path,
    expected: ExpectedSubmitter,
) -> Result<Attribution, WorkshopError> {
    let service = identity
        .identity_service()
        .ok_or(WorkshopError::IdentityServiceUnavailable)?;
    let resolved = service
        .resolve_session_identity(ResolveSessionIdentityInput {
            issuer: projection.issuer,
            subject: projection.sub,
        })
        .await?;
    let session_id = resolved.discuss_session_id.to_string();
    let agent = resolved.agent_name.as_str();
    let expected = match expected {
        ExpectedSubmitter::SonyaOrResearcher(_) if agent == "chief-of-staff" => ExpectedSubmitter::Sonya,
        ExpectedSubmitter::SonyaOrResearcher(room) => ExpectedSubmitter::Researcher(room),
        other => other,
    };
    let required_agent = match expected {
        ExpectedSubmitter::Sonya => "chief-of-staff",
        ExpectedSubmitter::Researcher(room) => super::researchers::spec(room).agent_id,
        ExpectedSubmitter::SonyaOrResearcher(_) => unreachable!(),
    };
    let reserved = reserved_sessions(config_dir, expected).await?;
    if !reserved
        .iter()
        .any(|(session, registered_agent)| session == &session_id && registered_agent == agent)
        || agent != required_agent
    {
        return Err(WorkshopError::SubmitterMismatch);
    }
    Ok(Attribution {
        session_id: Some(session_id),
        provider: Some(resolved.agent_provider),
        agent: Some(resolved.agent_name),
    })
}

pub(super) async fn forward(
    config_dir: std::path::PathBuf,
    mut incoming: mpsc::Receiver<(WorkshopRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(WorkshopRequest, AuthProjection)>,
    actor: mpsc::Sender<WorkshopRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
) {
    while let Some((request, projection)) = incoming.recv().await {
        let expected = match expected_submitter(&request.payload, &config_dir).await {
            Ok(expected) => expected,
            Err(error) => {
                let _ = request.reply_to.send(Err(error));
                continue;
            }
        };
        if let Some(expected) = expected {
            let attribution = match verify_submitter(projection, &identity, &config_dir, expected).await {
                Ok(attribution) => attribution,
                Err(error) => {
                    let _ = request.reply_to.send(Err(error));
                    continue;
                }
            };
            let request = WorkshopRequest {
                payload: WorkshopRequestPayload::AttributedSubmission {
                    payload: Box::new(request.payload),
                    attribution,
                },
                reply_to: request.reply_to,
            };
            if let Err(error) = actor.send(request).await {
                let _ = error.0.reply_to.send(Err(WorkshopError::ChannelSend));
                break;
            }
        } else if let Err(error) = forwarded.send((request, projection)).await {
            let _ = error.0.0.reply_to.send(Err(WorkshopError::ChannelSend));
            break;
        }
    }
}

async fn reserved_sessions(
    config_dir: &Path,
    expected: ExpectedSubmitter,
) -> Result<Vec<(String, String)>, WorkshopError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = match expected {
        ExpectedSubmitter::Sonya => connection.query(LIST_SONYA_RESERVED, ()).await?,
        ExpectedSubmitter::Researcher(room) => {
            let purpose = match room {
                WorkshopRoom::Stages => "researcher-stages",
                WorkshopRoom::Tasks => "researcher-tasks",
                WorkshopRoom::Publication => "researcher-publication",
                WorkshopRoom::Context => "researcher-context",
                WorkshopRoom::Terrain => "researcher-terrain",
            };
            connection
                .query(LIST_RESEARCHER_RESERVED, (room.as_str(), purpose))
                .await?
        }
        ExpectedSubmitter::SonyaOrResearcher(_) => unreachable!(),
    };
    let mut reserved = Vec::new();
    while let Some(row) = rows.next().await? {
        reserved.push((row.get(0)?, row.get(1)?));
    }
    Ok(reserved)
}
