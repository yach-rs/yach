use std::collections::BTreeMap;
use std::future::Future;
use std::io::{Cursor, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GenesisInput, GetSubmissionStatusInput, JoinChainInput, StartServerInput, StopServerInput, SubmissionStatus,
    dispatch_genesis, dispatch_get_submission_status, dispatch_join_chain, dispatch_start_server, dispatch_stop_server,
};
use aves::coordination::{
    CoordinationEventId, DomainId, EncKey, GenesisDescriptor, MachineId, PublicKey, SignedBody, UserId,
};
use aves::machine::MachineStatus;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt as _, OpenOptionsSyncExt as _};
use cap_std::{ambient_authority, fs::Dir};
use corv::DiscussSessionId;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, Limits};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::messages::{UserBroadcast, UserRequest, UserRequestPayload, UserResponse};
use super::types::{
    Bill, BillNumber, BillUnlock, CreateResponse, CreateStickyNote, DayBriefing, DayBriefingMoved, DayBriefingWaiting,
    FailedProjectAttempt, HelloWorldCueState, PersonalChainPendingReason, PersonalChainRole, PersonalChainState,
    PersonalValidatorRoster, PersonalValidatorSubmissionState, PersonalValidatorUpdate, PersonalValidatorWeight,
    ResponseSourceSession, SavedResponse, StickyNote, StickyNoteId, UpdateResponse, UpdateStickyNote, UserError,
    UserPublicIdentity, UserState, ViewKey,
};
use super::{
    DELETE_RESPONSE_SQL, DELETE_STICKY_NOTE_SQL, INSERT_RESPONSE_SQL, INSERT_STICKY_NOTE_SQL, LIST_RESPONSES_SQL,
    LIST_STICKY_NOTES_SQL, READ_SQL, UPDATE_RESPONSE_SQL, UPDATE_STICKY_NOTE_SQL, WRITE_SQL,
};
use crate::coordination::{
    BindMachineInput, GetMachineInput, GetMemberPowerInput, MachineBound, MachineRegistered, MachineUnbound,
    MemberPowerChanged, MemberValidatorSplitChanged, RegisterMachineInput, RegisterUserInput,
    SignMachineRecordTypedInput, SignableMachineRecord, SubmitMemberPowerChangedInput,
    SubmitMemberValidatorSplitChangedInput, UnbindMachineInput, UserRegistered, ValidatorSplitPart,
    YachCoordinationSudoService, dispatch_bind_machine, dispatch_get_machine, dispatch_get_member_power,
    dispatch_register_machine, dispatch_register_user, dispatch_submit_member_power_changed,
    dispatch_submit_member_validator_split_changed, dispatch_unbind_machine,
};
use crate::enclave::certificates::CreatorDescriptorState;
use crate::enclave::{
    EnclaveManagementService, EnclaveRootSigningService, ImportMachineCertificatesInput, MintPersonalDescriptorInput,
    PersonalBootstrap, ReadCertificateHistoryInput, ReadCreatorDescriptorStateInput, ReadRootStateInput,
    ReadSonyaPublicKeyInput, RootRecord, RootStatus, SignRootRecordInput,
};
use crate::gate::{DecisionKind, GateSudoService, ListUnlockCandidatesInput};
use crate::labels::user as labels;
use crate::ticket::{IsJustDoItStageInput, ProjectId, TicketId, TicketSudoService};
use crate::utils::database::open_local_db;

const FIRST_APPROVAL_REASON: &str = "Approved your first ticket";

/// Serializes writes to the profile and emits committed unlocks.
pub(super) struct Actor {
    config_dir: PathBuf,
    data_dir: PathBuf,
    requests: mpsc::Receiver<UserRequest>,
    broadcasts: mpsc::Sender<UserBroadcast>,
    gate: Option<ServiceReader<dyn GateSudoService>>,
    ticket: Option<ServiceReader<dyn TicketSudoService>>,
    enclave: Option<ServiceReader<dyn EnclaveManagementService>>,
    root_signing: Option<ServiceReader<dyn EnclaveRootSigningService>>,
    machine_signing: Option<ServiceReader<dyn YachCoordinationSudoService>>,
    chain_state: watch::Receiver<PersonalChainState>,
    chain_state_sender: watch::Sender<PersonalChainState>,
    context: BusRpcContext,
    local_sonya: Option<ProjectId>,
    validator_events: Arc<Mutex<BTreeMap<MachineId, CoordinationEventId>>>,
}

