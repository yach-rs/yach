//! Receiver-side routine source recovery.

use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::RemoteOperationError;
use aves::flow::FlowId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use tokio::task::JoinSet;
use turso::Connection;
use tyto::{
    HookLookup, HooksLookupSourceInput, HooksManagementService, HooksTakeReceiptsInput,
    RefreshRoutineRegistrationsInput, RoutineAdmittedRegistration, TakeRoutineReceiptsInput,
};
use uuid::Uuid;

use super::delegation::client::DelegationClientError;
use super::messages::{FireProjectRoutineSourceInput, RoutineSourceFiredOutput};
use super::routine_source_activation::{RoutineSourceActivation, complete_routine_source_activation};
use super::routine_source_announce::RoutineSourceServices;
use super::routine_source_registrations::snapshot_matches;
use super::routine_sources::{
    ROUTINE_SOURCE_IDENTITY_MAX_CHARS, ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES, ROUTINE_SOURCE_PULSE_MAX_BYTES,
    ROUTINE_SOURCE_TITLE_MAX_CHARS, ROUTINE_SOURCE_URL_MAX_CHARS, RoutineMessageSummary, RoutinePullRequestSummary,
    RoutineSourceAdmissionReason as Reason, RoutineSourceClaim, RoutineSourceClaimState as ClaimState,
    RoutineSourceEventId, RoutineSourceFireOutcome as Outcome, RoutineSourceGuard, RoutineSourceIntake,
    RoutineSourceKind, RoutineSourcePulse, RoutineSourceReceipt, RoutineSourceVersion, insert_source_claim,
    list_source_projections, lock_routine_sources, pending_source_claims, tombstone_source_projection,
    update_source_claim,
};
use super::types::{ProjectError, created_at};
use crate::utils::database::open_local_db;

const PENDING_ACTIVATIONS: &str = include_str!("queries/routine_source_activation_pending.sql");

enum DispatchResult {
    Answer(RoutineSourceFiredOutput),
    PeerError(DelegationClientError),
    NotDelivered,
    Unknown,
}

fn classify(result: DispatchResult) -> ClaimState {
    match result {
        DispatchResult::Answer(output) => match output.outcome {
            Outcome::Started { execution_id } => ClaimState::Started(execution_id),
            Outcome::Busy => ClaimState::NotAdmitted(Reason::Busy),
            Outcome::NotBound => ClaimState::NotAdmitted(Reason::NotBound),
            Outcome::NotOwner => ClaimState::NotAdmitted(Reason::NotOwner),
            Outcome::StalePair => ClaimState::NotAdmitted(Reason::StalePair),
            Outcome::Invalid => ClaimState::NotAdmitted(Reason::Invalid),
            Outcome::NotAdmitted { reason } => ClaimState::NotAdmitted(reason),
        },
        DispatchResult::NotDelivered
        | DispatchResult::PeerError(DelegationClientError::Rejected(_))
        | DispatchResult::PeerError(DelegationClientError::RemoteUnavailable) => ClaimState::NotDelivered,
        DispatchResult::PeerError(DelegationClientError::Remote(error)) => match error {
            RemoteOperationError::Connect(_)
            | RemoteOperationError::IdentityMismatch { .. }
            | RemoteOperationError::Auth(_)
            | RemoteOperationError::Serialize(_)
            | RemoteOperationError::TooLarge { .. }
            | RemoteOperationError::OpenBi(_)
            | RemoteOperationError::ConnectivityDisabled => ClaimState::NotDelivered,
            _ => ClaimState::Unknown,
        },
        DispatchResult::PeerError(_) | DispatchResult::Unknown => ClaimState::Unknown,
    }
}

fn identity_ok(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.chars().count() <= limit
}

