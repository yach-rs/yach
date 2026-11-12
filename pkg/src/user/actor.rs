use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use tokio::sync::mpsc;

use super::messages::{UserBroadcast, UserRequest, UserRequestPayload, UserResponse};
use super::types::{Bill, BillNumber, UserError, UserState, ViewKey};
use super::{READ_SQL, WRITE_SQL};
use crate::application_ui::labels::user as labels;
use crate::gate::{DecisionKind, GateSudoService, ListUnlockCandidatesInput};
use crate::ticket::{IsJustDoItStageInput, TicketId, TicketSudoService};
use crate::utils::database::open_local_db;

/// Serializes writes to the profile and emits committed unlocks.
pub(super) struct Actor {
    config_dir: PathBuf,
    requests: mpsc::Receiver<UserRequest>,
    broadcasts: mpsc::Sender<UserBroadcast>,
    gate: Option<ServiceReader<dyn GateSudoService>>,
    ticket: Option<ServiceReader<dyn TicketSudoService>>,
}

impl Actor {
    pub(super) fn new(
        config_dir: PathBuf,
        requests: mpsc::Receiver<UserRequest>,
        broadcasts: mpsc::Sender<UserBroadcast>,
    ) -> Self {
        Self {
            config_dir,
            requests,
            broadcasts,
            gate: None,
            ticket: None,
        }
    }

    pub(super) fn with_readers(
        mut self,
        gate: ServiceReader<dyn GateSudoService>,
        ticket: ServiceReader<dyn TicketSudoService>,
    ) -> Self {
        self.gate = Some(gate);
        self.ticket = Some(ticket);
        self
    }

    async fn qualifying_decision(&self) -> Result<bool, UserError> {
        let Some(reader) = &self.gate else { return Ok(false) };
        let gate = reader.get().ok_or(UserError::ChannelReceive)?;
        let ticket = self
            .ticket
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(UserError::ChannelReceive)?;
        let mut after = 0;
        loop {
            let candidates = gate
                .list_unlock_candidates(ListUnlockCandidatesInput { after })
                .await
                .map_err(|error| UserError::Gate(Box::new(error)))?
                .candidates;
            if candidates.is_empty() {
                return Ok(false);
            }
            for (rowid, ticket_id, stage_number, kind) in candidates {
                after = rowid;
                match kind {
                    DecisionKind::Approval => return Ok(true),
                    DecisionKind::Override => {
                        let result = ticket
                            .is_just_do_it_stage(IsJustDoItStageInput {
                                ticket_id: TicketId(ticket_id),
                                stage_number,
                            })
                            .await
                            .map_err(|error| UserError::Ticket(Box::new(error)))?;
                        if qualifies(kind, result.marked) {
                            return Ok(true);
                        }
                    }
                    DecisionKind::Decline => {}
                }
            }
        }
    }