impl Actor {
    fn spawn_personal_chain(&self) -> Option<tokio::task::JoinHandle<()>> {
        let work = PersonalChainWork {
            config_dir: self.data_dir.clone(),
            context: self.context.clone(),
            enclave: self.enclave.clone()?,
            root_signing: self.root_signing.clone()?,
            machine_signing: self.machine_signing.clone()?,
            state: self.chain_state_sender.clone(),
            sonya: self.local_sonya.clone(),
        };
        Some(tokio::spawn(async move {
            loop {
                let next = work.initialize().await;
                work.state.send_replace(next);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }))
    }

    pub(super) fn new(
        config_dir: PathBuf,
        data_dir: PathBuf,
        requests: mpsc::Receiver<UserRequest>,
        broadcasts: mpsc::Sender<UserBroadcast>,
    ) -> Self {
        let (chain_state_sender, chain_state) = watch::channel(PersonalChainState::Pending {
            reason: PersonalChainPendingReason::ServicesUnavailable,
        });
        Self {
            config_dir,
            data_dir,
            requests,
            broadcasts,
            gate: None,
            ticket: None,
            enclave: None,
            root_signing: None,
            machine_signing: None,
            chain_state,
            chain_state_sender,
            context: BusRpcContext::unavailable(),
            local_sonya: None,
            validator_events: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub(super) fn with_chain_signers(
        mut self,
        root: ServiceReader<dyn EnclaveRootSigningService>,
        machine: ServiceReader<dyn YachCoordinationSudoService>,
    ) -> Self {
        self.root_signing = Some(root);
        self.machine_signing = Some(machine);
        self
    }

    pub(super) fn with_identity(
        mut self,
        enclave: ServiceReader<dyn EnclaveManagementService>,
        context: BusRpcContext,
        sonya: Option<ProjectId>,
    ) -> Self {
        self.enclave = Some(enclave);
        self.context = context;
        self.local_sonya = sonya;
        self
    }

    async fn public_identity(&self) -> Result<UserPublicIdentity, UserError> {
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(UserError::ChannelReceive)?;
        let status = enclave
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?
            .status;
        let machine = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|error| UserError::Machine(Box::new(error)))?
            .status;
        let database = open_local_db(&self.data_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut rows = transaction.query(READ_SQL, ()).await?;
        let mut state: UserState = match rows.next().await? {
            Some(row) => serde_json::from_str(&row.get::<String>(0)?)?,
            None => UserState::default(),
        };
        drop(rows);
        if initialize_public_id(&mut state, status, || {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).map_err(|_| UserError::EntropyUnavailable)?;
            Ok(UserId(bytes))
        })? {
            state.sonya_project_id = self.local_sonya.clone();
            transaction
                .execute(WRITE_SQL, (serde_json::to_string(&state)?,))
                .await?;
        }
        transaction.commit().await?;
        Ok(public_identity(state, local_root_public_key(status), machine))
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
        let payload = match payload {
            UserRequestPayload::VerifiedSonya { payload } => match *payload {
                UserRequestPayload::GrantOrientation { reason } => {
                    if reason.trim().is_empty() {
                        return Err(UserError::InvalidInput);
                    }
                    UserRequestPayload::VerifiedSonya {
                        payload: Box::new(UserRequestPayload::GrantOrientation { reason }),
                    }
                }
                UserRequestPayload::SetFirstTouchTaskContext { text } => UserRequestPayload::VerifiedSonya {
                    payload: Box::new(UserRequestPayload::SetFirstTouchTaskContext { text }),
                },
                _ => return Err(UserError::SonyaScopeRequired),
            },
            UserRequestPayload::GrantOrientation { .. } | UserRequestPayload::SetFirstTouchTaskContext { .. } => {
                return Err(UserError::SonyaScopeRequired);
            }
            payload => payload,
        };
        if matches!(payload, UserRequestPayload::ReadPersonalChainState) {
            return Ok(UserResponse::PersonalChainStateRead {
                state: self.chain_state.borrow().clone(),
            });
        }
        match payload {
            UserRequestPayload::SetPersonalValidators { machines, total } => {
                return self
                    .set_personal_validators(machines, total)
                    .await
                    .map(|update| UserResponse::PersonalValidatorsSet { update });
            }
            UserRequestPayload::ReadPersonalValidators => {
                return self
                    .read_personal_validators()
                    .await
                    .map(|roster| UserResponse::PersonalValidatorsRead { roster });
            }
            _ => {}
        }
        match payload {
            UserRequestPayload::ListSavedResponses => {
                return Ok(UserResponse::SavedResponsesListed {
                    responses: self.list_saved_responses().await?,
                });
            }
            UserRequestPayload::CreateSavedResponse { response } => {
                return Ok(UserResponse::SavedResponseCreated {
                    response: self.create_saved_response(response).await?,
                });
            }
            UserRequestPayload::UpdateSavedResponse { response } => {
                self.update_saved_response(response).await?;
                return Ok(UserResponse::SavedResponseUpdated);
            }
            UserRequestPayload::DeleteSavedResponse { id } => {
                self.delete_saved_response(id).await?;
                return Ok(UserResponse::SavedResponseDeleted);
            }
            UserRequestPayload::ListStickyNotes => {
                return Ok(UserResponse::StickyNotesListed {
                    notes: self.list_sticky_notes().await?,
                });
            }
            UserRequestPayload::CreateStickyNote { note } => {
                return Ok(UserResponse::StickyNoteCreated {
                    note: self.create_sticky_note(note).await?,
                });
            }
            UserRequestPayload::UpdateStickyNote { note } => {
                self.update_sticky_note(note).await?;
                return Ok(UserResponse::StickyNoteUpdated);
            }
            UserRequestPayload::DeleteStickyNote { id } => {
                self.delete_sticky_note(id).await?;
                return Ok(UserResponse::StickyNoteDeleted);
            }
            UserRequestPayload::ReadLocalAvatar => {
                let config_dir = self.config_dir.clone();
                let png = tokio::task::spawn_blocking(move || read_local_avatar(&config_dir))
                    .await
                    .map_err(|_| UserError::ChannelReceive)??;
                return Ok(UserResponse::LocalAvatarRead { png });
            }
            UserRequestPayload::SetLocalAvatar { ref path } => {
                let config_dir = self.config_dir.clone();
                let path = path.clone();
                let png = tokio::task::spawn_blocking(move || save_local_avatar(&config_dir, &path))
                    .await
                    .map_err(|_| UserError::ChannelReceive)??;
                let _ = self.broadcasts.send(UserBroadcast::StateChanged).await;
                return Ok(UserResponse::LocalAvatarRead { png: Some(png) });
            }
            _ => {}
        }
        if matches!(payload, UserRequestPayload::GetUserPublicIdentity) {
            return Ok(UserResponse::UserPublicIdentityRead {
                identity: self.public_identity().await?,
            });
        }
        let qualifies = if matches!(payload, UserRequestPayload::GetUserState) {
            self.qualifying_decision().await?
        } else {
            false
        };
        let database = open_local_db(&self.data_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut rows = transaction.query(READ_SQL, ()).await?;
        let mut state: UserState = match rows.next().await? {
            Some(row) => serde_json::from_str(&row.get::<String>(0)?)?,
            None => UserState::default(),
        };
        drop(rows);
        let before = state.clone();
        normalize_bill_scenes(&mut state);
        let approval_before = before
            .bills
            .iter()
            .any(|bill| bill.number == BillNumber::Bill02Approval);
        if qualifies {
            grant_first_approval(&mut state)?;
        }
        if matches!(payload, UserRequestPayload::GetUserState) {
            let approval_granted = !approval_before
                && state
                    .bills
                    .iter()
                    .any(|bill| bill.number == BillNumber::Bill02Approval);
            if state != before {
                transaction
                    .execute(WRITE_SQL, (serde_json::to_string(&state)?,))
                    .await?;
            }
            transaction.commit().await?;
            if approval_granted {
                let _ = self
                    .broadcasts
                    .send(UserBroadcast::UnlockChanged {
                        views: state
                            .unlocked_views
                            .difference(&before.unlocked_views)
                            .copied()
                            .collect(),
                        bills: vec![BillNumber::Bill02Approval],
                    })
                    .await;
            } else if state != before {
                let _ = self.broadcasts.send(UserBroadcast::StateChanged).await;
            }
            return Ok(UserResponse::UserStateRead { state });
        }
        let celebration = matches!(payload, UserRequestPayload::MarkCelebrationShown { .. });
        let visited = matches!(payload, UserRequestPayload::MarkViewVisited { .. });
        let adopted = matches!(payload, UserRequestPayload::AdoptVerifiedIdentity { .. });
        let briefing_saved = matches!(payload, UserRequestPayload::SaveDayBriefing { .. });
        match payload {
            UserRequestPayload::GetUserState => unreachable!(),
            UserRequestPayload::ClearPendingProfileImport => state.first_touch.pending_profile_import = None,
            UserRequestPayload::RecordFirstTouchProjectFailure { path, error } => {
                state.first_touch.failed_project_attempt = Some(FailedProjectAttempt { path, error });
            }
            UserRequestPayload::ClearFirstTouchProjectFailure => state.first_touch.failed_project_attempt = None,
            UserRequestPayload::ReadPersonalChainState => unreachable!(),
            UserRequestPayload::SetPersonalValidators { .. } | UserRequestPayload::ReadPersonalValidators => {
                unreachable!()
            }
            UserRequestPayload::GetUserPublicIdentity => unreachable!(),
            UserRequestPayload::ReadLocalAvatar | UserRequestPayload::SetLocalAvatar { .. } => unreachable!(),
            UserRequestPayload::ListSavedResponses
            | UserRequestPayload::CreateSavedResponse { .. }
            | UserRequestPayload::UpdateSavedResponse { .. }
            | UserRequestPayload::DeleteSavedResponse { .. } => unreachable!(),
            UserRequestPayload::ListStickyNotes
            | UserRequestPayload::CreateStickyNote { .. }
            | UserRequestPayload::UpdateStickyNote { .. }
            | UserRequestPayload::DeleteStickyNote { .. } => unreachable!(),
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
            UserRequestPayload::VerifiedSonya { payload } => match *payload {
                UserRequestPayload::GrantOrientation { reason } => {
                    grant(&mut state, BillNumber::Bill02Orientation, &reason)?
                }
                UserRequestPayload::SetFirstTouchTaskContext { text } => state.first_touch.task_context = text,
                _ => return Err(UserError::SonyaScopeRequired),
            },
            UserRequestPayload::GrantOrientation { .. } | UserRequestPayload::SetFirstTouchTaskContext { .. } => {
                unreachable!()
            }
            UserRequestPayload::ReadFirstTouchTaskContext => {
                return Ok(UserResponse::FirstTouchTaskContextRead {
                    text: state.first_touch.task_context,
                });
            }
            UserRequestPayload::ReadHelloWorldCue => {
                return Ok(UserResponse::HelloWorldCueRead {
                    cue: state.first_touch.hello_world_cue,
                });
            }
            UserRequestPayload::RecordHelloWorldCue => {
                if !matches!(
                    state.first_touch.hello_world_cue,
                    HelloWorldCueState::None | HelloWorldCueState::SettledFailure
                ) {
                    return Err(UserError::CueStateInvalid);
                }
                state.first_touch.hello_world_cue = HelloWorldCueState::Pending;
            }
            UserRequestPayload::ResolveHelloWorldCue | UserRequestPayload::FailHelloWorldCue => {
                if state.first_touch.hello_world_cue != HelloWorldCueState::Pending {
                    return Err(UserError::CueStateInvalid);
                }
                state.first_touch.hello_world_cue = if matches!(payload, UserRequestPayload::ResolveHelloWorldCue) {
                    HelloWorldCueState::Resolved
                } else {
                    HelloWorldCueState::SettledFailure
                };
            }
            UserRequestPayload::SaveDayBriefing {
                greeting,
                waiting,
                waiting_note,
                moved,
                handled,
            } => {
                validate_day_briefing(&greeting, &waiting, &waiting_note, &moved, &handled)?;
                let seconds = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| UserError::Clock)?
                    .as_secs();
                let saved_at = i64::try_from(seconds).map_err(|_| UserError::Clock)?;
                state.day_briefing = Some(DayBriefing {
                    saved_at,
                    greeting,
                    waiting,
                    waiting_note,
                    moved,
                    handled,
                });
            }
            UserRequestPayload::GrantEverything { reason } => {
                for bill in [
                    BillNumber::Bill01,
                    BillNumber::Bill02s,
                    BillNumber::Bill02r,
                    BillNumber::Bill02c,
                    BillNumber::Bill03Stages,
                    BillNumber::Bill03Context,
                    BillNumber::Bill03Terrain,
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
                grant(&mut state, BillNumber::Bill01, labels::FIRST_TOUCH_COMPLETED)?;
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
            UserRequestPayload::AdoptVerifiedIdentity {
                user_id,
                sonya_project_id,
            } => {
                if state.public_id.is_some_and(|existing| existing != user_id)
                    || sonya_project_id
                        .as_ref()
                        .is_some_and(|id| id.0.trim().is_empty())
                    || sonya_project_id.as_ref().is_some_and(|incoming| {
                        state
                            .sonya_project_id
                            .as_ref()
                            .is_some_and(|existing| existing != incoming)
                    })
                {
                    return Err(UserError::InvalidInput);
                }
                state.public_id = Some(user_id);
                if sonya_project_id.is_some() {
                    state.sonya_project_id = sonya_project_id;
                }
            }
            UserRequestPayload::AwardRoomBill { room, reason } => {
                grant(&mut state, room.bill().ok_or(UserError::InvalidInput)?, &reason)?;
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
        if !views.is_empty() || !bills.is_empty() {
            let _ = self
                .broadcasts
                .send(UserBroadcast::UnlockChanged { views, bills })
                .await;
        }
        if adopted {
            Ok(UserResponse::IdentityAdopted)
        } else if briefing_saved {
            Ok(UserResponse::DayBriefingSaved { state })
        } else if celebration {
            Ok(UserResponse::CelebrationShown)
        } else if visited {
            Ok(UserResponse::ViewVisited)
        } else {
            Ok(UserResponse::UserStateChanged { state })
        }
    }

    async fn list_saved_responses(&self) -> Result<Vec<SavedResponse>, UserError> {
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_RESPONSES_SQL, ()).await?;
        let mut responses = Vec::new();
        while let Some(row) = rows.next().await? {
            let source_session = match (row.get::<Option<String>>(3)?, row.get::<Option<String>>(4)?) {
                (Some(id), Some(title)) => Some(ResponseSourceSession {
                    id: id
                        .parse::<DiscussSessionId>()
                        .map_err(|_| UserError::ResponseDataInvalid)?,
                    title,
                }),
                (None, None) => None,
                _ => return Err(UserError::ResponseDataInvalid),
            };
            responses.push(SavedResponse {
                id: Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| UserError::ResponseDataInvalid)?,
                name: row.get(1)?,
                message: row.get(2)?,
                description: row.get(7)?,
                source_session,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            });
        }
        Ok(responses)
    }

    fn validate_response(name: &str, message: &str) -> Result<(), UserError> {
        if name.trim().is_empty() {
            return Err(UserError::ResponseNameBlank);
        }
        if message.trim().is_empty() {
            return Err(UserError::ResponseMessageBlank);
        }
        Ok(())
    }

    /// Trims a response description, storing a blank one as none.
    fn response_description(description: Option<String>) -> Option<String> {
        description
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    }

    fn response_timestamp() -> Result<i64, UserError> {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| UserError::Clock)?
            .as_secs();
        i64::try_from(seconds).map_err(|_| UserError::Clock)
    }

    async fn create_saved_response(&self, input: CreateResponse) -> Result<SavedResponse, UserError> {
        Self::validate_response(&input.name, &input.message)?;
        let now = Self::response_timestamp()?;
        let response = SavedResponse {
            id: Uuid::new_v4(),
            name: input.name,
            message: input.message,
            description: Self::response_description(input.description),
            source_session: input.source_session,
            created_at: now,
            updated_at: now,
        };
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                INSERT_RESPONSE_SQL,
                (
                    response.id.to_string(),
                    response.name.clone(),
                    response.message.clone(),
                    response
                        .source_session
                        .as_ref()
                        .map(|source| source.id.to_string()),
                    response
                        .source_session
                        .as_ref()
                        .map(|source| source.title.clone()),
                    now,
                    now,
                    response.description.clone(),
                ),
            )
            .await?;
        let _ = self
            .broadcasts
            .send(UserBroadcast::SavedResponsesChanged)
            .await;
        Ok(response)
    }

    async fn update_saved_response(&self, input: UpdateResponse) -> Result<(), UserError> {
        Self::validate_response(&input.name, &input.message)?;
        let now = Self::response_timestamp()?;
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection
            .execute(
                UPDATE_RESPONSE_SQL,
                (
                    input.id.to_string(),
                    input.name,
                    input.message,
                    now,
                    Self::response_description(input.description),
                ),
            )
            .await?;
        if changed == 0 {
            return Err(UserError::ResponseNotFound);
        }
        let _ = self
            .broadcasts
            .send(UserBroadcast::SavedResponsesChanged)
            .await;
        Ok(())
    }

    async fn delete_saved_response(&self, id: Uuid) -> Result<(), UserError> {
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection
            .execute(DELETE_RESPONSE_SQL, (id.to_string(),))
            .await?;
        if changed == 0 {
            return Err(UserError::ResponseNotFound);
        }
        let _ = self
            .broadcasts
            .send(UserBroadcast::SavedResponsesChanged)
            .await;
        Ok(())
    }

    async fn list_sticky_notes(&self) -> Result<Vec<StickyNote>, UserError> {
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_STICKY_NOTES_SQL, ()).await?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next().await? {
            notes.push(StickyNote {
                id: StickyNoteId(row.get(0)?),
                markdown: row.get(1)?,
            });
        }
        Ok(notes)
    }

    async fn create_sticky_note(&self, input: CreateStickyNote) -> Result<StickyNote, UserError> {
        if input.markdown.trim().is_empty() {
            return Err(UserError::StickyNoteBlank);
        }
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(INSERT_STICKY_NOTE_SQL, (input.markdown.clone(),))
            .await?;
        let note = StickyNote {
            id: StickyNoteId(connection.last_insert_rowid()),
            markdown: input.markdown,
        };
        let _ = self
            .broadcasts
            .send(UserBroadcast::StickyNotesChanged)
            .await;
        Ok(note)
    }

    async fn update_sticky_note(&self, input: UpdateStickyNote) -> Result<(), UserError> {
        if input.markdown.trim().is_empty() {
            return Err(UserError::StickyNoteBlank);
        }
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection
            .execute(UPDATE_STICKY_NOTE_SQL, (input.markdown, input.id.0))
            .await?;
        if changed == 0 {
            return Err(UserError::StickyNoteNotFound);
        }
        let _ = self
            .broadcasts
            .send(UserBroadcast::StickyNotesChanged)
            .await;
        Ok(())
    }

    async fn delete_sticky_note(&self, id: StickyNoteId) -> Result<(), UserError> {
        let database = open_local_db(&self.data_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection.execute(DELETE_STICKY_NOTE_SQL, (id.0,)).await?;
        if changed == 0 {
            return Err(UserError::StickyNoteNotFound);
        }
        let _ = self
            .broadcasts
            .send(UserBroadcast::StickyNotesChanged)
            .await;
        Ok(())
    }

    async fn personal_chain_identity(&self) -> Result<(DomainId, UserId), UserError> {
        let PersonalChainState::Hosted { domain, .. } = self.chain_state.borrow().clone() else {
            return Err(UserError::PersonalValidatorChainUnavailable);
        };
        let Some(enclave) = self.enclave.as_ref().and_then(ServiceReader::get) else {
            return Err(UserError::PersonalValidatorChainUnavailable);
        };
        let descriptor = enclave
            .read_creator_descriptor_state(ReadCreatorDescriptorStateInput {})
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?;
        let descriptor = match descriptor.state {
            CreatorDescriptorState::Created { descriptor } | CreatorDescriptorState::Joined { descriptor } => {
                descriptor
            }
            _ => return Err(UserError::PersonalValidatorChainUnavailable),
        };
        let genesis: SignedBody<GenesisDescriptor> = serde_json::from_slice(&descriptor.signed_bytes)?;
        if genesis.body.domain != domain {
            return Err(UserError::PersonalValidatorChainUnavailable);
        }
        Ok((domain, genesis.body.owner_user))
    }

    async fn read_personal_validators(&self) -> Result<PersonalValidatorRoster, UserError> {
        let (domain, user) = self.personal_chain_identity().await?;
        let output = dispatch_get_member_power(&self.context, GetMemberPowerInput { domain, member: user })
            .await
            .map_err(|_| UserError::PersonalValidatorChainUnavailable)?;
        let total = output.power.as_ref().map_or(0, |record| record.total);
        let split = output.split.map(|record| record.splits).unwrap_or_default();
        let denominator = split
            .iter()
            .try_fold(0_u64, |sum, part| sum.checked_add(part.parts))
            .ok_or(UserError::InvalidInput)?;
        let submitted_events = self
            .validator_events
            .lock()
            .map_err(|_| UserError::PersonalValidatorChainUnavailable)?
            .clone();
        let validators = split
            .into_iter()
            .map(|part| {
                let weight = u128::from(total) * u128::from(part.parts) / u128::from(denominator.max(1));
                Ok(PersonalValidatorWeight {
                    machine: part.machine,
                    parts: part.parts,
                    effective_weight: u64::try_from(weight).map_err(|_| UserError::InvalidInput)?,
                    state: if submitted_events.contains_key(&part.machine) {
                        PersonalValidatorSubmissionState::Admitted
                    } else {
                        PersonalValidatorSubmissionState::Committed
                    },
                })
            })
            .collect::<Result<Vec<_>, UserError>>()?;
        let mut validators = validators;
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(UserError::PersonalValidatorChainUnavailable)?;
        let certificates = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: user })
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?;
        let bindings = certificates.bundle.bindings;
        let unbindings = certificates.bundle.unbindings;
        for binding in bindings {
            let machine = binding.body.machine;
            if unbindings
                .iter()
                .any(|unbinding| unbinding.body.machine == machine)
                || validators
                    .iter()
                    .any(|validator| validator.machine == machine)
            {
                continue;
            }
            validators.push(PersonalValidatorWeight {
                machine,
                parts: 0,
                effective_weight: 0,
                state: PersonalValidatorSubmissionState::Absent,
            });
        }
        for validator in &mut validators {
            if let Some(event_id) = submitted_events.get(&validator.machine) {
                validator.state = validator_status(&self.context, domain, *event_id).await?;
            }
        }
        Ok(PersonalValidatorRoster { total, validators })
    }

