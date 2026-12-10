use std::path::PathBuf;

use aves::auth::{AuthProjection, MachineIssuerId};
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{DiscussIdentityService, DiscussSessionId};

use crate::labels::project as labels;
use crate::ticket::{
    GetTicketDetailInput, ProjectId, ReadSessionTicketStateInput, Ticket, TicketError, TicketId, TicketState,
    dispatch_get_ticket_detail, dispatch_read_session_ticket_state,
};
use crate::user::Researcher;
use crate::utils::database::open_local_db;
use crate::utils::session_attribution::{
    SessionBindingError, StageOutcome, StageResolver, UnresolvedSessionClass, resolve_stage_outcome,
    resolve_verified_identity,
};
use crate::utils::session_enqueue::{EnqueueOutcome, SessionEnqueue, SessionEnqueueHandle};
use crate::workshop::{StoreDirectBriefInput, WorkshopColleague, WorkshopError, WorkshopSudoService};

use super::messages::{ListProjectTicketsInput, ProjectRequestPayload, dispatch_list_project_tickets};
use super::sonya_session::{SonyaScope, list_builtin_agent_sessions, list_scope_sessions, scope_for_session};
use super::types::{
    ProjectError, SessionMessageDestination, SessionMessageOutcome, SessionMessageRefusal, SessionMessageReply,
    SessionMessageSource, TicketMessageOutcome,
};

#[derive(Clone)]
pub(super) struct SessionMessaging {
    pub(super) identity: ServiceReader<dyn DiscussIdentityService>,
    pub(super) context: BusRpcContext,
    pub(super) config_dir: PathBuf,
    pub(super) enqueue: SessionEnqueueHandle,
    pub(super) workshop: Option<ServiceReader<dyn WorkshopSudoService>>,
}

struct Sender {
    project: Option<ProjectId>,
    ticket: Option<TicketId>,
    source: SessionMessageSource,
    colleague: Option<WorkshopColleague>,
}

/// Reads the durable facts used to authorize and address a message.
#[async_trait::async_trait]
pub(super) trait MessagingReads: Send + Sync {
    async fn ticket(
        &self,
        id: &TicketId,
        local: &MachineIssuerId,
    ) -> Result<Option<(Ticket, DiscussSessionId)>, TicketError>;
    async fn tickets(&self, project: &ProjectId) -> Result<Vec<String>, ProjectError>;
    async fn scope(&self, session: DiscussSessionId) -> Result<Option<SonyaScope>, ProjectError>;
    async fn sonya(&self, project: &ProjectId) -> Result<Option<DiscussSessionId>, ProjectError>;
    async fn researcher(&self, _session: DiscussSessionId) -> Result<Option<Researcher>, ProjectError> {
        Ok(None)
    }
    async fn store_brief(
        &self,
        _sender: WorkshopColleague,
        _target: WorkshopColleague,
        _text: String,
    ) -> SessionMessageReply {
        refused(SessionMessageRefusal::ResolverFailed)
    }
}

#[async_trait::async_trait]
impl MessagingReads for SessionMessaging {
    async fn ticket(
        &self,
        id: &TicketId,
        local: &MachineIssuerId,
    ) -> Result<Option<(Ticket, DiscussSessionId)>, TicketError> {
        self.current_ticket(id, local).await
    }
    async fn tickets(&self, project: &ProjectId) -> Result<Vec<String>, ProjectError> {
        self.project_tickets(project).await
    }
    async fn scope(&self, session: DiscussSessionId) -> Result<Option<SonyaScope>, ProjectError> {
        scope_for_session(&self.config_dir, session).await
    }
    async fn sonya(&self, project: &ProjectId) -> Result<Option<DiscussSessionId>, ProjectError> {
        Ok(list_scope_sessions(&self.config_dir)
            .await?
            .into_iter()
            .find(|session| matches!(&session.scope, SonyaScope::Project { project_id } if project_id == project))
            .map(|session| session.session_id))
    }
    async fn researcher(&self, session: DiscussSessionId) -> Result<Option<Researcher>, ProjectError> {
        if !list_builtin_agent_sessions(&self.config_dir)
            .await?
            .contains(&session)
        {
            return Ok(None);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                include_str!("queries/get_researcher_session.sql"),
                (session.to_string(),),
            )
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let purpose: String = row.get(1)?;
        Ok([Researcher::Phases, Researcher::Context, Researcher::Machines]
            .into_iter()
            .find(|researcher| researcher.purpose() == purpose))
    }
    async fn store_brief(
        &self,
        sender: WorkshopColleague,
        target: WorkshopColleague,
        text: String,
    ) -> SessionMessageReply {
        let Some(service) = self.workshop.as_ref().and_then(|reader| reader.get()) else {
            return refused(SessionMessageRefusal::ResolverFailed);
        };
        match service
            .store_direct_brief(StoreDirectBriefInput { sender, target, text })
            .await
        {
            Ok(output) => SessionMessageReply::Direct {
                outcome: SessionMessageOutcome::Stored {
                    brief_id: output.brief_id.to_string(),
                },
            },
            Err(WorkshopError::DirectBriefCapacity) => refused(SessionMessageRefusal::WorkshopCapacityExceeded),
            Err(WorkshopError::DirectBriefTooLong) => refused(SessionMessageRefusal::WorkshopTextTooLong),
            Err(_) => refused(SessionMessageRefusal::ResolverFailed),
        }
    }
}

