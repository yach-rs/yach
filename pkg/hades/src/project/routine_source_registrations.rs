//! Recovery of receiver registrations and deleted source bindings.

use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::{database::connect_database, uuid::SpectaUuid};
use tyto::{
    HookLookup, HooksLookupSourceInput, HooksManagementService, ListConnectionsInput, MessagingRoutineService,
    RefreshRoutineRegistrationsInput, RoutineFilterSnapshot, RoutineRegistrationReport, dispatch_list_connections,
};
use uuid::Uuid;

use super::routine_source_announce::{RoutineSourceServices, apply_registration, registration, remove_registration};
use super::routine_sources::{
    RoutineSourceKind, list_source_projections, lock_routine_sources, tombstone_source_projection,
};
use super::types::ProjectError;
use crate::utils::database::open_local_db;

/// Match the admitted filter against the persisted projection, not only its snapshot ID.
pub(super) fn snapshot_matches(
    row: &super::routine_sources::RoutineSourceProjection,
    snapshot: &RoutineFilterSnapshot,
) -> bool {
    registration(row).is_some_and(|desired| {
        snapshot.connection_id == desired.config.connection_id
            && snapshot.allowed_senders == desired.config.allowed_senders
            && snapshot.subscribed_channels == desired.config.subscribed_channels
    })
}

/// Rebuild only changed registrations, preserving existing receipt snapshot identities.
pub(super) async fn rebuild_routine_source_registrations(services: &RoutineSourceServices) -> Result<(), ProjectError> {
    let Some(messaging) = services.messaging.get() else {
        return Ok(());
    };
    let Ok(status) = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {}).await else {
        return Ok(());
    };
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let guard = lock_routine_sources().await;
    let Ok(output) = messaging
        .refresh_routine_registrations(RefreshRoutineRegistrationsInput {})
        .await
    else {
        return Ok(());
    };
    let rows = list_source_projections(
        &guard,
        &connection,
        Some(RoutineSourceKind::TytoMessage),
        Some(&status.status.transport_identity.to_string()),
        None,
        None,
    )
    .await?;
    rebuild(messaging.as_ref(), &rows, output.report).await;
    Ok(())
}

async fn rebuild(
    service: &dyn MessagingRoutineService,
    rows: &[super::routine_sources::RoutineSourceProjection],
    report: RoutineRegistrationReport,
) {
    for row in rows {
        let Some(desired) = registration(row) else {
            continue;
        };
        let admitted = report
            .admitted
            .iter()
            .find(|entry| entry.routine_id == desired.routine_id);
        if admitted.is_some_and(|entry| snapshot_matches(row, &entry.snapshot)) {
            continue;
        }
        let exists = admitted.is_some()
            || report
                .refused
                .iter()
                .any(|entry| entry.routine_id == desired.routine_id);
        if apply_registration(service, desired, !exists).await.is_err() {
            tracing::debug!(routine_id = %row.routine_id, source_id = %row.source_id, "Routine registration deferred");
        }
    }
    for id in report
        .admitted
        .iter()
        .map(|entry| &entry.routine_id)
        .chain(report.refused.iter().map(|entry| &entry.routine_id))
    {
        if !rows.iter().any(|row| row.routine_id.to_string() == *id) {
            remove_registration(service, id).await;
        }
    }
}

