//! Receiver-side source announcement and registration.

use std::path::PathBuf;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowTriggerSourceService;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::{database::connect_database, uuid::SpectaUuid};
use turso::Connection;
use tyto::{
    AddRoutineRegistrationInput, HookLookup, HooksLookupSourceInput, HooksManagementService, MessagingError,
    MessagingRoutineService, RemoveRoutineRegistrationInput, RoutineRefusal, RoutineRegistration,
    SubscriptionTriggerConfig, UpdateRoutineRegistrationInput,
};
use uuid::Uuid;

use super::delegation::client::DelegationPeer;
use super::messages::{AnnounceProjectRoutineSourceInput, RoutineSourceAnnouncedOutput};
use super::remote_build::authorized_machines;
use super::routine_source_decision::decide_announcement;
use super::routine_sources::{
    AnnounceRoutineSourceAction as Action, RoutineSourceAnnounceOutcome as Outcome,
    RoutineSourceAnnounceRefusal as Refusal, RoutineSourceKind, RoutineSourceProjection, RoutineSourceSelector,
    list_source_projections, load_source_projection, lock_routine_sources, save_source_projection,
};
use super::types::ProjectError;
use crate::utils::database::open_local_db;

#[derive(Clone)]
pub(super) struct RoutineSourceServices {
    pub(super) config_dir: PathBuf,
    pub(super) context: BusRpcContext,
    pub(super) peer: Option<DelegationPeer>,
    pub(super) hooks: ServiceReader<dyn HooksManagementService>,
    pub(super) messaging: ServiceReader<dyn MessagingRoutineService>,
    pub(super) flow_triggers: ServiceReader<dyn FlowTriggerSourceService>,
}

fn refused(reason: Refusal) -> RoutineSourceAnnouncedOutput {
    RoutineSourceAnnouncedOutput {
        outcome: Outcome::Refused { reason },
    }
}

/// Validate the caller and execute the receiver operation without the Project mailbox.
pub(super) async fn announce_routine_source(
    services: &RoutineSourceServices,
    input: AnnounceProjectRoutineSourceInput,
) -> Result<RoutineSourceAnnouncedOutput, ProjectError> {
    let local = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status
        .transport_identity;
    let needs_peers = input.requester != local
        || matches!(&input.action, Action::OwnerChange { new_owner, .. } if new_owner != &local);
    let peers = if needs_peers {
        authorized_machines(&services.context, &services.config_dir).await?
    } else {
        Vec::new()
    };
    let authorized = |id: &MachineIssuerId| {
        id == &local
            || peers.iter().any(|peer| {
                peer.machine_id
                    .parse::<MachineIssuerId>()
                    .is_ok_and(|machine| &machine == id)
            })
    };
    if !authorized(&input.requester)
        || matches!(&input.action, Action::OwnerChange { new_owner, .. } if !authorized(new_owner))
    {
        return Ok(refused(Refusal::NotAuthorized));
    }
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let hooks = services.hooks.get();
    let messaging = services.messaging.get();
    announce_inner(&connection, hooks.as_deref(), messaging.as_deref(), &local, input).await
}