    async fn set_personal_validators(
        &self,
        machines: Vec<(MachineId, u32)>,
        total: u64,
    ) -> Result<PersonalValidatorUpdate, UserError> {
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(UserError::PersonalValidatorChainUnavailable)?;
        let root = enclave
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?
            .status;
        match root {
            RootStatus::Locked { .. } => return Err(UserError::PersonalValidatorRootLocked),
            RootStatus::Unlocked { .. } => {}
            RootStatus::Plaintext { .. } | RootStatus::Rootless => {
                return Err(UserError::PersonalValidatorRootNotUnlocked);
            }
        }
        if machines.iter().any(|(_, parts)| *parts == 0)
            || machines
                .iter()
                .map(|(machine, _)| machine)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != machines.len()
        {
            return Err(UserError::InvalidInput);
        }
        let (domain, user) = self.personal_chain_identity().await?;
        let certified = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: user })
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?;
        if machines.iter().any(|(machine, _)| {
            !certified
                .bundle
                .bindings
                .iter()
                .any(|binding| binding.body.machine == *machine)
                || certified
                    .bundle
                    .unbindings
                    .iter()
                    .any(|unbinding| unbinding.body.machine == *machine)
        }) {
            return Err(UserError::InvalidInput);
        }
        let current = dispatch_get_member_power(&self.context, GetMemberPowerInput { domain, member: user })
            .await
            .map_err(|_| UserError::PersonalValidatorChainUnavailable)?;
        let previous_roster = self.read_personal_validators().await?;
        let previous_power = current.power.map_or(0, |record| record.revision);
        let previous_split = current.split.map_or(0, |record| record.revision);
        let power_body = MemberPowerChanged {
            domain,
            member: user,
            revision: previous_power
                .checked_add(1)
                .ok_or(UserError::InvalidInput)?,
            previous_revision: previous_power,
            total,
        };
        let split_body = MemberValidatorSplitChanged {
            domain,
            member: user,
            revision: previous_split
                .checked_add(1)
                .ok_or(UserError::InvalidInput)?,
            previous_revision: previous_split,
            splits: machines
                .into_iter()
                .map(|(machine, parts)| ValidatorSplitPart {
                    machine,
                    parts: u64::from(parts),
                })
                .collect(),
        };
        let signer = self
            .root_signing
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(UserError::PersonalValidatorChainUnavailable)?;
        let signed_power = signer
            .sign_root_record(SignRootRecordInput {
                domain,
                record: RootRecord::MemberPowerChanged(power_body),
            })
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?;
        let signed_split = signer
            .sign_root_record(SignRootRecordInput {
                domain,
                record: RootRecord::MemberValidatorSplitChanged(split_body),
            })
            .await
            .map_err(|error| UserError::Enclave(Box::new(error)))?;
        let power: SignedBody<MemberPowerChanged> = serde_json::from_slice(&signed_power.signed_bytes)?;
        let split: SignedBody<MemberValidatorSplitChanged> = serde_json::from_slice(&signed_split.signed_bytes)?;
        let power_event = record_event_id(&PersonalValidatorEventRef::Power(&power))?;
        let split_event = record_event_id(&PersonalValidatorEventRef::Split(&split))?;
        {
            let mut events = self
                .validator_events
                .lock()
                .map_err(|_| UserError::PersonalValidatorChainUnavailable)?;
            for part in &split.body.splits {
                events.insert(part.machine, split_event);
            }
        }
        let _ = dispatch_submit_member_power_changed(
            &self.context,
            SubmitMemberPowerChangedInput { domain, record: power },
        )
        .await
        .map_err(|_| UserError::PersonalValidatorChainUnavailable)?;
        let _ = dispatch_submit_member_validator_split_changed(
            &self.context,
            SubmitMemberValidatorSplitChangedInput { domain, record: split },
        )
        .await
        .map_err(|_| UserError::PersonalValidatorChainUnavailable)?;
        let power_status = validator_status(&self.context, domain, power_event).await?;
        let split_status = validator_status(&self.context, domain, split_event).await?;
        let rejected = matches!(power_status, PersonalValidatorSubmissionState::Rejected)
            || matches!(split_status, PersonalValidatorSubmissionState::Rejected);
        let roster = if rejected {
            previous_roster
        } else {
            self.read_personal_validators().await?
        };
        Ok(PersonalValidatorUpdate {
            roster,
            power_event,
            power_status,
            split_event,
            split_status,
        })
    }
}