/// Release only bindings whose local source is authoritatively absent.
pub(super) async fn reconcile_routine_source_availability(
    services: &RoutineSourceServices,
) -> Result<(), ProjectError> {
    let Ok(status) = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {}).await else {
        return Ok(());
    };
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let guard = lock_routine_sources().await;
    let machine = status.status.transport_identity.to_string();
    let rows = list_source_projections(&guard, &connection, None, Some(&machine), None, None).await?;
    let hooks = services.hooks.get();
    let messaging = services.messaging.get();
    let connections = dispatch_list_connections(&services.context, ListConnectionsInput {})
        .await
        .ok();
    for row in rows {
        let gone = match row.kind {
            RoutineSourceKind::Webhook => match (hooks.as_deref(), Uuid::parse_str(&row.source_id)) {
                (Some(service), Ok(id)) => source_deleted(service, id).await,
                _ => false,
            },
            RoutineSourceKind::TytoMessage => connections.as_ref().is_some_and(|list| {
                !list
                    .connections
                    .iter()
                    .any(|item| item.id.0.to_string() == row.source_id)
            }),
        };
        if !gone {
            continue;
        }
        if let Err(_error) =
            tombstone_source_projection(&guard, &connection, row.kind, &machine, &row.source_id, row.routine_id).await
        {
            tracing::warn!(routine_id = %row.routine_id, source_id = %row.source_id, "Source release deferred");
            continue;
        }
        if row.kind == RoutineSourceKind::TytoMessage
            && let Some(service) = messaging.as_deref()
        {
            match list_source_projections(
                &guard,
                &connection,
                Some(RoutineSourceKind::TytoMessage),
                Some(&machine),
                None,
                Some(row.routine_id),
            )
            .await
            {
                Ok(remaining) if remaining.is_empty() => {
                    remove_registration(service, &row.routine_id.to_string()).await
                }
                _ => {}
            }
        }
    }
    Ok(())
}

async fn source_deleted(service: &dyn HooksManagementService, id: Uuid) -> bool {
    matches!(service.lookup_source(HooksLookupSourceInput { id: SpectaUuid(id) }).await,
        Ok(output) if matches!(output.lookup, HookLookup::UnknownSource))
}

#[cfg(test)]
mod tests {
    use super::super::routine_sources::{
        RoutineSourcePair, RoutineSourceProjection, RoutineSourceSelector, load_source_projection,
        save_source_projection,
    };
    use super::*;
    use aves::{auth::MachineIssuerId, flow::FlowId};
    use std::{future::Future, pin::Pin, sync::Mutex};
    use tyto::{ListenerType, MessagingError, RoutineAdmittedRegistration, RoutineFilterSnapshot, RoutineRefusal};