    async fn handle_message(&mut self, payload: UserRequestPayload) -> Result<UserResponse, UserError> {
        let qualifies = if matches!(payload, UserRequestPayload::GetUserState) {
            self.qualifying_decision().await?
        } else {
            false
        };
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut rows = transaction.query(READ_SQL, ()).await?;
        let mut state: UserState = match rows.next().await? {
            Some(row) => serde_json::from_str(&row.get::<String>(0)?)?,
            None => UserState::default(),
        };
        drop(rows);
        let before = state.clone();
        if qualifies {
            grant(&mut state, BillNumber::Bill01, labels::FIRST_APPROVAL)?;
        }
        if matches!(payload, UserRequestPayload::GetUserState) {
            if state != before {
                transaction
                    .execute(WRITE_SQL, (serde_json::to_string(&state)?,))
                    .await?;
            }
            transaction.commit().await?;
            if state != before {
                let _ = self
                    .broadcasts
                    .send(UserBroadcast::UnlockChanged {
                        views: vec![ViewKey::Flows],
                        bills: vec![BillNumber::Bill01],
                    })
                    .await;
            }
            return Ok(UserResponse::UserStateRead { state });
        }
        let celebration = matches!(payload, UserRequestPayload::MarkCelebrationShown { .. });
        let visited = matches!(payload, UserRequestPayload::MarkViewVisited { .. });
        match payload {
            UserRequestPayload::GetUserState => unreachable!(),
            UserRequestPayload::SetIdentity {
                display_name,
                avatar_letter,
            } => {
                if display_name.trim().is_empty()
                    || avatar_letter.chars().count() != 1
                    || avatar_letter.trim().is_empty()
                {
                    return Err(UserError::InvalidInput);
                }
                state.display_name = Some(display_name);
                state.avatar_letter = Some(avatar_letter);
                state.identity_collected = true;
            }
            UserRequestPayload::GrantUnlock { bill, reason } => grant(&mut state, bill, &reason)?,
            UserRequestPayload::GrantEverything { reason } => {
                for bill in [
                    BillNumber::Bill01,
                    BillNumber::Bill02s,
                    BillNumber::Bill02r,
                    BillNumber::Bill02c,
                ] {
                    grant(&mut state, bill, &reason)?;
                }
            }
            UserRequestPayload::RecordProviderConnected {
                provider,
                welcome_session_id,
            } => {
                if state.first_touch.selected_provider.as_deref() != Some(provider.as_str())
                    || state.first_touch.welcome_session_id != Some(welcome_session_id)
                {
                    return Err(UserError::FirstTouchStale);
                }
                state.first_touch.provider_connected = true;
            }
            UserRequestPayload::RecordWelcomeSession {
                provider,
                welcome_session_id,
            } => {
                if state.first_touch.selected_provider.as_deref() != Some(provider.as_str()) {
                    return Err(UserError::FirstTouchStale);
                }
                if state.first_touch.welcome_session_id != Some(welcome_session_id) {
                    state.first_touch.provider_connected = false;
                }
                state.first_touch.welcome_session_id = Some(welcome_session_id);
            }
            UserRequestPayload::SelectFirstTouchProvider { provider } => {
                if provider.trim().is_empty() {
                    return Err(UserError::InvalidInput);
                }
                if state.first_touch.selected_provider.as_deref() != Some(provider.as_str()) {
                    state.first_touch.provider_connected = false;
                    state.first_touch.welcome_session_id = None;
                }
                state.first_touch.selected_provider = Some(provider);
            }
            UserRequestPayload::RecordExistingProfile => state.first_touch.existing_profile_observed = true,
            UserRequestPayload::RecordFirstTouchProject { project_id } => {
                if project_id.0.trim().is_empty() || state.first_touch.finished {
                    return Err(UserError::InvalidInput);
                }
                state.first_touch.project_id = Some(project_id);
            }
            UserRequestPayload::FinishFirstTouch {
                provider,
                welcome_session_id,
                project_id,
            } => {
                if state.first_touch.selected_provider.as_deref() != Some(provider.as_str())
                    || state.first_touch.welcome_session_id != Some(welcome_session_id)
                    || state.first_touch.project_id.as_ref() != Some(&project_id)
                    || !state.first_touch.provider_connected
                    || !state.identity_collected
                    || state
                        .display_name
                        .as_ref()
                        .is_none_or(|name| name.trim().is_empty())
                    || state
                        .avatar_letter
                        .as_ref()
                        .is_none_or(|letter| letter.trim().is_empty() || letter.chars().count() != 1)
                {
                    return Err(UserError::FirstTouchStale);
                }
                state.first_touch.finished = true;
            }
            UserRequestPayload::MarkCelebrationShown { bill } => {
                let earned = state
                    .bills
                    .iter_mut()
                    .find(|item| item.number == bill)
                    .ok_or(UserError::BillMissing)?;
                earned.celebration_shown = true;
            }
            UserRequestPayload::MarkViewVisited { view } => {
                if !state.unlocked_views.contains(&view) {
                    return Err(UserError::InvalidInput);
                }
                state.visited_views.insert(view);
            }
        }
        if state != before {
            transaction
                .execute(WRITE_SQL, (serde_json::to_string(&state)?,))
                .await?;
        }
        transaction.commit().await?;
        if state != before {
            let _ = self.broadcasts.send(UserBroadcast::StateChanged).await;
        }
        let views: Vec<_> = state
            .unlocked_views
            .difference(&before.unlocked_views)
            .copied()
            .collect();
        let bills: Vec<_> = state
            .bills
            .iter()
            .filter(|item| !before.bills.iter().any(|old| old.number == item.number))
            .map(|item| item.number)
            .collect();
        if !views.is_empty() {
            let _ = self
                .broadcasts
                .send(UserBroadcast::UnlockChanged { views, bills })
                .await;
        }
        if celebration {
            Ok(UserResponse::CelebrationShown)
        } else if visited {
            Ok(UserResponse::ViewVisited)
        } else {
            Ok(UserResponse::UserStateChanged { state })
        }
    }
}

fn qualifies(kind: DecisionKind, just_do_it: bool) -> bool {
    matches!(kind, DecisionKind::Approval) || matches!(kind, DecisionKind::Override) && just_do_it
}

fn grant(state: &mut UserState, number: BillNumber, reason: &str) -> Result<(), UserError> {
    if state.unlocked_views.contains(&number.view()) {
        return Ok(());
    }
    if reason.trim().is_empty() {
        return Err(UserError::InvalidInput);
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| UserError::Clock)?
        .as_secs();
    let earned_at = i64::try_from(seconds).map_err(|_| UserError::Clock)?;
    state.unlocked_views.insert(number.view());
    if number != BillNumber::Bill01 {
        state.unlocked_views.insert(ViewKey::Now);
        state.identity_collected = state.display_name.is_some() && state.avatar_letter.is_some();
    }
    state.bills.push(Bill {
        number,
        reason: reason.to_owned(),
        earned_at,
        celebration_shown: false,
    });
    Ok(())
}

/// Drives requests until the generated router closes.
pub(super) async fn run_actor(mut actor: Actor, mut reconcile: mpsc::Receiver<()>) {
    loop {
        tokio::select! {
            request = actor.requests.recv() => {
                let Some(request) = request else { break };
                let result = actor.handle_message(request.payload).await;
                let _ = request.reply_to.send(result);
            }
            Some(()) = reconcile.recv() => {
                if let Err(error) = actor.handle_message(UserRequestPayload::GetUserState).await {
                    tracing::warn!(%error, "User gate reconciliation failed");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