#[derive(serde::Serialize)]
enum PersonalValidatorEvent<'a> {
    MemberPowerChanged(&'a SignedBody<MemberPowerChanged>),
    MemberValidatorSplitChanged(&'a SignedBody<MemberValidatorSplitChanged>),
}

enum PersonalValidatorEventRef<'a> {
    Power(&'a SignedBody<MemberPowerChanged>),
    Split(&'a SignedBody<MemberValidatorSplitChanged>),
}

fn record_event_id(event: &PersonalValidatorEventRef<'_>) -> Result<CoordinationEventId, UserError> {
    let event = match event {
        PersonalValidatorEventRef::Power(record) => PersonalValidatorEvent::MemberPowerChanged(record),
        PersonalValidatorEventRef::Split(record) => PersonalValidatorEvent::MemberValidatorSplitChanged(record),
    };
    let bytes = serde_json::to_vec(&event)?;
    let mut hash = gix::hash::hasher(gix::hash::Kind::Sha256);
    hash.update(&bytes);
    Ok(CoordinationEventId::from_bytes(
        hash.try_finalize()
            .map_err(|_| UserError::InvalidInput)?
            .as_bytes()
            .try_into()
            .map_err(|_| UserError::InvalidInput)?,
    ))
}

async fn validator_status(
    context: &BusRpcContext,
    domain: DomainId,
    event_id: CoordinationEventId,
) -> Result<PersonalValidatorSubmissionState, UserError> {
    let status = dispatch_get_submission_status(context, GetSubmissionStatusInput { domain, event_id })
        .await
        .map_err(|_| UserError::PersonalValidatorChainUnavailable)?
        .status;
    Ok(match status {
        SubmissionStatus::Absent => PersonalValidatorSubmissionState::Absent,
        SubmissionStatus::Pending => PersonalValidatorSubmissionState::Admitted,
        SubmissionStatus::Committed { .. } => PersonalValidatorSubmissionState::Committed,
        SubmissionStatus::Rejected { .. } => PersonalValidatorSubmissionState::Rejected,
    })
}

struct PersonalChainWork {
    config_dir: PathBuf,
    context: BusRpcContext,
    enclave: ServiceReader<dyn EnclaveManagementService>,
    root_signing: ServiceReader<dyn EnclaveRootSigningService>,
    machine_signing: ServiceReader<dyn YachCoordinationSudoService>,
    state: watch::Sender<PersonalChainState>,
    sonya: Option<ProjectId>,
}

#[derive(serde::Serialize)]
enum PersonalEvent<'a> {
    UserRegistered(&'a SignedBody<UserRegistered>),
    MachineBound(&'a SignedBody<MachineBound>),
    MachineUnbound(&'a SignedBody<MachineUnbound>),
}

type InitStep<T> = Result<T, PersonalChainState>;

impl PersonalChainWork {
    async fn initialize(&self) -> PersonalChainState {
        match self.initialize_chain().await {
            Ok(state) | Err(state) => state,
        }
    }

    async fn initialize_chain(&self) -> InitStep<PersonalChainState> {
        let Some(enclave) = self.enclave.get() else {
            return Err(Self::unavailable());
        };
        let (root_status, descriptor) = Self::read_root_and_descriptor(&*enclave).await?;
        self.check_descriptor_gate(root_status, &descriptor).await?;
        let machine = self.read_machine_status().await?;
        let key = Self::machine_public_key(&machine)?;
        let machine_key = PublicKey(key);
        let user = self
            .user_id(root_status)
            .await
            .ok_or_else(Self::unavailable)?;
        let descriptor = Self::mint_descriptor_if_absent(&*enclave, root_status, descriptor, machine_key, user).await?;
        let (descriptor, role) = match descriptor {
            CreatorDescriptorState::Created { descriptor } => (descriptor, PersonalChainRole::Creator),
            CreatorDescriptorState::Joined { descriptor } => (descriptor, PersonalChainRole::Joiner),
            CreatorDescriptorState::Conflict { .. } => return Err(PersonalChainState::Conflict),
            CreatorDescriptorState::CreatorSelectionRequired => {
                return Err(PersonalChainState::Pending {
                    reason: PersonalChainPendingReason::AwaitingCreatorSelection,
                });
            }
            CreatorDescriptorState::None => return Err(Self::unavailable()),
        };
        let Ok(genesis) = serde_json::from_slice::<SignedBody<GenesisDescriptor>>(&descriptor.signed_bytes) else {
            return Err(Self::unavailable());
        };
        if genesis.body.owner_user != user {
            return Err(PersonalChainState::Conflict);
        }
        let domain = genesis.body.domain;
        let history = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id: user })
            .await
            .map_err(|_| Self::unavailable())?;
        let participants = Self::join_participants(&history.bundle.bindings, &machine, machine_key);
        self.host_chain(&role, &genesis, machine_key, participants)
            .await?;
        if matches!(root_status, RootStatus::Locked { .. }) {
            return Ok(PersonalChainState::Hosted { domain, role });
        }
        let Some(machine_signer) = self.machine_signing.get() else {
            return Err(Self::unavailable());
        };
        let sonya = enclave
            .read_sonya_public_key(ReadSonyaPublicKeyInput {})
            .await
            .map_err(|_| Self::unavailable())?;
        self.register_machine(&*machine_signer, domain, machine, key, sonya.public_key)
            .await?;
        if matches!(role, PersonalChainRole::Joiner) || matches!(root_status, RootStatus::Rootless) {
            return Ok(PersonalChainState::Hosted { domain, role });
        }
        let Some(signer) = self.root_signing.get() else {
            return Err(Self::unavailable());
        };
        self.register_user(&*signer, domain, genesis, user).await?;
        let own = Self::sign_own_binding(&*enclave, &*signer, domain, user, key, sonya.public_key).await?;
        self.bind_machine_records(domain, vec![own.clone()]).await?;
        // A peer may have its certificate before its chain records arrive. Reconcile on
        // subsequent passes without taking the already-hosted personal chain offline.
        let bindings = history
            .bundle
            .bindings
            .into_iter()
            .filter(|binding| binding != &own)
            .collect();
        if let Err(state) = self.bind_machine_records(domain, bindings).await {
            tracing::debug!(?state, "Personal chain peer bindings still reconciling");
        }
        if let Err(state) = self
            .unbind_machine_records(domain, history.bundle.unbindings)
            .await
        {
            tracing::debug!(?state, "Personal chain unbindings still reconciling");
        }
        Ok(PersonalChainState::Hosted { domain, role })
    }

    fn unavailable() -> PersonalChainState {
        PersonalChainState::Pending {
            reason: PersonalChainPendingReason::ServicesUnavailable,
        }
    }

    async fn read_root_and_descriptor(
        enclave: &dyn EnclaveManagementService,
    ) -> InitStep<(RootStatus, CreatorDescriptorState)> {
        let root = enclave
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|_| Self::unavailable())?;
        let descriptor = enclave
            .read_creator_descriptor_state(ReadCreatorDescriptorStateInput {})
            .await
            .map_err(|_| Self::unavailable())?;
        Ok((root.status, descriptor.state))
    }

    async fn check_descriptor_gate(
        &self,
        root_status: RootStatus,
        descriptor: &CreatorDescriptorState,
    ) -> InitStep<()> {
        if let CreatorDescriptorState::Conflict { existing, .. } = descriptor {
            if let Ok(signed) = serde_json::from_slice::<SignedBody<GenesisDescriptor>>(&existing.signed_bytes) {
                let _ = dispatch_stop_server(
                    &self.context,
                    StopServerInput {
                        domain: signed.body.domain,
                    },
                )
                .await;
            }
            return Err(PersonalChainState::Conflict);
        }
        if matches!(descriptor, CreatorDescriptorState::CreatorSelectionRequired) {
            return Err(PersonalChainState::Pending {
                reason: PersonalChainPendingReason::AwaitingCreatorSelection,
            });
        }
        if matches!(descriptor, CreatorDescriptorState::None) && matches!(root_status, RootStatus::Locked { .. }) {
            return Err(PersonalChainState::Pending {
                reason: PersonalChainPendingReason::RootLocked,
            });
        }
        Ok(())
    }

    async fn read_machine_status(&self) -> InitStep<MachineStatus> {
        let machine = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| Self::unavailable())?;
        Ok(machine.status)
    }

    fn machine_public_key(machine: &MachineStatus) -> InitStep<[u8; 32]> {
        let Ok(key) = gix::ObjectId::from_hex(machine.transport_identity.to_string().as_bytes()) else {
            return Err(Self::unavailable());
        };
        <[u8; 32]>::try_from(key.as_bytes()).map_err(|_| Self::unavailable())
    }

    async fn mint_descriptor_if_absent(
        enclave: &dyn EnclaveManagementService,
        root_status: RootStatus,
        descriptor: CreatorDescriptorState,
        machine_key: PublicKey,
        user: UserId,
    ) -> InitStep<CreatorDescriptorState> {
        if !matches!(descriptor, CreatorDescriptorState::None) {
            return Ok(descriptor);
        }
        if matches!(root_status, RootStatus::Rootless) {
            return Err(Self::unavailable());
        }
        let output = enclave
            .mint_personal_descriptor(MintPersonalDescriptorInput {
                creator_machine: machine_key,
                owner_user: user,
            })
            .await
            .map_err(|_| Self::unavailable())?;
        Ok(output.state)
    }

    fn join_participants(
        bindings: &[SignedBody<MachineBound>],
        machine: &MachineStatus,
        machine_key: PublicKey,
    ) -> Vec<PublicKey> {
        bindings
            .iter()
            .filter_map(|binding| {
                let peer = binding.body.machine_key;
                (peer != machine_key
                    && machine
                        .peers
                        .admitted_remote_machines
                        .iter()
                        .any(|admitted| admitted == &peer.to_string()))
                .then_some(peer)
            })
            .collect()
    }

    async fn host_chain(
        &self,
        role: &PersonalChainRole,
        genesis: &SignedBody<GenesisDescriptor>,
        machine_key: PublicKey,
        participants: Vec<PublicKey>,
    ) -> InitStep<()> {
        let domain = genesis.body.domain;
        let hosted = match role {
            PersonalChainRole::Creator if genesis.body.creator_machine == machine_key => dispatch_genesis(
                &self.context,
                GenesisInput {
                    domain,
                    genesis: genesis.clone(),
                },
            )
            .await
            .is_ok(),
            PersonalChainRole::Creator => return Err(PersonalChainState::Conflict),
            PersonalChainRole::Joiner => dispatch_join_chain(
                &self.context,
                JoinChainInput {
                    descriptor: genesis.clone(),
                    expected_snapshot_hash: None,
                    participants,
                },
            )
            .await
            .is_ok(),
        };
        if !hosted
            || dispatch_start_server(&self.context, StartServerInput { domain })
                .await
                .is_err()
        {
            return Err(Self::unavailable());
        }
        Ok(())
    }

    async fn register_machine(
        &self,
        signer: &dyn YachCoordinationSudoService,
        domain: DomainId,
        machine: MachineStatus,
        key: [u8; 32],
        sonya_key: PublicKey,
    ) -> InitStep<()> {
        let registration = MachineRegistered {
            machine: MachineId(key),
            name: machine.inventory.local.machine_key,
            machine_key: PublicKey(key),
            sonya_key,
            enc_key: EncKey(key),
        };
        let Ok(signed) = signer
            .sign_machine_record(SignMachineRecordTypedInput {
                domain,
                record: SignableMachineRecord::MachineRegistered(registration),
            })
            .await
        else {
            return Err(Self::unavailable());
        };
        let Ok(record) = serde_json::from_slice(&signed.signed_bytes) else {
            return Err(Self::unavailable());
        };
        self.await_submission(domain, signed.event_id, || {
            dispatch_register_machine(&self.context, RegisterMachineInput { domain, record })
        })
        .await
    }

    async fn register_user(
        &self,
        signer: &dyn EnclaveRootSigningService,
        domain: DomainId,
        genesis: SignedBody<GenesisDescriptor>,
        user: UserId,
    ) -> InitStep<()> {
        let user_record = UserRegistered {
            user,
            root_key: genesis.body.owner_root,
            enc_key: EncKey(genesis.body.creator_machine.0),
            enc_epoch: 0,
        };
        let Ok(signed) = signer
            .sign_root_record(SignRootRecordInput {
                domain,
                record: RootRecord::PersonalBootstrap(PersonalBootstrap::UserRegistered(user_record)),
            })
            .await
        else {
            return Err(Self::unavailable());
        };
        let Ok(record) = serde_json::from_slice::<SignedBody<UserRegistered>>(&signed.signed_bytes) else {
            return Err(Self::unavailable());
        };
        let Some(event) = event_id(&PersonalEvent::UserRegistered(&record)) else {
            return Err(Self::unavailable());
        };
        self.await_submission(domain, event, || {
            dispatch_register_user(&self.context, RegisterUserInput { domain, record })
        })
        .await
    }

    async fn sign_own_binding(
        enclave: &dyn EnclaveManagementService,
        signer: &dyn EnclaveRootSigningService,
        domain: DomainId,
        user: UserId,
        key: [u8; 32],
        sonya_key: PublicKey,
    ) -> InitStep<SignedBody<MachineBound>> {
        let own = MachineBound {
            user,
            machine: MachineId(key),
            machine_key: PublicKey(key),
            sonya_key,
            enc_key: EncKey(key),
            enc_epoch: 0,
        };
        let Ok(signed) = signer
            .sign_root_record(SignRootRecordInput {
                domain,
                record: RootRecord::PersonalBootstrap(PersonalBootstrap::MachineBound(own)),
            })
            .await
        else {
            return Err(Self::unavailable());
        };
        let Ok(own) = serde_json::from_slice::<SignedBody<MachineBound>>(&signed.signed_bytes) else {
            return Err(Self::unavailable());
        };
        enclave
            .import_machine_certificates(ImportMachineCertificatesInput {
                expected_user: user,
                bindings: vec![own.clone()],
                unbindings: vec![],
            })
            .await
            .map_err(|_| Self::unavailable())?;
        Ok(own)
    }

    async fn bind_machine_records(&self, domain: DomainId, records: Vec<SignedBody<MachineBound>>) -> InitStep<()> {
        for record in records {
            let Ok(machine) = dispatch_get_machine(
                &self.context,
                GetMachineInput {
                    domain,
                    machine: record.body.machine,
                },
            )
            .await
            else {
                return Err(Self::unavailable());
            };
            if machine.record.is_none() {
                tracing::debug!(machine = ?record.body.machine, "Personal chain binding is waiting for machine registration");
                return Err(PersonalChainState::Initializing);
            }
            let Some(event_id) = event_id(&PersonalEvent::MachineBound(&record)) else {
                return Err(Self::unavailable());
            };
            self.await_submission(domain, event_id, || {
                dispatch_bind_machine(&self.context, BindMachineInput { domain, record })
            })
            .await?;
        }
        Ok(())
    }

    async fn unbind_machine_records(&self, domain: DomainId, records: Vec<SignedBody<MachineUnbound>>) -> InitStep<()> {
        for record in records {
            let Some(event_id) = event_id(&PersonalEvent::MachineUnbound(&record)) else {
                return Err(Self::unavailable());
            };
            self.await_submission(domain, event_id, || {
                dispatch_unbind_machine(&self.context, UnbindMachineInput { domain, record })
            })
            .await?;
        }
        Ok(())
    }

    /// Resolves one submission: submits it only when absent, then reports initialization as still in progress.
    async fn await_submission<F, Fut>(&self, domain: DomainId, event_id: CoordinationEventId, submit: F) -> InitStep<()>
    where
        F: FnOnce() -> Fut,
        Fut: Future,
    {
        match self.status(domain, event_id).await {
            Some(SubmissionStatus::Absent) => {
                let _ = submit().await;
                Err(PersonalChainState::Initializing)
            }
            Some(SubmissionStatus::Pending) => Err(PersonalChainState::Initializing),
            Some(SubmissionStatus::Committed { .. }) => Ok(()),
            _ => Err(Self::unavailable()),
        }
    }

    async fn status(&self, domain: DomainId, event_id: CoordinationEventId) -> Option<SubmissionStatus> {
        dispatch_get_submission_status(&self.context, GetSubmissionStatusInput { domain, event_id })
            .await
            .ok()
            .map(|output| output.status)
    }

    async fn user_id(&self, root: RootStatus) -> Option<UserId> {
        let database = open_local_db(&self.config_dir).await.ok()?;
        let mut connection = connect_database(&database).await.ok()?;
        let transaction = connection.transaction().await.ok()?;
        let mut rows = transaction.query(READ_SQL, ()).await.ok()?;
        let mut state: UserState = match rows.next().await.ok()? {
            Some(row) => serde_json::from_str(&row.get::<String>(0).ok()?).ok()?,
            None => UserState::default(),
        };
        drop(rows);
        let changed = initialize_public_id(&mut state, root, || {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|_| UserError::EntropyUnavailable)?;
            Ok(UserId(bytes))
        })
        .ok()?;
        if changed {
            state.sonya_project_id = self.sonya.clone();
            transaction
                .execute(WRITE_SQL, (serde_json::to_string(&state).ok()?,))
                .await
                .ok()?;
        }
        transaction.commit().await.ok()?;
        state.public_id
    }
}

