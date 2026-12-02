//! The ticket rules every interface shares, read off the tickets the store holds: which
//! actions a ticket offers, whether its current stage can be approved, and which run and
//! conversation belong to a stage.

use corv::{DiscussSessionId, UnarchiveSessionInput, dispatch_unarchive_session};
use hades::gate::{GateEvaluation, StageRunBasis};
use hades::ticket::{
    ApprovalBehavior, ChildSource, CloseReason, CurrentFactKind, EntryStatus, ListTicketSessionsInput,
    SequenceDefinition, SetUpcomingStagesInput, TicketDetail, TicketEntry, TicketId, TicketReadView, TicketState,
    UpcomingStageEntry, dispatch_list_ticket_sessions, dispatch_set_upcoming_stages,
};
use hades::workshop::{
    GetJustDoItSetInput, dispatch_get_just_do_it_set, workshop_operation_descriptors_with_root_error,
};

use super::Store;
use crate::errors::ReopenError;

/// An action a ticket offers, highest rank first in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TicketAction {
    ApproveSetup,
    Approve,
    GiveDirection,
    Start,
    OpenTicket,
    OpenChat(DiscussSessionId),
    Reopen,
    Inspect,
    Archive,
    Cancel,
}

/// The execution an approval of a ticket's current stage approves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub run: StageRunBasis,
}

/// Every action that applies to a ticket, ranked.
pub fn ticket_actions(view: &TicketReadView) -> Vec<TicketAction> {
    let ticket = &view.ticket;
    let current = ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == ticket.current_stage);
    let entry = current.and_then(|index| ticket.entries.get(index));
    let gate = current
        .and_then(|index| view.gates.get(index))
        .and_then(Option::as_ref);
    let decision = matches!(view.current_fact.kind, CurrentFactKind::DecisionDue);
    let gate_state = gate.and_then(|gate| gate.state);
    let active = matches!(ticket.state, TicketState::Active);
    let closed = matches!(ticket.state, TicketState::Closed { .. });
    let session = entry.and_then(|entry| entry.session_id);
    let mut actions = Vec::new();
    if ticket.setup_approval_due() {
        actions.push(TicketAction::ApproveSetup);
    }
    if decision && gate_state == Some(GateEvaluation::WaitingForApproval) {
        actions.push(TicketAction::Approve);
    }
    if decision && gate_state == Some(GateEvaluation::Blocked) {
        actions.push(TicketAction::GiveDirection);
    }
    if active && entry.is_some_and(|entry| entry.status == EntryStatus::Upcoming && entry.execution_id.is_none()) {
        actions.push(TicketAction::Start);
    }
    actions.push(TicketAction::OpenTicket);
    if let Some(session) = session {
        actions.push(TicketAction::OpenChat(session));
    }
    if closed {
        actions.push(TicketAction::Reopen);
    }
    actions.push(TicketAction::Inspect);
    let archivable = match &ticket.state {
        TicketState::Closed { reason } => matches!(
            reason,
            CloseReason::Completed | CloseReason::Published | CloseReason::Cancelled
        ),
        TicketState::Active => ticket.landing_lost(),
        _ => false,
    };
    if archivable {
        actions.push(TicketAction::Archive);
    }
    if active && !ticket.landing_lost() {
        actions.push(TicketAction::Cancel);
    }
    actions
}

/// The run a stage's gate decides on; a publication has none.
pub fn stage_run(entry: &TicketEntry) -> Option<StageRunBasis> {
    match &entry.definition {
        SequenceDefinition::Stage { .. } => Some(StageRunBasis::Execution {
            flow_id: entry.child_flow_id?,
            execution_id: entry.execution_id?,
        }),
        SequenceDefinition::Publication { .. } => None,
    }
}

/// The conversation recorded for one started stage that a person or Sonya drives.
pub fn stage_session(entry: &TicketEntry) -> Option<DiscussSessionId> {
    let driven = matches!(
        &entry.definition,
        SequenceDefinition::Stage { stage } if !matches!(&stage.child, ChildSource::Agent { .. })
    );
    if !driven || entry.execution_id.is_none() {
        return None;
    }
    entry.session_id
}

