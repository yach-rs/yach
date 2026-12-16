//! `myWork`: orients a verified agent in the ticket phase it works in.

use std::path::PathBuf;

use aves::auth::AuthProjection;
use aves::runtime::ServiceReader;
use corv::{DiscussIdentityService, DiscussSessionId};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::documents::UnresolvedSessionClass;
use crate::utils::session_attribution::{SessionBindingError, StageOutcome, StageResolver, resolve_verified_session};
use crate::workshop::{ListProjectBuildsInput, build_questions, dispatch_list_project_builds};

use super::actor::{Actor, OperationCompletion};
use super::archive;
use super::build_grants::grant_for;
use super::interactive_node::project_name;
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::session::{SessionStageResolution, SessionStore};
use super::shape;
use super::types::{ApprovedBuild, AssignedWork, MyWork, SequenceDefinition, TicketError, TicketId};

/// A verified `myWork` caller: the ticket phase its session belongs to, or why it belongs to none.
#[derive(Clone, Debug)]
pub enum MyWorkCaller {
    Phase {
        ticket_id: TicketId,
        stage_number: u32,
        session_id: DiscussSessionId,
    },
    Unassigned(UnresolvedSessionClass),
}

#[async_trait::async_trait]
impl StageResolver for SessionStore {
    async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
        SessionStore::resolve_stage(self, session_id).await
    }
}

/// Resolve the verified caller through the shared session binding; never from caller-supplied IDs.
pub(super) async fn attribute(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    config_dir: PathBuf,
) -> Result<MyWorkCaller, TicketError> {
    match resolve_verified_session(projection, identity, &SessionStore { config_dir }).await {
        Ok(session) => match session.stage {
            StageOutcome::Stage {
                ticket_id,
                stage_number,
            } => Ok(MyWorkCaller::Phase {
                ticket_id,
                stage_number,
                session_id: session.session_id,
            }),
            StageOutcome::Absent(class) => Ok(MyWorkCaller::Unassigned(class)),
        },
        Err(SessionBindingError::Unresolved(class)) => Ok(MyWorkCaller::Unassigned(class)),
        Err(SessionBindingError::IdentityUnavailable | SessionBindingError::IdentityResolution(_)) => {
            Err(TicketError::CallerUnverified)
        }
        Err(SessionBindingError::Resolver(error)) => Err(error),
    }
}

impl Actor {
    pub(super) fn start_my_work(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::AttributedMyWork { caller } = request.payload else {
            unreachable!()
        };
        let services = self.interactive_services();
        operations.spawn(async move {
            let result = async {
                let (ticket_id, stage_number, session_id) = match caller {
                    MyWorkCaller::Phase {
                        ticket_id,
                        stage_number,
                        session_id,
                    } => (ticket_id, stage_number, session_id),
                    MyWorkCaller::Unassigned(class) => return Ok(MyWork::Unassigned { class }),
                };
                let config_dir = &services.config_dir;
                let context = &services.bus_context;
                if archive::hidden(config_dir, &ticket_id).await? {
                    return Err(TicketError::NotFound);
                }
                let ticket = shape::read_ticket(config_dir, &ticket_id, &Default::default()).await?;
                let entry = ticket
                    .entries
                    .iter()
                    .find(|entry| entry.stage_number == stage_number)
                    .ok_or(TicketError::StageNumberInvalid)?;
                let mut builds = Vec::new();
                if let SequenceDefinition::Stage { stage } = &entry.definition {
                    let available = dispatch_list_project_builds(
                        context,
                        ListProjectBuildsInput {
                            project_id: ticket.project_id.0.clone(),
                        },
                    )
                    .await
                    .map_err(|error| TicketError::BuildGrantLookup(Box::new(error)))?
                    .builds;
                    for build in available {
                        let Ok(build_id) = Uuid::parse_str(&build.work_item_id) else {
                            continue;
                        };
                        match grant_for(config_dir, context, &ticket.project_id, &stage.child, build_id).await {
                            Ok(()) => builds.push(ApprovedBuild {
                                build_id,
                                questions: build_questions(&build.steps),
                                name: build.name,
                            }),
                            Err(TicketError::BuildGrant(_)) => {}
                            Err(error) => return Err(error),
                        }
                    }
                }
                Ok(MyWork::Assigned(Box::new(AssignedWork {
                    project_name: project_name(context, &ticket.project_id.0).await?,
                    project_id: ticket.project_id.clone(),
                    ticket_id: ticket.id.clone(),
                    ticket_title: ticket.title.clone(),
                    ticket_state: ticket.state,
                    work_instruction: ticket.work_instruction.clone(),
                    stage_number,
                    phase_name: entry.definition.step_name(stage_number),
                    phase_status: entry.status,
                    current: ticket.current_stage == stage_number,
                    flow_id: entry.child_flow_id,
                    execution_id: entry.execution_id,
                    workspace: services.interactive_session_root(session_id).await?,
                    project_folder: entry.definition.user_workspace(),
                    builds,
                })))
            }
            .await;
            let _ = request
                .reply_to
                .send(result.map(|work| TicketResponse::MyWorkFound { work }));
            OperationCompletion::Complete
        });
    }
}