fn event_id(event: &PersonalEvent<'_>) -> Option<CoordinationEventId> {
    let bytes = serde_json::to_vec(event).ok()?;
    let mut hash = gix::hash::hasher(gix::hash::Kind::Sha256);
    hash.update(&bytes);
    Some(CoordinationEventId::from_bytes(
        hash.try_finalize().ok()?.as_bytes().try_into().ok()?,
    ))
}

const AVATAR_FILE: &str = "profile-avatar.png";
const MAX_AVATAR_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_AVATAR_PIXEL_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a bounded regular file without following the selected file's symlink.
pub(crate) fn read_avatar_file(path: &Path) -> Result<Vec<u8>, UserError> {
    let parent = path.parent().ok_or(UserError::InvalidInput)?;
    let name = path.file_name().ok_or(UserError::InvalidInput)?;
    let dir = Dir::open_ambient_dir(parent, ambient_authority()).map_err(UserError::AvatarStorage)?;
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = dir
        .open_with(name, &options)
        .map_err(UserError::AvatarStorage)?;
    if !file.metadata().map_err(UserError::AvatarStorage)?.is_file() {
        return Err(UserError::InvalidInput);
    }
    let mut bytes = Vec::new();
    file.take(MAX_AVATAR_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(UserError::AvatarStorage)?;
    if bytes.len() as u64 > MAX_AVATAR_FILE_BYTES {
        return Err(UserError::InvalidInput);
    }
    Ok(bytes)
}

fn read_local_avatar(config_dir: &Path) -> Result<Option<Vec<u8>>, UserError> {
    let path = config_dir.join(AVATAR_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(UserError::AvatarStorage(error)),
        Ok(_) => normalize_avatar(read_avatar_file(&path)?).map(Some),
    }
}

fn save_local_avatar(config_dir: &Path, path: &Path) -> Result<Vec<u8>, UserError> {
    let png = import_avatar(path)?;
    let mut temporary = tempfile::NamedTempFile::new_in(config_dir).map_err(UserError::AvatarStorage)?;
    temporary
        .write_all(&png)
        .map_err(UserError::AvatarStorage)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(UserError::AvatarStorage)?;
    temporary
        .persist(config_dir.join(AVATAR_FILE))
        .map_err(|error| UserError::AvatarStorage(error.error))?;
    Ok(png)
}

/// Reads one explicitly selected file and normalizes it for local storage.
fn import_avatar(path: &Path) -> Result<Vec<u8>, UserError> {
    normalize_avatar(read_avatar_file(path)?)
}

fn normalize_avatar(bytes: Vec<u8>) -> Result<Vec<u8>, UserError> {
    normalize_image(bytes, &[ImageFormat::Png, ImageFormat::Jpeg])
}

/// Normalizes an already validated image using the caller's format policy.
pub(crate) fn normalize_image(bytes: Vec<u8>, formats: &[ImageFormat]) -> Result<Vec<u8>, UserError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| UserError::InvalidInput)?;
    if !reader
        .format()
        .is_some_and(|format| formats.contains(&format))
    {
        return Err(UserError::InvalidInput);
    }
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(MAX_AVATAR_PIXEL_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| UserError::InvalidInput)?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|n| n.checked_mul(4));
    if !pixels.is_some_and(|n| n > 0 && n <= MAX_AVATAR_PIXEL_BYTES) || decoder.total_bytes() > MAX_AVATAR_PIXEL_BYTES {
        return Err(UserError::InvalidInput);
    }
    let orientation = decoder.orientation().map_err(|_| UserError::InvalidInput)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| UserError::InvalidInput)?;
    image.apply_orientation(orientation);
    let mut png = Cursor::new(Vec::new());
    image
        .thumbnail(512, 512)
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| UserError::InvalidInput)?;
    Ok(png.into_inner())
}