fn refused(reason: SessionMessageRefusal) -> SessionMessageReply {
    SessionMessageReply::Direct {
        outcome: SessionMessageOutcome::Refused { reason },
    }
}

impl SessionMessaging {
    pub(super) async fn handle(
        &self,
        projection: AuthProjection,
        payload: ProjectRequestPayload,
    ) -> SessionMessageReply {
        let ProjectRequestPayload::AttributedQueueSessionMessage { text, destination, .. } = payload else {
            return refused(SessionMessageRefusal::SenderUnresolved);
        };
        let Some(enqueue) = self.enqueue.get() else {
            return refused(SessionMessageRefusal::EnqueueUnavailable);
        };
        self.handle_with(projection, text, destination, self, &self.context, enqueue.as_ref())
            .await
    }

    pub(super) async fn handle_with<R: MessagingReads, S: StageResolver>(
        &self,
        projection: AuthProjection,
        text: String,
        destination: SessionMessageDestination,
        reads: &R,
        stages: &S,
        enqueue: &dyn SessionEnqueue,
    ) -> SessionMessageReply {
        let local = projection.issuer.clone();
        let identity = match resolve_verified_identity(projection, &self.identity).await {
            Ok(identity) => identity,
            Err(SessionBindingError::Resolver(_)) => return refused(SessionMessageRefusal::ResolverFailed),
            Err(_) => return refused(SessionMessageRefusal::SenderUnresolved),
        };
        let sender = match resolve_stage_outcome(&identity, stages).await {
            Ok(StageOutcome::Stage {
                ticket_id,
                stage_number,
            }) => {
                let (ticket, session) = match reads.ticket(&ticket_id, &local).await {
                    Ok(Some(current)) => current,
                    Ok(None) => return refused(SessionMessageRefusal::SenderNotCurrentStage),
                    Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
                };
                if ticket.current_stage != stage_number
                    || session != identity.session_id
                    || !enqueue.eligibility(identity.session_id).eligible()
                {
                    return refused(SessionMessageRefusal::SenderNotCurrentStage);
                }
                Sender {
                    project: Some(ticket.project_id),
                    ticket: Some(ticket.id),
                    source: SessionMessageSource::Ticket {
                        ticket_title: ticket.title,
                    },
                    colleague: None,
                }
            }
            Ok(StageOutcome::Absent(UnresolvedSessionClass::ProjectOrApplicationSonya)) => {
                let scope = match reads.scope(identity.session_id).await {
                    Ok(scope) => scope,
                    Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
                };
                if !enqueue.eligibility(identity.session_id).eligible() {
                    return refused(SessionMessageRefusal::SenderUnresolved);
                }
                match scope {
                    Some(SonyaScope::Project { project_id }) => Sender {
                        project: Some(project_id),
                        ticket: None,
                        source: SessionMessageSource::ProjectSonya,
                        colleague: None,
                    },
                    Some(SonyaScope::Application) => Sender {
                        project: None,
                        ticket: None,
                        source: SessionMessageSource::WorkshopColleague,
                        colleague: Some(WorkshopColleague::AppSonya),
                    },
                    None => return refused(SessionMessageRefusal::SenderUnresolved),
                }
            }
            Ok(StageOutcome::Absent(UnresolvedSessionClass::WorkshopResearcher)) => {
                let researcher = match reads.researcher(identity.session_id).await {
                    Ok(Some(researcher)) => researcher,
                    Ok(None) => return refused(SessionMessageRefusal::SenderUnresolved),
                    Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
                };
                if !enqueue.eligibility(identity.session_id).eligible() {
                    return refused(SessionMessageRefusal::SenderUnresolved);
                }
                Sender {
                    project: None,
                    ticket: None,
                    source: SessionMessageSource::WorkshopColleague,
                    colleague: Some(WorkshopColleague::Researcher(researcher)),
                }
            }
            Ok(StageOutcome::Absent(_)) => return refused(SessionMessageRefusal::SenderUnresolved),
            Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
        };
        let display_agent = identity
            .active_agent
            .as_deref()
            .filter(|label| !label.contains(char::is_control) && !label.contains(" · ") && !label.contains(']'));
        let labeled =
            labels::session_message_text(display_agent.unwrap_or(&identity.agent_name), &sender.source, &text);
        if sender.colleague.is_some() && !matches!(&destination, SessionMessageDestination::WorkshopColleague(_)) {
            return refused(SessionMessageRefusal::WorkshopToProject);
        }
        if sender.colleague.is_none() && matches!(&destination, SessionMessageDestination::WorkshopColleague(_)) {
            return refused(SessionMessageRefusal::ProjectToWorkshop);
        }
        match destination {
            SessionMessageDestination::ProjectSonya => {
                if sender.ticket.is_none() {
                    return refused(SessionMessageRefusal::DestinationNotAllowed);
                }
                let target = match reads
                    .sonya(sender.project.as_ref().expect("project sender"))
                    .await
                {
                    Ok(target) => target,
                    Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
                };
                send_direct(enqueue, target, labeled).await
            }
            SessionMessageDestination::Ticket { ticket_id } => {
                if sender.ticket.as_ref() == Some(&ticket_id) {
                    return refused(SessionMessageRefusal::SelfTarget);
                }
                let tickets = match reads
                    .tickets(sender.project.as_ref().expect("project sender"))
                    .await
                {
                    Ok(tickets) => tickets,
                    Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
                };
                if !tickets.contains(&ticket_id.0) {
                    return refused(SessionMessageRefusal::WrongProject);
                }
                let target = reads
                    .ticket(&ticket_id, &local)
                    .await
                    .ok()
                    .flatten()
                    .map(|(_, session)| session);
                send_direct(enqueue, target, labeled).await
            }
            SessionMessageDestination::ProjectTicketSessions => {
                if sender.ticket.is_some() {
                    return refused(SessionMessageRefusal::DestinationNotAllowed);
                }
                let tickets = match reads
                    .tickets(sender.project.as_ref().expect("project sender"))
                    .await
                {
                    Ok(tickets) => tickets,
                    Err(_) => return refused(SessionMessageRefusal::ResolverFailed),
                };
                let mut targets = Vec::new();
                for id in tickets {
                    let ticket_id = TicketId(id);
                    let Ok(Some((_, session))) = reads.ticket(&ticket_id, &local).await else {
                        continue;
                    };
                    if session == identity.session_id || !enqueue.eligibility(session).eligible() {
                        continue;
                    }
                    targets.push((ticket_id, session));
                }
                let mut outcomes = Vec::with_capacity(targets.len());
                for (ticket_id, session) in targets {
                    let queued = matches!(enqueue.enqueue(session, labeled.clone()).await, EnqueueOutcome::Queued);
                    outcomes.push(TicketMessageOutcome { ticket_id, queued });
                }
                SessionMessageReply::Broadcast { outcomes }
            }
            SessionMessageDestination::WorkshopColleague(target) => {
                let sender = sender.colleague.expect("workshop sender");
                if sender == target {
                    return refused(SessionMessageRefusal::SelfTarget);
                }
                reads.store_brief(sender, target, labeled).await
            }
        }
    }