async fn announce_inner(
    connection: &Connection,
    hooks: Option<&dyn HooksManagementService>,
    messaging: Option<&dyn MessagingRoutineService>,
    receiver: &MachineIssuerId,
    input: AnnounceProjectRoutineSourceInput,
) -> Result<RoutineSourceAnnouncedOutput, ProjectError> {
    if RoutineSourceSelector::from_config(&input.source.to_config()).is_none() {
        return Ok(refused(Refusal::InvalidConfiguration));
    }
    if input
        .source
        .receiving_machine()
        .parse::<MachineIssuerId>()
        .ok()
        .as_ref()
        != Some(receiver)
    {
        return Ok(refused(Refusal::WrongReceiver));
    }
    let Some((kind, _, _, source)) = input.source.identity() else {
        return Ok(refused(Refusal::InvalidConfiguration));
    };
    let guard = lock_routine_sources().await;
    let machine = receiver.to_string();
    let previous = load_source_projection(&guard, connection, kind, &machine, &source, input.routine_id).await?;
    if matches!(input.action, Action::Create)
        && list_source_projections(&guard, connection, None, Some(&machine), None, Some(input.routine_id))
            .await?
            .iter()
            .any(|row| row.owner != input.requester && (row.kind != kind || row.source_id != source))
    {
        return Ok(refused(Refusal::AlreadyBound));
    }
    let decision = decide_announcement(previous.as_ref(), receiver, &input);
    let Some(next) = decision.write else {
        return Ok(RoutineSourceAnnouncedOutput {
            outcome: decision.outcome,
        });
    };

    let mut registered = false;
    let mut remove_after_save = false;
    match (&input.action, &input.source) {
        (Action::Create, RoutineSourceSelector::Webhook { .. }) => {
            let available = if let (Some(hooks), Ok(id)) = (hooks, Uuid::parse_str(&source)) {
                matches!(hooks.lookup_source(HooksLookupSourceInput { id: SpectaUuid(id) }).await,
                    Ok(output) if matches!(output.lookup, HookLookup::Found { available: true, .. }))
            } else {
                false
            };
            if !available {
                return Ok(refused(Refusal::SourceUnavailable));
            }
        }
        (Action::Create | Action::Change, RoutineSourceSelector::TytoMessage { .. }) => {
            let Some(registration) = registration(&next) else {
                return Ok(refused(Refusal::InvalidConfiguration));
            };
            let result = if let Some(service) = messaging {
                apply_registration(service, registration, matches!(input.action, Action::Create)).await
            } else {
                Err(None)
            };
            match result {
                Ok(()) => registered = true,
                Err(Some(Refusal::InvalidConfiguration)) => return Ok(refused(Refusal::InvalidConfiguration)),
                Err(_) if matches!(input.action, Action::Create) => return Ok(refused(Refusal::SourceUnavailable)),
                Err(_) => remove_after_save = true,
            }
        }
        (Action::Release, RoutineSourceSelector::TytoMessage { .. }) => remove_after_save = true,
        _ => {}
    }
    if let Err(error) = save_source_projection(&guard, connection, &next).await {
        if registered && let Some(service) = messaging {
            if let Some(old) = previous
                .as_ref()
                .filter(|row| row.live)
                .and_then(registration)
            {
                if apply_registration(service, old, false).await.is_err() {
                    tracing::warn!(routine_id = %input.routine_id, "Could not restore routine registration");
                }
            } else {
                remove_registration(service, &input.routine_id.to_string()).await;
            }
        }
        return Err(error);
    }
    if remove_after_save && let Some(service) = messaging {
        let others = if matches!(input.action, Action::Release) {
            match list_source_projections(
                &guard,
                connection,
                Some(RoutineSourceKind::TytoMessage),
                Some(&machine),
                None,
                Some(input.routine_id),
            )
            .await
            {
                Ok(rows) => rows.into_iter().any(|row| row.live),
                Err(_) => {
                    tracing::warn!(routine_id = %input.routine_id, "Could not inspect routine registrations after release");
                    true
                }
            }
        } else {
            false
        };
        if !others {
            remove_registration(service, &input.routine_id.to_string()).await;
        }
    }
    Ok(RoutineSourceAnnouncedOutput {
        outcome: decision.outcome,
    })
}

pub(super) fn registration(row: &RoutineSourceProjection) -> Option<RoutineRegistration> {
    let RoutineSourceSelector::TytoMessage {
        connection_id,
        allowed_senders,
        channels,
        ..
    } = &row.filter
    else {
        return None;
    };
    Some(RoutineRegistration {
        routine_id: row.routine_id.to_string(),
        config: SubscriptionTriggerConfig {
            connection_id: SpectaUuid(Uuid::parse_str(connection_id).ok()?),
            subscribed_channels: channels.clone(),
            allowed_senders: allowed_senders.clone(),
            persistence: Default::default(),
        },
    })
}

pub(super) async fn apply_registration(
    service: &dyn MessagingRoutineService,
    registration: RoutineRegistration,
    create: bool,
) -> Result<(), Option<Refusal>> {
    let result = if create {
        match service
            .add_routine_registration(AddRoutineRegistrationInput {
                registration: registration.clone(),
            })
            .await
        {
            Err(MessagingError::RoutineAlreadyExists { .. }) => service
                .update_routine_registration(UpdateRoutineRegistrationInput { registration })
                .await
                .map(|_| ()),
            other => other.map(|_| ()),
        }
    } else {
        match service
            .update_routine_registration(UpdateRoutineRegistrationInput {
                registration: registration.clone(),
            })
            .await
        {
            Err(MessagingError::RoutineNotFound { .. }) => service
                .add_routine_registration(AddRoutineRegistrationInput { registration })
                .await
                .map(|_| ()),
            other => other.map(|_| ()),
        }
    };
    result.map_err(|error| match error {
        MessagingError::RoutineRejected {
            reason: RoutineRefusal::SenderAllowlist { .. } | RoutineRefusal::ChannelSelection { .. },
        } => Some(Refusal::InvalidConfiguration),
        _ => None,
    })
}