fn validate_day_briefing(
    greeting: &str,
    waiting: &[DayBriefingWaiting],
    waiting_note: &str,
    moved: &[DayBriefingMoved],
    handled: &str,
) -> Result<(), UserError> {
    let valid_length = |value: &str, min: usize, max: usize| {
        let count = value.chars().count();
        count >= min && count <= max
    };
    if !valid_length(greeting, 1, 2000)
        || !valid_length(handled, 1, 4000)
        || !valid_length(waiting_note, 0, 400)
        || (waiting.is_empty() != !waiting_note.trim().is_empty())
        || waiting.len() > 20
        || moved.len() > 40
        || waiting.iter().any(|row| {
            !valid_length(&row.summary, 1, 400)
                || !valid_id(&row.project_id.0)
                || !valid_id(&row.ticket_id.0)
                || row.stage_number == 0
        })
        || moved
            .iter()
            .any(|row| !valid_length(&row.summary, 1, 400) || !valid_id(&row.project_id.0))
    {
        return Err(UserError::InvalidInput);
    }
    Ok(())
}

fn valid_id(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 128
}

fn initialize_public_id(
    state: &mut UserState,
    status: RootStatus,
    generate: impl FnOnce() -> Result<UserId, UserError>,
) -> Result<bool, UserError> {
    if state.public_id.is_some() || local_root_public_key(status).is_none() {
        return Ok(false);
    }
    state.public_id = Some(generate()?);
    Ok(true)
}