fn truncate_bytes(value: &mut String, max: usize) {
    if value.len() > max {
        let mut end = max;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
}

fn pulse(intake: &RoutineSourceIntake) -> Option<RoutineSourcePulse> {
    let event_id = match (&intake.receipt, &intake.event_id) {
        (RoutineSourceReceipt::Webhook(receipt), RoutineSourceEventId::Webhook(_)) => receipt.delivery_id.clone(),
        (RoutineSourceReceipt::Message(receipt), RoutineSourceEventId::Message { .. }) => {
            receipt.provider_message_id.clone()?
        }
        (RoutineSourceReceipt::Message(_), RoutineSourceEventId::MessageWithoutProviderId(id)) => id.to_string(),
        _ => return None,
    };
    if !identity_ok(&event_id, ROUTINE_SOURCE_IDENTITY_MAX_CHARS) {
        return None;
    }
    let mut result = match &intake.receipt {
        RoutineSourceReceipt::Webhook(receipt) => {
            if !identity_ok(&receipt.repository, ROUTINE_SOURCE_IDENTITY_MAX_CHARS)
                || !identity_ok(&receipt.pull_request_url, ROUTINE_SOURCE_URL_MAX_CHARS)
            {
                return None;
            }
            RoutineSourcePulse {
                kind: RoutineSourceKind::Webhook,
                source_id: receipt.source_id.0.to_string(),
                event_id,
                repository_identity: Some(receipt.repository.clone()),
                pull_request: Some(RoutinePullRequestSummary {
                    number: receipt.pull_request_number.into(),
                    title: receipt
                        .pull_request_title
                        .chars()
                        .take(ROUTINE_SOURCE_TITLE_MAX_CHARS)
                        .collect(),
                    url: receipt.pull_request_url.clone(),
                }),
                message: None,
            }
        }
        RoutineSourceReceipt::Message(receipt) => {
            if !identity_ok(&receipt.sender, ROUTINE_SOURCE_IDENTITY_MAX_CHARS)
                || receipt
                    .channel
                    .as_ref()
                    .is_some_and(|s| !identity_ok(s, ROUTINE_SOURCE_IDENTITY_MAX_CHARS))
                || receipt
                    .provider_message_id
                    .as_ref()
                    .is_some_and(|s| !identity_ok(s, ROUTINE_SOURCE_IDENTITY_MAX_CHARS))
            {
                return None;
            }
            let mut body = receipt.body.clone();
            truncate_bytes(&mut body, ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES);
            RoutineSourcePulse {
                kind: RoutineSourceKind::TytoMessage,
                source_id: receipt.connection_id.0.to_string(),
                event_id,
                repository_identity: None,
                pull_request: None,
                message: Some(RoutineMessageSummary {
                    channel: receipt.channel.clone(),
                    sender: receipt.sender.clone(),
                    message_id: receipt.provider_message_id.clone(),
                    body,
                }),
            }
        }
    };
    if result
        .pull_request
        .as_ref()
        .is_some_and(|pr| pr.title.is_empty())
    {
        return None;
    }
    while serde_json::to_vec(&result).ok()?.len() > ROUTINE_SOURCE_PULSE_MAX_BYTES {
        let body = &mut result.message.as_mut()?.body;
        if body.is_empty() {
            return None;
        }
        let next = body.len() / 2;
        truncate_bytes(body, next);
    }
    Some(result)
}

#[async_trait::async_trait]
trait DispatchCalls: Send + Sync {
    async fn local(&self, input: FireProjectRoutineSourceInput) -> Result<RoutineSourceFiredOutput, ProjectError>;
    async fn remote(
        &self,
        owner: MachineIssuerId,
        input: serde_json::Value,
    ) -> Result<RoutineSourceFiredOutput, DelegationClientError>;
}

#[async_trait::async_trait]
impl DispatchCalls for RoutineSourceServices {
    async fn local(&self, input: FireProjectRoutineSourceInput) -> Result<RoutineSourceFiredOutput, ProjectError> {
        super::routine_source_fire::fire_routine_source(self, input).await
    }
    async fn remote(
        &self,
        owner: MachineIssuerId,
        input: serde_json::Value,
    ) -> Result<RoutineSourceFiredOutput, DelegationClientError> {
        let peer = self
            .peer
            .as_ref()
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        peer.call(owner, "fireProjectRoutineSource", input).await
    }
}

async fn dispatch(
    calls: &impl DispatchCalls,
    local: &MachineIssuerId,
    owner: MachineIssuerId,
    input: FireProjectRoutineSourceInput,
) -> ClaimState {
    let result = if &owner == local {
        match calls.local(input).await {
            Ok(output) => DispatchResult::Answer(output),
            Err(_) => DispatchResult::Unknown,
        }
    } else {
        match serde_json::to_value(input) {
            Err(_) => DispatchResult::NotDelivered,
            Ok(input) => match tokio::time::timeout(Duration::from_secs(60), calls.remote(owner, input)).await {
                Ok(Ok(output)) => DispatchResult::Answer(output),
                Ok(Err(error)) => DispatchResult::PeerError(error),
                Err(_) => DispatchResult::Unknown,
            },
        }
    };
    classify(result)
}

async fn recover_claims(services: &RoutineSourceServices) -> Result<(), ProjectError> {
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let guard = lock_routine_sources().await;
    for claim in pending_source_claims(&guard, &connection).await? {
        update_source_claim(&guard, &connection, &claim, &ClaimState::Unknown, created_at()?).await?;
    }
    Ok(())
}

struct ClaimedDispatch {
    claim: RoutineSourceClaim,
    owner: MachineIssuerId,
    input: FireProjectRoutineSourceInput,
}

async fn prepare_batch(
    services: &RoutineSourceServices,
    local: &MachineIssuerId,
    batch: Vec<RoutineSourceIntake>,
) -> Result<Vec<ClaimedDispatch>, ProjectError> {
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let guard = lock_routine_sources().await;
    let admissions: Option<Vec<RoutineAdmittedRegistration>> = if batch
        .iter()
        .any(|item| matches!(item.receipt, RoutineSourceReceipt::Message(_)))
    {
        match services.messaging.get() {
            Some(service) => match service
                .refresh_routine_registrations(RefreshRoutineRegistrationsInput {})
                .await
            {
                Ok(output) => Some(output.report.admitted),
                Err(_) => {
                    tracing::warn!("Routine message admission lookup failed");
                    None
                }
            },
            None => {
                tracing::warn!("Routine message admission service unavailable");
                None
            }
        }
    } else {
        None
    };
    let hooks = services.hooks.get();
    Ok(prepare_batch_inner(
        &connection,
        &guard,
        hooks.as_deref(),
        admissions.as_deref(),
        local,
        batch,
    )
    .await)
}

async fn prepare_batch_inner(
    connection: &Connection,
    guard: &RoutineSourceGuard,
    hooks: Option<&dyn HooksManagementService>,
    admissions: Option<&[RoutineAdmittedRegistration]>,
    local: &MachineIssuerId,
    batch: Vec<RoutineSourceIntake>,
) -> Vec<ClaimedDispatch> {
    let machine = local.to_string();
    let mut claimed = Vec::new();
    for item in batch {
        let (kind, source, routine) = match &item.receipt {
            RoutineSourceReceipt::Webhook(receipt) => {
                (RoutineSourceKind::Webhook, receipt.source_id.0.to_string(), None)
            }
            RoutineSourceReceipt::Message(receipt) => {
                let Ok(id) = Uuid::parse_str(&receipt.routine_id) else {
                    tracing::warn!("Routine message identity invalid");
                    continue;
                };
                (
                    RoutineSourceKind::TytoMessage,
                    receipt.connection_id.0.to_string(),
                    Some(FlowId(id)),
                )
            }
        };
        let projections = match list_source_projections(
            guard,
            connection,
            Some(kind),
            Some(&machine),
            Some(&source),
            routine,
        )
        .await
        {
            Ok(projections) => projections,
            Err(_) => {
                tracing::warn!(source_id = %source, "Routine source projection lookup failed");
                continue;
            }
        };
        let fresh = match (&item.receipt, item.version) {
            (RoutineSourceReceipt::Webhook(receipt), RoutineSourceVersion::Webhook(version)) => match hooks {
                Some(hooks) => match hooks
                    .lookup_source(HooksLookupSourceInput { id: receipt.source_id })
                    .await
                {
                    Ok(output) => match output.lookup {
                        HookLookup::Found {
                            available,
                            version: current,
                        } => available && current == version,
                        HookLookup::UnknownSource => {
                            for projection in &projections {
                                if tombstone_source_projection(
                                    guard,
                                    connection,
                                    kind,
                                    &machine,
                                    &source,
                                    projection.routine_id,
                                )
                                .await
                                .is_err()
                                {
                                    tracing::warn!(source_id = %source, "Routine source tombstone failed");
                                }
                            }
                            false
                        }
                    },
                    Err(_) => {
                        tracing::warn!(source_id = %source, "Routine webhook lookup failed");
                        false
                    }
                },
                None => {
                    tracing::warn!(source_id = %source, "Routine webhook lookup unavailable");
                    false
                }
            },
            (RoutineSourceReceipt::Message(receipt), RoutineSourceVersion::MessageSnapshot(version)) => admissions
                .is_some_and(|items| {
                    items.iter().any(|admission| {
                        admission.routine_id == receipt.routine_id
                            && admission.snapshot_id.0 == version
                            && admission.snapshot.connection_id == receipt.connection_id
                    })
                }),
            _ => false,
        };
        if !fresh {
            tracing::warn!(source_id = %source, "Routine source receipt is not current");
            continue;
        }
        let Some(pulse) = pulse(&item) else {
            tracing::warn!(source_id = %source, "Routine source pulse exceeds bounds");
            continue;
        };
        for projection in projections {
            if let (RoutineSourceReceipt::Message(receipt), RoutineSourceVersion::MessageSnapshot(version)) =
                (&item.receipt, item.version)
                && !admissions.is_some_and(|items| {
                    items.iter().any(|admission| {
                        admission.routine_id == receipt.routine_id
                            && admission.snapshot_id.0 == version
                            && snapshot_matches(&projection, &admission.snapshot)
                    })
                })
            {
                continue;
            }
            let now = match created_at() {
                Ok(now) => now,
                Err(_) => {
                    tracing::warn!(source_id = %source, "Routine claim clock failed");
                    continue;
                }
            };
            let claim = RoutineSourceClaim {
                kind,
                receiving_machine: machine.clone(),
                source_id: source.clone(),
                event_id: item.event_id.clone(),
                routine_id: projection.routine_id,
            };
            match insert_source_claim(guard, connection, &claim, now).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    tracing::warn!(source_id = %source, "Routine claim insertion failed");
                    continue;
                }
            }
            let input = FireProjectRoutineSourceInput {
                requester: local.clone(),
                routine_id: projection.routine_id,
                source_id: source.clone(),
                event_id: pulse.event_id.clone(),
                pair: projection.high_water,
                pulse: pulse.clone(),
            };
            claimed.push(ClaimedDispatch {
                claim,
                owner: projection.owner,
                input,
            });
        }
    }
    claimed
}