/// The ticket's current stage, when it is a running stage of an active ticket whose gate
/// is ready or whose approval overrides the gate.
fn approvable_entry(detail: &TicketDetail) -> Option<&TicketEntry> {
    let ticket = &detail.view.ticket;
    let index = ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == ticket.current_stage)?;
    let entry = ticket.entries.get(index)?;
    let gate = detail.view.gates.get(index).and_then(Option::as_ref);
    let overrides = detail
        .stages
        .iter()
        .flatten()
        .find(|stage| stage.stage_number == ticket.current_stage)
        .is_some_and(|stage| stage.approval_behavior == Some(ApprovalBehavior::Override));
    let ready = overrides || gate.is_some_and(|gate| gate.flow_completed || gate.approvable_now);
    (ticket.state == TicketState::Active && ready && entry.status == EntryStatus::Running).then_some(entry)
}

/// Whether the ticket's current stage can be approved now.
pub fn approvable(detail: &TicketDetail) -> bool {
    approval(detail).is_some()
}

/// The execution an approval of the ticket's current stage would approve, when approval is due.
pub fn approval(detail: &TicketDetail) -> Option<Approval> {
    let entry = approvable_entry(detail)?;
    Some(Approval {
        ticket_id: detail.view.ticket.id.clone(),
        stage_number: entry.stage_number,
        run: stage_run(entry)?,
    })
}

impl Store {
    /// Makes a closed ticket active again: appends the built-in Just do it phase after its
    /// last stage, which Ticket launches on save, and unarchives the ticket's conversations.
    pub async fn reopen_ticket(&self, ticket_id: TicketId) -> Result<(), ReopenError> {
        let reads = self.inner.reads.clone();
        let stage = reads
            .read(
                workshop_operation_descriptors_with_root_error,
                "getJustDoItSet",
                GetJustDoItSetInput {},
                |requests, input| async move { dispatch_get_just_do_it_set(&requests, input).await },
            )
            .await
            .map_err(|_| ReopenError::NoProvider)?
            .set
            .stages
            .into_iter()
            .next()
            .ok_or(ReopenError::Failed)?;
        // A fresh read: the new phase's number must not rest on a held ticket.
        let detail = self
            .fresh_ticket_detail(&ticket_id)
            .await
            .map_err(|_| ReopenError::Failed)?;
        let from_stage = detail
            .view
            .ticket
            .entries
            .last()
            .map_or(1, |entry| entry.stage_number.saturating_add(1));
        let listed = ListTicketSessionsInput {
            ticket_id: ticket_id.clone(),
        };
        let sessions = reads
            .ticket("listTicketSessions", listed, |requests, input| async move {
                dispatch_list_ticket_sessions(&requests, input).await
            })
            .await;
        let upcoming = SetUpcomingStagesInput {
            ticket_id,
            from_stage,
            entries: vec![UpcomingStageEntry {
                origin: None,
                definition: SequenceDefinition::Stage { stage: Box::new(stage) },
            }],
            expected_revision: None,
        };
        reads
            .ticket("setUpcomingStages", upcoming, |requests, input| async move {
                dispatch_set_upcoming_stages(&requests, input).await
            })
            .await
            .map_err(|_| ReopenError::Failed)?;
        self.inner.runtime.spawn(async move {
            let Ok(listed) = sessions else {
                tracing::warn!("Could not list the reopened ticket's sessions");
                return;
            };
            for id in listed.session_ids {
                let input = UnarchiveSessionInput { discuss_session_id: id };
                let unarchived = reads
                    .read(
                        corv::discuss_operation_descriptors_with_root_error,
                        "unarchiveSession",
                        input,
                        |requests, input| async move { dispatch_unarchive_session(&requests, input).await },
                    )
                    .await;
                if unarchived.is_err() {
                    tracing::warn!(%id, "Provider session unarchive failed");
                }
            }
        });
        Ok(())
    }
}