fn normalize_bill_scenes(state: &mut UserState) {
    for bill in &mut state.bills {
        if bill.scene.is_none() {
            bill.scene = Some(bill.scene());
        }
    }
}

fn public_identity(
    state: UserState,
    local_root_public_key: Option<[u8; 32]>,
    machine: MachineStatus,
) -> UserPublicIdentity {
    UserPublicIdentity {
        user_id: state.public_id,
        sonya_project_id: state.sonya_project_id,
        display_name: state.display_name,
        avatar_letter: state.avatar_letter,
        earned_bills: state.bills.into_iter().map(|bill| bill.number).collect(),
        local_root_public_key,
        machine,
    }
}

fn local_root_public_key(status: RootStatus) -> Option<[u8; 32]> {
    match status {
        RootStatus::Rootless => None,
        RootStatus::Plaintext { public_key }
        | RootStatus::Locked { public_key }
        | RootStatus::Unlocked { public_key } => Some(public_key),
    }
}

fn qualifies(kind: DecisionKind, just_do_it: bool) -> bool {
    matches!(kind, DecisionKind::Approval) || matches!(kind, DecisionKind::Override) && just_do_it
}

fn grant_first_approval(state: &mut UserState) -> Result<(), UserError> {
    let already_earned = state
        .bills
        .iter()
        .any(|bill| bill.number == BillNumber::Bill02Approval);
    let previously_unlocked = !state.unlocked_views.is_empty();
    grant(state, BillNumber::Bill02Approval, FIRST_APPROVAL_REASON)?;
    if !already_earned
        && previously_unlocked
        && let Some(bill) = state
            .bills
            .iter_mut()
            .find(|bill| bill.number == BillNumber::Bill02Approval)
    {
        bill.celebration_shown = true;
    }
    Ok(())
}