    async fn project_tickets(&self, project: &ProjectId) -> Result<Vec<String>, ProjectError> {
        dispatch_list_project_tickets(
            &self.context,
            ListProjectTicketsInput {
                project_id: project.0.clone(),
            },
        )
        .await
        .map(|output| output.ticket_ids)
    }

    async fn current_ticket(
        &self,
        id: &TicketId,
        local: &MachineIssuerId,
    ) -> Result<Option<(Ticket, DiscussSessionId)>, TicketError> {
        let detail = dispatch_get_ticket_detail(&self.context, GetTicketDetailInput { ticket_id: id.clone() })
            .await?
            .detail;
        if detail.archived || detail.view.ticket.state != TicketState::Active {
            return Ok(None);
        }
        let ticket = detail.view.ticket;
        let Some(session) = ticket.current_interactive_session() else {
            return Ok(None);
        };
        let Some(placement) = detail
            .view
            .placements
            .iter()
            .find(|placement| placement.stage_number == ticket.current_stage)
        else {
            return Ok(None);
        };
        if placement
            .machine
            .as_ref()
            .is_some_and(|machine| machine != local)
        {
            return Ok(None);
        }
        let state =
            dispatch_read_session_ticket_state(&self.context, ReadSessionTicketStateInput { session_id: session })
                .await?
                .state;
        if state != Some(TicketState::Active) {
            return Ok(None);
        }
        Ok(Some((ticket, session)))
    }
}

pub(super) async fn send_direct(
    enqueue: &dyn SessionEnqueue,
    target: Option<DiscussSessionId>,
    text: String,
) -> SessionMessageReply {
    let Some(target) = target.filter(|id| enqueue.eligibility(*id).eligible()) else {
        return refused(SessionMessageRefusal::TargetUnavailable);
    };
    if matches!(enqueue.enqueue(target, text).await, EnqueueOutcome::Queued) {
        SessionMessageReply::Direct {
            outcome: SessionMessageOutcome::Queued,
        }
    } else {
        refused(SessionMessageRefusal::TargetUnavailable)
    }
}