async fn settle_dispatch(services: RoutineSourceServices, local: MachineIssuerId, work: ClaimedDispatch) {
    let state = dispatch(&services, &local, work.owner, work.input).await;
    let result = async {
        let db = open_local_db(&services.config_dir).await?;
        let connection = connect_database(&db).await?;
        let guard = lock_routine_sources().await;
        update_source_claim(&guard, &connection, &work.claim, &state, created_at()?).await?;
        Ok::<(), ProjectError>(())
    }
    .await;
    if result.is_err() {
        tracing::warn!(routine_id = %work.claim.routine_id, source_id = %work.claim.source_id, "Routine claim settlement failed");
    }
}

async fn wait_for_receipts() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

/// Recover interrupted claims and consume source receipts after the domain starts.
pub(super) async fn run_dispatcher(services: RoutineSourceServices, mut stop: tokio::sync::watch::Receiver<bool>) {
    let mut tasks = JoinSet::new();
    tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => {},
        _ = dispatch_loop(services, &mut tasks) => {},
    }
    // Pending claims remain durable; startup recovery marks them unknown without re-firing.
    tasks.shutdown().await;
}

async fn dispatch_loop(services: RoutineSourceServices, tasks: &mut JoinSet<()>) {
    let mut recovery_failed = false;
    while recover_claims(&services).await.is_err() {
        if !recovery_failed {
            tracing::warn!("Routine claim recovery deferred");
            recovery_failed = true;
        }
        wait_for_receipts().await;
    }
    let mut hook_failed = false;
    let mut message_failed = false;
    loop {
        while tasks.try_join_next().is_some() {}
        let local = match dispatch_read_machine_status(&services.context, ReadMachineStatusInput {}).await {
            Ok(status) => status.status.transport_identity,
            Err(_) => {
                wait_for_receipts().await;
                continue;
            }
        };
        let mut batch = Vec::new();
        match (services.hooks.get(), services.messaging.get()) {
            (Some(hooks), Some(messaging)) => {
                let (hooks, messages) =
                    super::routine_sources::take_routine_source_batch(hooks.as_ref(), messaging.as_ref(), 100).await;
                match hooks {
                    Ok(items) => {
                        hook_failed = false;
                        batch.extend(items);
                    }
                    Err(_) => {
                        if !hook_failed {
                            tracing::warn!("Routine webhook intake failed");
                            hook_failed = true;
                        }
                    }
                }
                match messages {
                    Ok(items) => {
                        message_failed = false;
                        batch.extend(items);
                    }
                    Err(_) => {
                        if !message_failed {
                            tracing::warn!("Routine message intake failed");
                            message_failed = true;
                        }
                    }
                }
            }
            (hooks, messaging) => {
                if let Some(hooks) = hooks {
                    match hooks
                        .take_receipts(HooksTakeReceiptsInput { count: 100 })
                        .await
                    {
                        Ok(output) => {
                            hook_failed = false;
                            batch.extend(output.receipts.into_iter().map(Into::into));
                        }
                        Err(_) => {
                            if !hook_failed {
                                tracing::warn!("Routine webhook intake failed");
                                hook_failed = true;
                            }
                        }
                    }
                }
                if let Some(messaging) = messaging {
                    match messaging
                        .take_routine_receipts(TakeRoutineReceiptsInput { count: 100 })
                        .await
                    {
                        Ok(output) => {
                            message_failed = false;
                            batch.extend(output.receipts.into_iter().map(Into::into));
                        }
                        Err(_) => {
                            if !message_failed {
                                tracing::warn!("Routine message intake failed");
                                message_failed = true;
                            }
                        }
                    }
                }
            }
        }
        if batch.is_empty() {
            wait_for_receipts().await;
            continue;
        }
        match prepare_batch(&services, &local, batch).await {
            Ok(work) => {
                for item in work {
                    while tasks.len() >= 32 {
                        tasks.join_next().await;
                    }
                    tasks.spawn(settle_dispatch(services.clone(), local.clone(), item));
                }
            }
            Err(_) => tracing::warn!("Routine source batch preparation failed"),
        }
    }
}