fn grant(state: &mut UserState, number: BillNumber, reason: &str) -> Result<(), UserError> {
    if state.bills.iter().any(|bill| bill.number == number) {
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
    if matches!(number.unlock(), BillUnlock::View) {
        state.unlocked_views.extend([
            ViewKey::Now,
            ViewKey::Flows,
            ViewKey::River,
            ViewKey::Context,
            ViewKey::Terrain,
        ]);
    }
    let mut bill = Bill {
        number,
        reason: reason.to_owned(),
        earned_at,
        scene: None,
        celebration_shown: false,
    };
    bill.scene = Some(bill.scene());
    state.bills.push(bill);
    Ok(())
}

/// Drives requests until the generated router closes.
pub(super) async fn run_actor(mut actor: Actor, mut reconcile: mpsc::Receiver<()>) {
    let worker = actor.spawn_personal_chain();
    loop {
        tokio::select! {
            request = actor.requests.recv() => {
                let Some(request) = request else { break };
                let off_mailbox = matches!(&request.payload, UserRequestPayload::SetPersonalValidators { .. } | UserRequestPayload::ReadPersonalValidators);
                if off_mailbox {
                    let config_dir = actor.config_dir.clone();
                    let data_dir = actor.data_dir.clone();
                    let context = actor.context.clone();
                    let enclave = actor.enclave.clone();
                    let root_signing = actor.root_signing.clone();
                    let chain_state = actor.chain_state.clone();
                    let validator_events = actor.validator_events.clone();
                    let payload = request.payload;
                    tokio::spawn(async move {
                        let (_requests, receiver) = mpsc::channel(1);
                        let (broadcasts, _events) = mpsc::channel(1);
                        let mut worker = Actor::new(config_dir, data_dir, receiver, broadcasts);
                        worker.context = context;
                        worker.enclave = enclave;
                        worker.root_signing = root_signing;
                        worker.chain_state = chain_state;
                        worker.validator_events = validator_events;
                        let result = worker.handle_message(payload).await;
                        let _ = request.reply_to.send(result);
                    });
                } else {
                    let result = actor.handle_message(request.payload).await;
                    let _ = request.reply_to.send(result);
                }
            }
            Some(()) = reconcile.recv() => {
                if let Err(error) = actor.handle_message(UserRequestPayload::GetUserState).await {
                    tracing::warn!(%error, "User gate reconciliation failed");
                }
            }
        }
    }
    if let Some(worker) = worker {
        worker.abort();
    }
}

#[cfg(test)]
mod tests;