    type Reply<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;
    #[derive(Default)]
    struct Messages {
        calls: Mutex<Vec<&'static str>>,
        refuse: bool,
    }
    macro_rules! unused_hook {
        ($method:ident, $input:ty, $output:ty) => {
            fn $method<'a, 'b>(&'a self, _: $input) -> Reply<'b, $output, tyto::HooksError>
            where
                'a: 'b,
                Self: 'b,
            {
                Box::pin(async { Err(tyto::HooksError::ServerStopped) })
            }
        };
    }
    struct Hooks(Option<HookLookup>);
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
        fn lookup_source<'a, 'b>(
            &'a self,
            _: HooksLookupSourceInput,
        ) -> Reply<'b, tyto::HooksLookupOutput, tyto::HooksError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.0
                    .clone()
                    .map(|lookup| tyto::HooksLookupOutput { lookup })
                    .ok_or(tyto::HooksError::ServerStopped)
            })
        }
    }
    impl MessagingRoutineService for Messages {
        fn add_routine_registration<'a, 'b>(
            &'a self,
            _: tyto::AddRoutineRegistrationInput,
        ) -> Reply<'b, tyto::RoutineRegistrationAddedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.calls.lock().unwrap().push("add");
                if self.refuse {
                    return Err(MessagingError::RoutineRejected {
                        reason: RoutineRefusal::Connection {
                            provider: None,
                            reason: "unavailable".into(),
                        },
                    });
                }
                Ok(tyto::RoutineRegistrationAddedOutput {
                    snapshot_id: SpectaUuid(Uuid::new_v4()),
                })
            })
        }
        fn update_routine_registration<'a, 'b>(
            &'a self,
            _: tyto::UpdateRoutineRegistrationInput,
        ) -> Reply<'b, tyto::RoutineRegistrationUpdatedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.calls.lock().unwrap().push("update");
                Ok(tyto::RoutineRegistrationUpdatedOutput {
                    snapshot_id: SpectaUuid(Uuid::new_v4()),
                })
            })
        }
        fn remove_routine_registration<'a, 'b>(
            &'a self,
            _: tyto::RemoveRoutineRegistrationInput,
        ) -> Reply<'b, tyto::RoutineRegistrationRemovedOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                self.calls.lock().unwrap().push("remove");
                Ok(tyto::RoutineRegistrationRemovedOutput {})
            })
        }
        fn refresh_routine_registrations<'a, 'b>(
            &'a self,
            _: RefreshRoutineRegistrationsInput,
        ) -> Reply<'b, tyto::RoutineRegistrationsRefreshedOutput, MessagingError>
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
        ) -> Reply<'b, tyto::RoutineReceiptsTakenOutput, MessagingError>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Ok(tyto::RoutineReceiptsTakenOutput { receipts: vec![] }) })
        }
    }

    fn projection() -> RoutineSourceProjection {
        let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        let source = Uuid::new_v4().to_string();
        RoutineSourceProjection {
            kind: RoutineSourceKind::TytoMessage,
            receiving_machine: machine.to_string(),
            source_id: source.clone(),
            routine_id: FlowId(Uuid::new_v4()),
            filter: RoutineSourceSelector::TytoMessage {
                receiving_machine: machine.to_string(),
                connection_id: source,
                allowed_senders: vec!["sender".into()],
                channels: None,
            },
            owner: machine,
            definition_revision: 2,
            high_water: RoutineSourcePair {
                generation: 1,
                revision: 2,
            },
            live: true,
            cutover_pending_owner: None,
            cutover_origin_owner: None,
        }
    }

    fn report(row: &RoutineSourceProjection) -> RoutineRegistrationReport {
        let desired = registration(row).unwrap();
        RoutineRegistrationReport {
            admitted: vec![RoutineAdmittedRegistration {
                routine_id: desired.routine_id,
                snapshot_id: SpectaUuid(Uuid::new_v4()),
                snapshot: RoutineFilterSnapshot {
                    connection_id: desired.config.connection_id,
                    provider: ListenerType::Telegram,
                    subscribed_channels: desired.config.subscribed_channels,
                    allowed_senders: desired.config.allowed_senders,
                },
            }],
            refused: vec![],
        }
    }

    #[tokio::test]
    async fn rebuild_preserves_matching_and_adds_updates_and_removes() {
        let row = projection();
        let messages = Messages::default();
        rebuild(&messages, std::slice::from_ref(&row), report(&row)).await;
        assert!(messages.calls.lock().unwrap().is_empty());
        rebuild(&messages, std::slice::from_ref(&row), Default::default()).await;
        let mut changed = row.clone();
        if let RoutineSourceSelector::TytoMessage { allowed_senders, .. } = &mut changed.filter {
            allowed_senders.push("other".into());
        }
        rebuild(&messages, &[changed], report(&row)).await;
        rebuild(&messages, &[], report(&row)).await;
        assert_eq!(*messages.calls.lock().unwrap(), vec!["add", "update", "remove"]);
    }

    #[tokio::test]
    async fn only_unknown_source_proves_deletion() {
        let id = Uuid::new_v4();
        assert!(source_deleted(&Hooks(Some(HookLookup::UnknownSource)), id).await);
        assert!(
            !source_deleted(
                &Hooks(Some(HookLookup::Found {
                    available: false,
                    version: 1
                })),
                id
            )
            .await
        );
        assert!(!source_deleted(&Hooks(None), id).await);
    }

    #[tokio::test]
    async fn refusal_leaves_projection_live_and_tombstone_keeps_high_water() {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let row = projection();
        let guard = lock_routine_sources().await;
        save_source_projection(&guard, &connection, &row)
            .await
            .unwrap();
        rebuild(
            &Messages {
                refuse: true,
                ..Default::default()
            },
            std::slice::from_ref(&row),
            Default::default(),
        )
        .await;
        let current = load_source_projection(
            &guard,
            &connection,
            row.kind,
            &row.receiving_machine,
            &row.source_id,
            row.routine_id,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(current.live);
        tombstone_source_projection(
            &guard,
            &connection,
            row.kind,
            &row.receiving_machine,
            &row.source_id,
            row.routine_id,
        )
        .await
        .unwrap();
        let current = load_source_projection(
            &guard,
            &connection,
            row.kind,
            &row.receiving_machine,
            &row.source_id,
            row.routine_id,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!current.live);
        assert_eq!(current.high_water, row.high_water);
    }
}