pub(super) async fn remove_registration(service: &dyn MessagingRoutineService, routine_id: &str) {
    match service
        .remove_routine_registration(RemoveRoutineRegistrationInput {
            routine_id: routine_id.to_owned(),
        })
        .await
    {
        Ok(_) | Err(MessagingError::RoutineNotFound { .. }) => {}
        Err(_) => tracing::warn!(%routine_id, "Could not remove routine registration"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::routine_sources::RoutineSourcePair;
    use super::*;
    use aves::flow::FlowId;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;
    use tyto::{HooksError, ListenerType};

    type FutureResult<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

    #[derive(Clone, Copy)]
    enum Reply {
        Success,
        Exists,
        Missing,
        Sender,
        Channel,
        Connection,
        Failure,
    }

    #[derive(Default)]
    struct Messages {
        calls: Mutex<Vec<(String, String)>>,
        replies: Mutex<VecDeque<Reply>>,
    }

    impl Messages {
        fn push(&self, reply: Reply) {
            self.replies.lock().unwrap().push_back(reply);
        }
        fn calls(&self) -> Vec<(String, String)> {
            self.calls.lock().unwrap().clone()
        }
        fn clear(&self) {
            self.calls.lock().unwrap().clear();
        }
        fn respond(&self, operation: &str, routine: String) -> Result<(), MessagingError> {
            self.calls
                .lock()
                .unwrap()
                .push((operation.into(), routine.clone()));
            match self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Reply::Success)
            {
                Reply::Success => Ok(()),
                Reply::Exists => Err(MessagingError::RoutineAlreadyExists { routine_id: routine }),
                Reply::Missing => Err(MessagingError::RoutineNotFound { routine_id: routine }),
                Reply::Sender => Err(MessagingError::RoutineRejected {
                    reason: RoutineRefusal::SenderAllowlist {
                        provider: ListenerType::Telegram,
                        reason: "invalid".into(),
                    },
                }),
                Reply::Channel => Err(MessagingError::RoutineRejected {
                    reason: RoutineRefusal::ChannelSelection {
                        provider: ListenerType::Telegram,
                        reason: "invalid".into(),
                    },
                }),
                Reply::Connection => Err(MessagingError::RoutineRejected {
                    reason: RoutineRefusal::Connection {
                        provider: None,
                        reason: "unavailable".into(),
                    },
                }),
                Reply::Failure => Err(MessagingError::BusDispatch {
                    message: "failure".into(),
                }),
            }
        }
    }

    impl MessagingRoutineService for Messages {
        fn add_routine_registration<'a, 'b>(
            &'a self,
            input: AddRoutineRegistrationInput,
        ) -> FutureResult<'b, tyto::RoutineRegistrationAddedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.respond("add", input.registration.routine_id)?;
                Ok(tyto::RoutineRegistrationAddedOutput {
                    snapshot_id: SpectaUuid(Uuid::new_v4()),
                })
            })
        }
        fn update_routine_registration<'a, 'b>(
            &'a self,
            input: UpdateRoutineRegistrationInput,
        ) -> FutureResult<'b, tyto::RoutineRegistrationUpdatedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.respond("update", input.registration.routine_id)?;
                Ok(tyto::RoutineRegistrationUpdatedOutput {
                    snapshot_id: SpectaUuid(Uuid::new_v4()),
                })
            })
        }
        fn remove_routine_registration<'a, 'b>(
            &'a self,
            input: RemoveRoutineRegistrationInput,
        ) -> FutureResult<'b, tyto::RoutineRegistrationRemovedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.respond("remove", input.routine_id)?;
                Ok(tyto::RoutineRegistrationRemovedOutput {})
            })
        }
        fn refresh_routine_registrations<'a, 'b>(
            &'a self,
            _: tyto::RefreshRoutineRegistrationsInput,
        ) -> FutureResult<'b, tyto::RoutineRegistrationsRefreshedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async {
                Ok(tyto::RoutineRegistrationsRefreshedOutput {
                    report: Default::default(),
                })
            })
        }
        fn take_routine_receipts<'a, 'b>(
            &'a self,
            _: tyto::TakeRoutineReceiptsInput,
        ) -> FutureResult<'b, tyto::RoutineReceiptsTakenOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Ok(tyto::RoutineReceiptsTakenOutput { receipts: vec![] }) })
        }
    }

    macro_rules! unavailable_hook {
        ($method:ident, $input:ty, $output:ty) => {
            fn $method<'a, 'b>(&'a self, _: $input) -> FutureResult<'b, $output, HooksError>
            where
                'a: 'b,
                Self: 'b,
            {
                Box::pin(async { Err(HooksError::ServerStopped) })
            }
        };
    }
    struct Hooks;
    impl HooksManagementService for Hooks {
        unavailable_hook!(list_sources, tyto::HooksListSourcesInput, tyto::HooksSourcesOutput);
        unavailable_hook!(create_source, tyto::HooksCreateSourceInput, tyto::HooksSourceOutput);
        unavailable_hook!(edit_source, tyto::HooksEditSourceInput, tyto::HooksSourceOutput);
        unavailable_hook!(enable_source, tyto::HooksEnableSourceInput, tyto::HooksSuccessOutput);
        unavailable_hook!(disable_source, tyto::HooksDisableSourceInput, tyto::HooksSuccessOutput);
        unavailable_hook!(delete_source, tyto::HooksDeleteSourceInput, tyto::HooksSuccessOutput);
        unavailable_hook!(read_endpoint, tyto::HooksReadEndpointInput, tyto::HooksEndpointOutput);
        unavailable_hook!(set_endpoint, tyto::HooksSetEndpointInput, tyto::HooksSuccessOutput);
        unavailable_hook!(clear_endpoint, tyto::HooksClearEndpointInput, tyto::HooksSuccessOutput);
        unavailable_hook!(
            discover_sources,
            tyto::HooksDiscoverSourcesInput,
            tyto::HooksDiscoveryOutput
        );
        unavailable_hook!(take_receipts, tyto::HooksTakeReceiptsInput, tyto::HooksReceiptsOutput);
        fn lookup_source<'a, 'b>(
            &'a self,
            _: HooksLookupSourceInput,
        ) -> FutureResult<'b, tyto::HooksLookupOutput, HooksError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async {
                Ok(tyto::HooksLookupOutput {
                    lookup: HookLookup::Found {
                        available: true,
                        version: 1,
                    },
                })
            })
        }
    }

    async fn setup() -> (
        tempfile::TempDir,
        Connection,
        MachineIssuerId,
        AnnounceProjectRoutineSourceInput,
        Messages,
    ) {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let receiver = machine(1);
        let input = AnnounceProjectRoutineSourceInput {
            requester: receiver.clone(),
            routine_id: FlowId(Uuid::new_v4()),
            source: RoutineSourceSelector::TytoMessage {
                receiving_machine: receiver.to_string(),
                connection_id: Uuid::new_v4().to_string(),
                allowed_senders: vec!["sender".into()],
                channels: None,
            },
            pair: RoutineSourcePair {
                generation: 1,
                revision: 1,
            },
            action: Action::Create,
        };
        (dir, connection, receiver, input, Messages::default())
    }

    async fn rows(connection: &Connection) -> Vec<RoutineSourceProjection> {
        let guard = lock_routine_sources().await;
        list_source_projections(&guard, connection, None, None, None, None)
            .await
            .unwrap()
    }

    fn calls(input: &AnnounceProjectRoutineSourceInput, operations: &[&str]) -> Vec<(String, String)> {
        operations
            .iter()
            .map(|op| ((*op).into(), input.routine_id.to_string()))
            .collect()
    }

    async fn send(
        connection: &Connection,
        receiver: &MachineIssuerId,
        input: &AnnounceProjectRoutineSourceInput,
        messages: Option<&Messages>,
    ) -> Outcome {
        announce_inner(
            connection,
            None,
            messages.map(|s| s as &dyn MessagingRoutineService),
            receiver,
            input.clone(),
        )
        .await
        .unwrap()
        .outcome
    }

    #[tokio::test]
    async fn create_and_replay_and_add_fallback() {
        let (_dir, db, receiver, input, messages) = setup().await;
        let first = send(&db, &receiver, &input, Some(&messages)).await;
        assert!(matches!(first, Outcome::Acknowledged { .. }));
        assert_eq!(messages.calls(), calls(&input, &["add"]));
        assert!(rows(&db).await[0].live);
        messages.clear();
        assert_eq!(send(&db, &receiver, &input, Some(&messages)).await, first);
        assert!(messages.calls().is_empty());

        let (_dir, db, receiver, input, messages) = setup().await;
        messages.push(Reply::Exists);
        assert!(matches!(
            send(&db, &receiver, &input, Some(&messages)).await,
            Outcome::Acknowledged { .. }
        ));
        assert_eq!(messages.calls(), calls(&input, &["add", "update"]));
    }

    #[tokio::test]
    async fn foreign_create_cannot_replace_registration() {
        for different in [false, true] {
            let (_dir, db, receiver, mut input, messages) = setup().await;
            assert!(matches!(
                send(&db, &receiver, &input, Some(&messages)).await,
                Outcome::Acknowledged { .. }
            ));
            let original = rows(&db).await.remove(0).filter;
            messages.clear();
            input.requester = machine(2);
            input.pair.revision += 1;
            if let RoutineSourceSelector::TytoMessage {
                connection_id,
                allowed_senders,
                ..
            } = &mut input.source
            {
                if different {
                    *connection_id = Uuid::new_v4().to_string();
                }
                *allowed_senders = vec!["intruder".into()];
            }
            assert!(matches!(
                send(&db, &receiver, &input, Some(&messages)).await,
                Outcome::Refused { .. }
            ));
            assert!(messages.calls().is_empty());
            assert_eq!(rows(&db).await[0].filter, original);
        }
    }

    #[tokio::test]
    async fn noncanonical_uuid_is_refused_for_both_source_kinds() {
        let (_dir, db, receiver, mut input, messages) = setup().await;
        let id = "abcdef12-3456-4789-abcd-ef1234567890";
        for source in [
            RoutineSourceSelector::Webhook {
                receiving_machine: receiver.to_string(),
                source_id: id.to_uppercase(),
            },
            RoutineSourceSelector::TytoMessage {
                receiving_machine: receiver.to_string(),
                connection_id: id.to_uppercase(),
                allowed_senders: vec!["sender".into()],
                channels: None,
            },
        ] {
            input.source = source;
            assert_eq!(
                send(&db, &receiver, &input, Some(&messages)).await,
                Outcome::Refused {
                    reason: Refusal::InvalidConfiguration
                }
            );
        }
        assert!(rows(&db).await.is_empty());
    }

    #[tokio::test]
    async fn create_refusals_never_write() {
        for (reply, reason) in [
            (Reply::Sender, Refusal::InvalidConfiguration),
            (Reply::Channel, Refusal::InvalidConfiguration),
            (Reply::Connection, Refusal::SourceUnavailable),
        ] {
            let (_dir, db, receiver, input, messages) = setup().await;
            messages.push(reply);
            assert_eq!(
                send(&db, &receiver, &input, Some(&messages)).await,
                Outcome::Refused { reason }
            );
            assert!(rows(&db).await.is_empty());
            assert_eq!(messages.calls(), calls(&input, &["add"]));
        }
        let (_dir, db, receiver, input, _) = setup().await;
        assert_eq!(
            send(&db, &receiver, &input, None).await,
            Outcome::Refused {
                reason: Refusal::SourceUnavailable
            }
        );
        assert!(rows(&db).await.is_empty());
    }

    #[tokio::test]
    async fn change_unavailable_removes_old_and_missing_falls_back() {
        for reply in [Reply::Connection, Reply::Missing] {
            let (_dir, db, receiver, mut input, messages) = setup().await;
            send(&db, &receiver, &input, Some(&messages)).await;
            messages.clear();
            messages.push(reply);
            input.action = Action::Change;
            input.pair.revision += 1;
            if let RoutineSourceSelector::TytoMessage { allowed_senders, .. } = &mut input.source {
                *allowed_senders = vec!["new sender".into()];
            }
            assert!(matches!(
                send(&db, &receiver, &input, Some(&messages)).await,
                Outcome::Acknowledged { .. }
            ));
            assert_eq!(rows(&db).await[0].filter, input.source);
            let expected = if matches!(reply, Reply::Connection) {
                ["update", "remove"]
            } else {
                ["update", "add"]
            };
            assert_eq!(messages.calls(), calls(&input, &expected));
        }
    }

    #[tokio::test]
    async fn release_removes_only_without_other_live_projection_and_ignores_removal_failure() {
        for (other, failure) in [(false, false), (true, false), (false, true)] {
            let (_dir, db, receiver, mut input, messages) = setup().await;
            send(&db, &receiver, &input, Some(&messages)).await;
            if other {
                let mut second = rows(&db).await.remove(0);
                second.source_id = Uuid::new_v4().to_string();
                if let RoutineSourceSelector::TytoMessage { connection_id, .. } = &mut second.filter {
                    *connection_id = second.source_id.clone();
                }
                let guard = lock_routine_sources().await;
                save_source_projection(&guard, &db, &second).await.unwrap();
            }
            messages.clear();
            if failure {
                messages.push(Reply::Failure);
            }
            input.action = Action::Release;
            assert!(matches!(
                send(&db, &receiver, &input, Some(&messages)).await,
                Outcome::Released { .. }
            ));
            assert_eq!(messages.calls(), calls(&input, if other { &[] } else { &["remove"] }));
            let (kind, source) = match &input.source {
                RoutineSourceSelector::TytoMessage { connection_id, .. } => {
                    (RoutineSourceKind::TytoMessage, connection_id)
                }
                _ => unreachable!(),
            };
            let guard = lock_routine_sources().await;
            let row = load_source_projection(&guard, &db, kind, &receiver.to_string(), source, input.routine_id)
                .await
                .unwrap()
                .unwrap();
            assert!(!row.live);
        }
    }

    #[tokio::test]
    async fn owner_change_and_confirm_do_not_touch_messaging() {
        let (_dir, db, receiver, mut input, messages) = setup().await;
        send(&db, &receiver, &input, Some(&messages)).await;
        messages.clear();
        let new_owner = machine(2);
        input.pair.generation += 1;
        input.action = Action::OwnerChange {
            new_owner: new_owner.clone(),
            prepared: input.pair,
        };
        assert!(matches!(
            send(&db, &receiver, &input, Some(&messages)).await,
            Outcome::CutoverPending { .. }
        ));
        input.requester = new_owner;
        input.action = Action::Confirm;
        assert!(matches!(
            send(&db, &receiver, &input, Some(&messages)).await,
            Outcome::Acknowledged { .. }
        ));
        assert!(messages.calls().is_empty());
    }

    #[tokio::test]
    async fn available_webhook_creates_without_messaging() {
        let (_dir, db, receiver, mut input, messages) = setup().await;
        input.source = RoutineSourceSelector::Webhook {
            receiving_machine: receiver.to_string(),
            source_id: Uuid::new_v4().to_string(),
        };
        let outcome = announce_inner(&db, Some(&Hooks), Some(&messages), &receiver, input)
            .await
            .unwrap()
            .outcome;
        assert!(matches!(outcome, Outcome::Acknowledged { .. }));
        assert!(rows(&db).await[0].live);
        assert!(messages.calls().is_empty());
    }

    #[tokio::test]
    async fn save_failure_removes_new_registration() {
        let (_dir, db, receiver, input, messages) = setup().await;
        db.execute_batch("CREATE TRIGGER fail_projection BEFORE INSERT ON routine_source_projections BEGIN SELECT RAISE(ABORT, 'failure'); END;").await.unwrap();
        assert!(
            announce_inner(&db, None, Some(&messages), &receiver, input.clone())
                .await
                .is_err()
        );
        assert_eq!(messages.calls(), calls(&input, &["add", "remove"]));
        assert!(rows(&db).await.is_empty());
    }

    fn machine(byte: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[byte; 32]).public())
    }

    #[tokio::test]
    async fn wrong_receiver_and_unavailable_webhook_refuse_without_writing() {
        let (_dir, connection, receiver, mut input, _) = setup().await;
        input.source = RoutineSourceSelector::Webhook {
            receiving_machine: machine(2).to_string(),
            source_id: Uuid::new_v4().to_string(),
        };
        let result = announce_inner(&connection, None, None, &receiver, input.clone())
            .await
            .unwrap();
        assert!(matches!(
            result.outcome,
            Outcome::Refused {
                reason: Refusal::WrongReceiver
            }
        ));
        if let RoutineSourceSelector::Webhook { receiving_machine, .. } = &mut input.source {
            *receiving_machine = receiver.to_string();
        }
        let result = announce_inner(&connection, None, None, &receiver, input)
            .await
            .unwrap();
        assert!(matches!(
            result.outcome,
            Outcome::Refused {
                reason: Refusal::SourceUnavailable
            }
        ));
        let guard = lock_routine_sources().await;
        assert!(
            list_source_projections(&guard, &connection, None, None, None, None)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