/// Retry each locally owned unfinished source activation independently.
pub(super) async fn retry_pending_routine_source_work(services: &RoutineSourceServices) -> Result<(), ProjectError> {
    let machine = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity
        .to_string();
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(PENDING_ACTIVATIONS, (machine,)).await?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await? {
        let id = row.get::<String>(1)?;
        match Uuid::parse_str(&id) {
            Ok(id) => pending.push((row.get::<String>(0)?, FlowId(id))),
            Err(_) => tracing::warn!("Invalid pending routine source identity"),
        }
    }
    drop(rows);
    for (project, routine) in pending {
        match complete_routine_source_activation(services, &project, routine).await {
            Ok(RoutineSourceActivation::Refused(reason)) => {
                tracing::warn!(routine_id = %routine, ?reason, "Routine source activation refused");
            }
            Err(_) => tracing::warn!(routine_id = %routine, "Routine source activation deferred"),
            Ok(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::routine_sources::{
        RoutineSourcePair, RoutineSourceProjection, RoutineSourceSelector, load_source_projection,
        save_source_projection,
    };
    use super::*;
    use aves::bus::RemoteOperationRejection;
    use aves::flow::FlowExecutionId;
    use aves::utils::uuid::SpectaUuid;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;
    use tyto::{HookEventKind, HookReceipt, HooksError, ListenerType, RoutineFilterSnapshot, RoutineReceipt};

    type HookFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, HooksError>> + Send + 'a>>;

    macro_rules! unused_hook {
        ($method:ident, $input:ty, $output:ty) => {
            fn $method<'a, 'b>(&'a self, _: $input) -> HookFuture<'b, $output>
            where
                'a: 'b,
                Self: 'b,
            {
                Box::pin(async { Err(HooksError::ServerStopped) })
            }
        };
    }

    struct Hooks(HookLookup);
    impl HooksManagementService for Hooks {
        unused_hook!(list_sources, tyto::HooksListSourcesInput, tyto::HooksSourcesOutput);
        unused_hook!(create_source, tyto::HooksCreateSourceInput, tyto::HooksSourceOutput);
        unused_hook!(edit_source, tyto::HooksEditSourceInput, tyto::HooksSourceOutput);
        unused_hook!(enable_source, tyto::HooksEnableSourceInput, tyto::HooksSuccessOutput);
        unused_hook!(disable_source, tyto::HooksDisableSourceInput, tyto::HooksSuccessOutput);
        unused_hook!(delete_source, tyto::HooksDeleteSourceInput, tyto::HooksSuccessOutput);
        unused_hook!(read_endpoint, tyto::HooksReadEndpointInput, tyto::HooksEndpointOutput);
        unused_hook!(set_endpoint, tyto::HooksSetEndpointInput, tyto::HooksSuccessOutput);
        unused_hook!(clear_endpoint, tyto::HooksClearEndpointInput, tyto::HooksSuccessOutput);
        unused_hook!(
            discover_sources,
            tyto::HooksDiscoverSourcesInput,
            tyto::HooksDiscoveryOutput
        );
        unused_hook!(take_receipts, tyto::HooksTakeReceiptsInput, tyto::HooksReceiptsOutput);
        fn lookup_source<'a, 'b>(&'a self, _: HooksLookupSourceInput) -> HookFuture<'b, tyto::HooksLookupOutput>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move { Ok(tyto::HooksLookupOutput { lookup: self.0.clone() }) })
        }
    }

    fn machine(byte: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[byte; 32]).public())
    }

    async fn database() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        (dir, connection)
    }

    async fn projection(
        connection: &Connection,
        guard: &RoutineSourceGuard,
        local: &MachineIssuerId,
        kind: RoutineSourceKind,
        source: Uuid,
        routine: FlowId,
    ) {
        let machine = local.to_string();
        let source = source.to_string();
        let filter = match kind {
            RoutineSourceKind::Webhook => RoutineSourceSelector::Webhook {
                receiving_machine: machine.clone(),
                source_id: source.clone(),
            },
            RoutineSourceKind::TytoMessage => RoutineSourceSelector::TytoMessage {
                receiving_machine: machine.clone(),
                connection_id: source.clone(),
                allowed_senders: vec!["sender".into()],
                channels: None,
            },
        };
        save_source_projection(
            guard,
            connection,
            &RoutineSourceProjection {
                kind,
                receiving_machine: machine,
                source_id: source,
                routine_id: routine,
                filter,
                owner: local.clone(),
                definition_revision: 1,
                high_water: RoutineSourcePair {
                    generation: 1,
                    revision: 1,
                },
                live: true,
                cutover_pending_owner: None,
                cutover_origin_owner: None,
            },
        )
        .await
        .unwrap();
    }

    fn webhook(source: Uuid, event: &str, version: u32) -> RoutineSourceIntake {
        HookReceipt {
            source_id: SpectaUuid(source),
            source_version: version,
            delivery_id: event.into(),
            event_kind: HookEventKind::PullRequestOpened,
            repository: "repo".into(),
            pull_request_number: 1,
            pull_request_title: "title".into(),
            pull_request_url: "url".into(),
        }
        .into()
    }

    fn admitted_message(
        routine: FlowId,
        source: Uuid,
        snapshot: Uuid,
    ) -> (RoutineSourceIntake, RoutineAdmittedRegistration) {
        let intake = RoutineReceipt {
            routine_id: routine.to_string(),
            snapshot_id: SpectaUuid(snapshot),
            connection_id: SpectaUuid(source),
            channel: Some("channel".into()),
            sender: "sender".into(),
            provider_message_id: Some("message".into()),
            body: "body".into(),
        }
        .into();
        let admission = RoutineAdmittedRegistration {
            routine_id: routine.to_string(),
            snapshot_id: SpectaUuid(snapshot),
            snapshot: RoutineFilterSnapshot {
                connection_id: SpectaUuid(source),
                provider: ListenerType::Telegram,
                subscribed_channels: None,
                allowed_senders: vec!["sender".into()],
            },
        };
        (intake, admission)
    }

    async fn claim_count(connection: &Connection) -> i64 {
        let mut rows = connection
            .query("SELECT count(*) FROM routine_source_claims", ())
            .await
            .unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    #[tokio::test]
    async fn failed_insert_preserves_prior_and_later_claims() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        projection(
            &db,
            &guard,
            &local,
            RoutineSourceKind::Webhook,
            source,
            FlowId(Uuid::new_v4()),
        )
        .await;
        db.execute_batch("CREATE TRIGGER reject_one BEFORE INSERT ON routine_source_claims WHEN NEW.event_id LIKE '%fail%' BEGIN SELECT RAISE(ABORT, 'failure'); END;").await.unwrap();
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let work = prepare_batch_inner(
            &db,
            &guard,
            Some(&hooks),
            None,
            &local,
            vec![
                webhook(source, "before", 1),
                webhook(source, "fail", 1),
                webhook(source, "after", 1),
            ],
        )
        .await;
        assert_eq!(work.len(), 2);
        assert_eq!(claim_count(&db).await, 2);
        assert_ne!(work[0].input.event_id, work[1].input.event_id);
    }

    #[tokio::test]
    async fn stale_and_unavailable_receipts_never_claim() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        let connection = Uuid::new_v4();
        let routine = FlowId(Uuid::new_v4());
        projection(
            &db,
            &guard,
            &local,
            RoutineSourceKind::Webhook,
            source,
            FlowId(Uuid::new_v4()),
        )
        .await;
        projection(&db, &guard, &local, RoutineSourceKind::TytoMessage, connection, routine).await;
        let (message, admission) = admitted_message(routine, connection, Uuid::new_v4());
        let stale_admission = RoutineAdmittedRegistration {
            snapshot_id: SpectaUuid(Uuid::new_v4()),
            ..admission
        };
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 2,
        });
        let result = prepare_batch_inner(
            &db,
            &guard,
            Some(&hooks),
            Some(&[stale_admission]),
            &local,
            vec![webhook(source, "old", 1), message],
        )
        .await;
        assert!(result.is_empty());
        let hooks = Hooks(HookLookup::Found {
            available: false,
            version: 1,
        });
        assert!(
            prepare_batch_inner(&db, &guard, Some(&hooks), None, &local, vec![webhook(source, "off", 1)])
                .await
                .is_empty()
        );
        assert_eq!(claim_count(&db).await, 0);
    }

    #[tokio::test]
    async fn unknown_webhook_releases_all_bindings() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        let routines = [FlowId(Uuid::new_v4()), FlowId(Uuid::new_v4())];
        for routine in routines {
            projection(&db, &guard, &local, RoutineSourceKind::Webhook, source, routine).await;
        }
        let hooks = Hooks(HookLookup::UnknownSource);
        assert!(
            prepare_batch_inner(
                &db,
                &guard,
                Some(&hooks),
                None,
                &local,
                vec![webhook(source, "event", 1)]
            )
            .await
            .is_empty()
        );
        for routine in routines {
            let row = load_source_projection(
                &guard,
                &db,
                RoutineSourceKind::Webhook,
                &local.to_string(),
                &source.to_string(),
                routine,
            )
            .await
            .unwrap()
            .unwrap();
            assert!(!row.live);
            assert_eq!(
                row.high_water,
                RoutineSourcePair {
                    generation: 1,
                    revision: 1
                }
            );
        }
        assert_eq!(claim_count(&db).await, 0);
    }

    #[tokio::test]
    async fn webhook_fans_out_message_is_scoped_and_duplicates_are_ignored() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        let connection = Uuid::new_v4();
        let routines = [FlowId(Uuid::new_v4()), FlowId(Uuid::new_v4())];
        for routine in routines {
            projection(&db, &guard, &local, RoutineSourceKind::Webhook, source, routine).await;
            projection(&db, &guard, &local, RoutineSourceKind::TytoMessage, connection, routine).await;
        }
        let (message, admission) = admitted_message(routines[0], connection, Uuid::new_v4());
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let work = prepare_batch_inner(
            &db,
            &guard,
            Some(&hooks),
            Some(&[admission]),
            &local,
            vec![webhook(source, "event", 1), webhook(source, "event", 1), message],
        )
        .await;
        assert_eq!(work.len(), 3);
        assert_eq!(
            work.iter()
                .filter(|item| item.claim.kind == RoutineSourceKind::Webhook)
                .count(),
            2
        );
        let message_work = work
            .iter()
            .find(|item| item.claim.kind == RoutineSourceKind::TytoMessage)
            .unwrap();
        assert_eq!(message_work.claim.routine_id, routines[0]);
        assert_eq!(message_work.input.pulse.event_id, "message");
        assert!(
            work.iter()
                .filter(|item| item.claim.kind == RoutineSourceKind::Webhook)
                .all(|item| item.input.pulse.event_id == "event")
        );
        assert_eq!(claim_count(&db).await, 3);
    }

    #[tokio::test]
    async fn message_identity_fields_are_bounded_independently_and_claims_are_channel_scoped() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let connection = Uuid::new_v4();
        let routine = FlowId(Uuid::new_v4());
        projection(&db, &guard, &local, RoutineSourceKind::TytoMessage, connection, routine).await;
        let (intake, admission) = admitted_message(routine, connection, Uuid::new_v4());
        let RoutineSourceReceipt::Message(mut receipt) = intake.receipt else {
            unreachable!()
        };
        let id = "i".repeat(240);
        receipt.provider_message_id = Some(id.clone());
        receipt.channel = Some("c".repeat(240));
        let first = RoutineSourceIntake::from(receipt.clone());
        let duplicate = RoutineSourceIntake::from(receipt.clone());
        receipt.channel = Some("d".repeat(240));
        let second = RoutineSourceIntake::from(receipt.clone());
        receipt.channel = Some("x".repeat(ROUTINE_SOURCE_IDENTITY_MAX_CHARS + 1));
        let invalid = RoutineSourceIntake::from(receipt.clone());
        receipt.channel = None;
        receipt.provider_message_id = None;
        let anonymous = RoutineSourceIntake::from(receipt);
        let anonymous_id = pulse(&anonymous).unwrap().event_id;
        assert!(Uuid::parse_str(&anonymous_id).is_ok());
        let work = prepare_batch_inner(
            &db,
            &guard,
            None,
            Some(&[admission]),
            &local,
            vec![first, duplicate, second, invalid, anonymous],
        )
        .await;
        assert_eq!(work.len(), 3);
        assert_eq!(claim_count(&db).await, 3);
        assert_eq!(work[0].input.event_id, id);
        assert_eq!(work[1].input.event_id, id);
        assert_eq!(work[2].input.event_id, anonymous_id);
    }

    #[tokio::test]
    async fn message_receipt_cannot_use_another_routines_registration() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let connection = Uuid::new_v4();
        let first = FlowId(Uuid::new_v4());
        let second = FlowId(Uuid::new_v4());
        for routine in [first, second] {
            projection(&db, &guard, &local, RoutineSourceKind::TytoMessage, connection, routine).await;
        }
        let snapshot = Uuid::new_v4();
        let (first_receipt, first_admission) = admitted_message(first, connection, snapshot);
        let (second_receipt, mut second_admission) = admitted_message(second, connection, Uuid::new_v4());
        second_admission.snapshot.allowed_senders = vec!["other".into()];

        let work = prepare_batch_inner(
            &db,
            &guard,
            None,
            Some(&[second_admission]),
            &local,
            vec![first_receipt],
        )
        .await;
        assert!(work.is_empty());
        assert_eq!(claim_count(&db).await, 0);

        let work = prepare_batch_inner(
            &db,
            &guard,
            None,
            Some(&[first_admission]),
            &local,
            vec![admitted_message(first, connection, snapshot).0, second_receipt],
        )
        .await;
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].claim.routine_id, first);
        assert_eq!(claim_count(&db).await, 1);
    }

    #[tokio::test]
    async fn mismatched_snapshot_filter_never_claims() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let connection = Uuid::new_v4();
        let routine = FlowId(Uuid::new_v4());
        projection(&db, &guard, &local, RoutineSourceKind::TytoMessage, connection, routine).await;
        let (receipt, mut admission) = admitted_message(routine, connection, Uuid::new_v4());
        admission.snapshot.allowed_senders = vec!["other".into()];
        assert!(
            prepare_batch_inner(&db, &guard, None, Some(&[admission]), &local, vec![receipt])
                .await
                .is_empty()
        );
        assert_eq!(claim_count(&db).await, 0);
    }

    struct FakeCalls {
        calls: Mutex<Vec<(Option<MachineIssuerId>, FireProjectRoutineSourceInput)>>,
        outcome: Outcome,
    }
    impl FakeCalls {
        fn new(outcome: Outcome) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                outcome,
            }
        }
    }
    #[async_trait::async_trait]
    impl DispatchCalls for FakeCalls {
        async fn local(&self, input: FireProjectRoutineSourceInput) -> Result<RoutineSourceFiredOutput, ProjectError> {
            self.calls.lock().unwrap().push((None, input));
            Ok(RoutineSourceFiredOutput {
                outcome: self.outcome.clone(),
            })
        }
        async fn remote(
            &self,
            owner: MachineIssuerId,
            input: serde_json::Value,
        ) -> Result<RoutineSourceFiredOutput, DelegationClientError> {
            self.calls
                .lock()
                .unwrap()
                .push((Some(owner), serde_json::from_value(input).unwrap()));
            Ok(RoutineSourceFiredOutput {
                outcome: self.outcome.clone(),
            })
        }
    }

    fn fire_input(requester: MachineIssuerId) -> FireProjectRoutineSourceInput {
        let pulse = pulse(&webhook(Uuid::new_v4(), "event", 1)).unwrap();
        FireProjectRoutineSourceInput {
            requester,
            routine_id: FlowId(Uuid::new_v4()),
            source_id: pulse.source_id.clone(),
            event_id: pulse.event_id.clone(),
            pair: RoutineSourcePair {
                generation: 1,
                revision: 1,
            },
            pulse,
        }
    }

    #[tokio::test]
    async fn dispatch_calls_only_the_pinned_owner_once() {
        let local = machine(1);
        let remote = machine(2);
        let fake = FakeCalls::new(Outcome::NotOwner);
        assert!(matches!(
            dispatch(&fake, &local, local.clone(), fire_input(local.clone())).await,
            ClaimState::NotAdmitted(Reason::NotOwner)
        ));
        assert_eq!(fake.calls.lock().unwrap().len(), 1);
        assert!(fake.calls.lock().unwrap()[0].0.is_none());
        fake.calls.lock().unwrap().clear();
        assert!(matches!(
            dispatch(&fake, &local, remote.clone(), fire_input(local.clone())).await,
            ClaimState::NotAdmitted(Reason::NotOwner)
        ));
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.as_ref(), Some(&remote));
    }

    #[tokio::test]
    async fn remote_receipts_start_on_pinned_owner_and_settle_locally() {
        use super::super::routine_sources::test_support::load_source_claim;
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let owner = machine(2);
        let hook = Uuid::new_v4();
        let connection = Uuid::new_v4();
        let routines = [FlowId(Uuid::new_v4()), FlowId(Uuid::new_v4())];
        for (kind, source, routine) in [
            (RoutineSourceKind::Webhook, hook, routines[0]),
            (RoutineSourceKind::TytoMessage, connection, routines[1]),
        ] {
            projection(&db, &guard, &local, kind, source, routine).await;
            let mut row = load_source_projection(&guard, &db, kind, &local.to_string(), &source.to_string(), routine)
                .await
                .unwrap()
                .unwrap();
            row.owner = owner.clone();
            save_source_projection(&guard, &db, &row).await.unwrap();
        }
        let (message, admission) = admitted_message(routines[1], connection, Uuid::new_v4());
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let work = prepare_batch_inner(
            &db,
            &guard,
            Some(&hooks),
            Some(&[admission]),
            &local,
            vec![webhook(hook, "remote", 1), message],
        )
        .await;
        assert_eq!(work.len(), 2);
        let execution = FlowExecutionId(Uuid::new_v4());
        let fake = FakeCalls::new(Outcome::Started {
            execution_id: execution,
        });
        for item in work {
            let state = dispatch(&fake, &local, item.owner, item.input).await;
            assert!(matches!(state, ClaimState::Started(id) if id == execution));
            assert!(
                update_source_claim(&guard, &db, &item.claim, &state, 10)
                    .await
                    .unwrap()
            );
            let stored = load_source_claim(&guard, &db, &item.claim)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.claim.receiving_machine, local.to_string());
            assert!(matches!(stored.state, ClaimState::Started(id) if id == execution));
        }
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (target, input) in calls.iter() {
            assert_eq!(target.as_ref(), Some(&owner));
            assert_eq!(input.requester, local);
            assert_eq!(
                input.pair,
                RoutineSourcePair {
                    generation: 1,
                    revision: 1
                }
            );
            assert!(routines.contains(&input.routine_id));
        }
    }

    #[tokio::test]
    async fn admitted_message_without_projection_never_claims() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let (message, admission) = admitted_message(FlowId(Uuid::new_v4()), Uuid::new_v4(), Uuid::new_v4());
        let work = prepare_batch_inner(&db, &guard, None, Some(&[admission]), &machine(1), vec![message]).await;
        assert!(work.is_empty());
        assert_eq!(claim_count(&db).await, 0);
    }

    #[tokio::test]
    async fn concurrent_delivery_creates_one_claim() {
        let (dir, db) = database().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        {
            let guard = lock_routine_sources().await;
            projection(
                &db,
                &guard,
                &local,
                RoutineSourceKind::Webhook,
                source,
                FlowId(Uuid::new_v4()),
            )
            .await;
        }
        let task = || {
            let path = dir.path().to_owned();
            let local = local.clone();
            tokio::spawn(async move {
                let db = open_local_db(&path).await.unwrap();
                let connection = connect_database(&db).await.unwrap();
                let guard = lock_routine_sources().await;
                let hooks = Hooks(HookLookup::Found {
                    available: true,
                    version: 1,
                });
                prepare_batch_inner(
                    &connection,
                    &guard,
                    Some(&hooks),
                    None,
                    &local,
                    vec![webhook(source, "same", 1)],
                )
                .await
                .len()
            })
        };
        let (a, b) = tokio::join!(task(), task());
        assert_eq!(a.unwrap() + b.unwrap(), 1);
        assert_eq!(claim_count(&db).await, 1);
    }

    struct UnavailableMessaging;
    macro_rules! unavailable_message {
        ($method:ident, $input:ty, $output:ty) => {
            fn $method<'a, 'b>(
                &'a self,
                _: $input,
            ) -> Pin<Box<dyn Future<Output = Result<$output, tyto::MessagingError>> + Send + 'b>>
            where
                'a: 'b,
                Self: 'b,
            {
                Box::pin(async {
                    Err(tyto::MessagingError::BusDispatch {
                        message: "unavailable".into(),
                    })
                })
            }
        };
    }
    impl tyto::MessagingRoutineService for UnavailableMessaging {
        unavailable_message!(
            add_routine_registration,
            tyto::AddRoutineRegistrationInput,
            tyto::RoutineRegistrationAddedOutput
        );
        unavailable_message!(
            update_routine_registration,
            tyto::UpdateRoutineRegistrationInput,
            tyto::RoutineRegistrationUpdatedOutput
        );
        unavailable_message!(
            remove_routine_registration,
            tyto::RemoveRoutineRegistrationInput,
            tyto::RoutineRegistrationRemovedOutput
        );
        unavailable_message!(
            refresh_routine_registrations,
            tyto::RefreshRoutineRegistrationsInput,
            tyto::RoutineRegistrationsRefreshedOutput
        );
        unavailable_message!(
            take_routine_receipts,
            tyto::TakeRoutineReceiptsInput,
            tyto::RoutineReceiptsTakenOutput
        );
    }
    struct UnavailableFlow;
    #[async_trait::async_trait]
    impl aves::flow::FlowTriggerSourceService for UnavailableFlow {
        async fn list_source_triggers(
            &self,
            _: aves::flow::ListSourceTriggersInput,
        ) -> Result<aves::flow::SourceTriggersListedOutput, aves::flow::FlowError> {
            Err(aves::flow::FlowError::TriggerNotFound)
        }
        async fn fire_source_trigger(
            &self,
            _: aves::flow::FireSourceTriggerInput,
        ) -> Result<aves::flow::StartedOutput, aves::flow::FlowError> {
            Err(aves::flow::FlowError::TriggerNotFound)
        }
    }

    #[tokio::test]
    async fn restart_marks_pending_unknown_across_owner_change() {
        use super::super::routine_sources::test_support::load_source_claim;
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::runtime::ServiceReader;
        use aves::utils::test_support::MockBus;
        use std::sync::Arc;
        let (dir, db) = database().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        let routine = FlowId(Uuid::new_v4());
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let claim = {
            let guard = lock_routine_sources().await;
            projection(&db, &guard, &local, RoutineSourceKind::Webhook, source, routine).await;
            let mut work = prepare_batch_inner(
                &db,
                &guard,
                Some(&hooks),
                None,
                &local,
                vec![webhook(source, "pending", 1)],
            )
            .await;
            assert_eq!(work.len(), 1);
            let claim = work.pop().unwrap().claim;
            let mut row = load_source_projection(
                &guard,
                &db,
                RoutineSourceKind::Webhook,
                &local.to_string(),
                &source.to_string(),
                routine,
            )
            .await
            .unwrap()
            .unwrap();
            row.owner = machine(3);
            row.high_water = RoutineSourcePair {
                generation: 2,
                revision: 1,
            };
            save_source_projection(&guard, &db, &row).await.unwrap();
            claim
        };
        let (sender, _bus) = MockBus::new(4);
        let services = RoutineSourceServices {
            config_dir: dir.path().to_owned(),
            context: BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
            peer: None,
            hooks: ServiceReader::from_published_test_service(
                Arc::new(Hooks(HookLookup::UnknownSource)) as Arc<dyn tyto::HooksManagementService>
            ),
            messaging: ServiceReader::from_published_test_service(
                Arc::new(UnavailableMessaging) as Arc<dyn tyto::MessagingRoutineService>
            ),
            flow_triggers: ServiceReader::from_published_test_service(
                Arc::new(UnavailableFlow) as Arc<dyn aves::flow::FlowTriggerSourceService>
            ),
        };
        recover_claims(&services).await.unwrap();
        let guard = lock_routine_sources().await;
        let stored = load_source_claim(&guard, &db, &claim)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(stored.state, ClaimState::Unknown));
        let redelivery = prepare_batch_inner(
            &db,
            &guard,
            Some(&hooks),
            None,
            &local,
            vec![webhook(source, "pending", 1)],
        )
        .await;
        assert!(redelivery.is_empty());
        assert_eq!(claim_count(&db).await, 1);
    }

    #[tokio::test]
    async fn definitive_non_starts_rearm_but_unknown_and_started_do_not() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        projection(
            &db,
            &guard,
            &local,
            RoutineSourceKind::Webhook,
            source,
            FlowId(Uuid::new_v4()),
        )
        .await;
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let cases = [
            ("busy", ClaimState::NotAdmitted(Reason::Busy), true),
            ("undelivered", ClaimState::NotDelivered, true),
            ("unknown", ClaimState::Unknown, false),
            ("started", ClaimState::Started(FlowExecutionId(Uuid::new_v4())), false),
        ];
        for (event, state, rearmed) in cases {
            let mut work =
                prepare_batch_inner(&db, &guard, Some(&hooks), None, &local, vec![webhook(source, event, 1)]).await;
            assert_eq!(work.len(), 1);
            let claim = work.pop().unwrap().claim;
            assert!(
                update_source_claim(&guard, &db, &claim, &state, 10)
                    .await
                    .unwrap()
            );
            let again =
                prepare_batch_inner(&db, &guard, Some(&hooks), None, &local, vec![webhook(source, event, 1)]).await;
            assert_eq!(again.len(), usize::from(rearmed), "{event}");
        }
    }

    #[tokio::test]
    async fn reenabled_webhook_only_resumes_live_projection() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        let live = FlowId(Uuid::new_v4());
        let dead = FlowId(Uuid::new_v4());
        for routine in [live, dead] {
            projection(&db, &guard, &local, RoutineSourceKind::Webhook, source, routine).await;
        }
        assert!(
            tombstone_source_projection(
                &guard,
                &db,
                RoutineSourceKind::Webhook,
                &local.to_string(),
                &source.to_string(),
                dead
            )
            .await
            .unwrap()
        );
        let off = Hooks(HookLookup::Found {
            available: false,
            version: 1,
        });
        assert!(
            prepare_batch_inner(&db, &guard, Some(&off), None, &local, vec![webhook(source, "event", 1)])
                .await
                .is_empty()
        );
        assert_eq!(claim_count(&db).await, 0);
        let on = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let work = prepare_batch_inner(&db, &guard, Some(&on), None, &local, vec![webhook(source, "event", 1)]).await;
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].claim.routine_id, live);
        assert_eq!(claim_count(&db).await, 1);
    }

    #[tokio::test]
    async fn webhook_dispatches_once_to_each_bound_routine() {
        let (_dir, db) = database().await;
        let guard = lock_routine_sources().await;
        let local = machine(1);
        let source = Uuid::new_v4();
        let routines = [FlowId(Uuid::new_v4()), FlowId(Uuid::new_v4())];
        for routine in routines {
            projection(&db, &guard, &local, RoutineSourceKind::Webhook, source, routine).await;
        }
        let hooks = Hooks(HookLookup::Found {
            available: true,
            version: 1,
        });
        let work = prepare_batch_inner(
            &db,
            &guard,
            Some(&hooks),
            None,
            &local,
            vec![webhook(source, "event", 1)],
        )
        .await;
        assert_eq!(work.len(), 2);
        let fake = FakeCalls::new(Outcome::Started {
            execution_id: FlowExecutionId(Uuid::new_v4()),
        });
        for item in work {
            assert!(matches!(
                dispatch(&fake, &local, item.owner, item.input).await,
                ClaimState::Started(_)
            ));
        }
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for routine in routines {
            assert_eq!(
                calls
                    .iter()
                    .filter(|(_, input)| input.routine_id == routine)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn classification_preserves_definitive_and_ambiguous_results() {
        let execution_id = FlowExecutionId(Uuid::new_v4());
        assert!(
            matches!(classify(DispatchResult::Answer(RoutineSourceFiredOutput { outcome: Outcome::Started { execution_id } })), ClaimState::Started(id) if id == execution_id)
        );
        for (outcome, expected) in [
            (Outcome::Busy, Reason::Busy),
            (Outcome::NotBound, Reason::NotBound),
            (Outcome::NotOwner, Reason::NotOwner),
            (Outcome::StalePair, Reason::StalePair),
            (Outcome::Invalid, Reason::Invalid),
            (
                Outcome::NotAdmitted {
                    reason: Reason::FlowInactive,
                },
                Reason::FlowInactive,
            ),
        ] {
            assert!(
                matches!(classify(DispatchResult::Answer(RoutineSourceFiredOutput { outcome })), ClaimState::NotAdmitted(reason) if reason == expected)
            );
        }
        assert!(matches!(
            classify(DispatchResult::NotDelivered),
            ClaimState::NotDelivered
        ));
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::RemoteUnavailable)),
            ClaimState::NotDelivered
        ));
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::Rejected(
                RemoteOperationError::Rejected(RemoteOperationRejection::NotAuthorized)
            ))),
            ClaimState::NotDelivered
        ));
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::Domain(
                RemoteOperationError::Domain(serde_json::Value::Null)
            ))),
            ClaimState::Unknown
        ));
        let wire = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::Wire(wire))),
            ClaimState::Unknown
        ));
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::Remote(
                RemoteOperationError::TooLarge { limit: 1, actual: 2 }
            ))),
            ClaimState::NotDelivered
        ));
        let error = || Box::new(std::io::Error::other("failure")) as Box<dyn std::error::Error + Send + Sync>;
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::Remote(
                RemoteOperationError::OpenBi(error())
            ))),
            ClaimState::NotDelivered
        ));
        assert!(matches!(
            classify(DispatchResult::PeerError(DelegationClientError::Remote(
                RemoteOperationError::Write(error())
            ))),
            ClaimState::Unknown
        ));
        assert!(matches!(classify(DispatchResult::Unknown), ClaimState::Unknown));
    }

    fn message(body: String) -> RoutineSourceIntake {
        RoutineReceipt {
            routine_id: Uuid::new_v4().to_string(),
            snapshot_id: SpectaUuid(Uuid::new_v4()),
            connection_id: SpectaUuid(Uuid::new_v4()),
            channel: Some("channel".into()),
            sender: "sender".into(),
            provider_message_id: Some("message".into()),
            body,
        }
        .into()
    }

    #[test]
    fn pulse_limits_utf8_and_escaped_json() {
        let intake = message("\u{0001}é".repeat(20000));
        let result = pulse(&intake).unwrap();
        let body = &result.message.as_ref().unwrap().body;
        assert!(body.len() <= ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES);
        assert!(serde_json::to_vec(&result).unwrap().len() <= ROUTINE_SOURCE_PULSE_MAX_BYTES);
        assert_eq!(result.event_id, "message");
        assert!(result.repository_identity.is_none() && result.pull_request.is_none());
        let mut invalid = message("body".into());
        if let RoutineSourceReceipt::Message(receipt) = &mut invalid.receipt {
            receipt.sender = "x".repeat(ROUTINE_SOURCE_IDENTITY_MAX_CHARS + 1);
        }
        assert!(pulse(&invalid).is_none());
    }

    #[test]
    fn webhook_pulse_truncates_title_and_rejects_long_url() {
        let receipt = HookReceipt {
            source_id: SpectaUuid(Uuid::new_v4()),
            source_version: 1,
            delivery_id: "id".into(),
            event_kind: HookEventKind::PullRequestOpened,
            repository: "repo".into(),
            pull_request_number: 1,
            pull_request_title: "é".repeat(ROUTINE_SOURCE_TITLE_MAX_CHARS + 1),
            pull_request_url: "url".into(),
        };
        let result = pulse(&receipt.clone().into()).unwrap();
        assert_eq!(result.event_id, "id");
        assert_eq!(
            result.pull_request.unwrap().title.chars().count(),
            ROUTINE_SOURCE_TITLE_MAX_CHARS
        );
        assert!(result.message.is_none());
        let mut invalid = receipt;
        invalid.delivery_id = "i".repeat(ROUTINE_SOURCE_IDENTITY_MAX_CHARS + 1);
        assert!(pulse(&invalid.clone().into()).is_none());
        invalid.delivery_id = "id".into();
        invalid.pull_request_url = "u".repeat(ROUTINE_SOURCE_URL_MAX_CHARS + 1);
        assert!(pulse(&invalid.into()).is_none());
    }
}
