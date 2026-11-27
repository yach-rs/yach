use std::{any::Any, collections::HashMap, sync::Arc};

use aves::BroadcastAdapter;
use aves::auth::Jwt;
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::{DomainId, EncKey, MachineBound, MachineId, MachineUnbound, PublicKey, SignedBody, UserId};
use aves::coordination::{OwnerRegistration, RegisteredTransaction};
use aves::machine::MachineDomain;
use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
use aves::machine::types::{MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};
use aves::utils::test_support::{MockBus, reply_with};
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use keyring_core::{
    Credential, CredentialPersistence, CredentialStore, Entry, Error as CoreError, Result as CoreResult,
    api::{CredentialApi, CredentialStoreApi},
    mock,
};
use serde::Serialize;
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::utils::events::YachBroadcast;

use super::super::cryptography::{EncryptedKeyBlob, decrypt_root_seed};
use super::super::fido::{Enrollment, FidoCredentialMetadata};
use super::super::types::RootMechanismKind;
use super::super::{
    keystore::{MechanismPhase, MechanismState, ROOT_SEED_USER, ROOT_STATE_USER, RootKeyring},
    messages::{EnclaveRequestPayload, EnclaveResponse, PersonalBootstrap, RootRecord},
    types::{
        EnclaveError, MACHINE_BOUND_PURPOSE, MACHINE_UNBOUND_PURPOSE, ROOT_SEED_LEN, RootHolder, RootInconsistency,
        RootMechanism, RootMetadata, RootStatus, RotationAction, RotationDecision, SecretString,
    },
};
use super::{Actor, root_state_broadcast};

/// Keyring namespace literal; pinned here so a changed production constant fails the tests.
const NAMESPACE: &str = "yach.enclave";

#[tokio::test]
async fn sonya_public_key_is_stable_across_actor_restart() {
    let store = store();
    let (mut first, _) = actor(&store);
    let EnclaveResponse::SonyaPublicKeyRead { public_key } = first
        .handle_message(EnclaveRequestPayload::ReadSonyaPublicKey)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let (mut second, _) = actor(&store);
    let EnclaveResponse::SonyaPublicKeyRead { public_key: reloaded } = second
        .handle_message(EnclaveRequestPayload::ReadSonyaPublicKey)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(public_key, reloaded);
    assert_eq!(raw(&store, "sonya-key-v1").unwrap().len(), 32);
}

fn fido_enrollment() -> Enrollment {
    Enrollment {
        metadata: FidoCredentialMetadata {
            credential_id: vec![1, 2, 3],
            rp_id: "yach.enclave".to_owned(),
            hmac_salt: [7; 32],
            public_key: vec![6; 32],
            ed25519: true,
        },
        output: Zeroizing::new([9; 32]),
    }
}

#[tokio::test]
async fn fido_only_migrates_and_reloads_without_a_password() {
    let store = store();
    let (mut first, _broadcasts) = actor(&store);
    let public_key = create(&mut first).await;
    let (_, mechanism) = first
        .persist_fido_enrollment("Key".to_owned(), fido_enrollment())
        .await
        .expect("migration");
    assert_eq!(mechanism.kind, RootMechanismKind::Fido2);
    assert!(raw(&store, ROOT_SEED_USER).is_none());
    let index = raw(&store, "mechanisms-v1").expect("index");
    assert!(!String::from_utf8_lossy(&index).contains("credential_id"));
    let raw_blob = raw(&store, &mechanism_user(mechanism.id)).expect("wrap");
    let stored: serde_json::Value = serde_json::from_slice(&raw_blob).expect("wrap decodes");
    assert!(stored["fido"].get("pin").is_none());
    assert!(stored["fido"].get("output").is_none());
    let (mut fresh, _broadcasts) = actor(&store);
    fresh
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");
    let wrong_kind = fresh
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: mechanism.id,
            passphrase: secret("anything"),
        })
        .await;
    assert!(matches!(wrong_kind, Err(EnclaveError::MechanismKindMismatch)));
    let blob = fresh
        .wrapped_blob(mechanism.id, RootMechanismKind::Fido2)
        .expect("private wrap");
    assert!(matches!(
        fresh
            .unlock_fido_blob(public_key, blob.clone(), Zeroizing::new([8; 32]))
            .await,
        Err(EnclaveError::FidoUnlockFailed)
    ));
    assert_eq!(read_status(&mut fresh).await, RootStatus::Locked { public_key });
    assert_eq!(
        fresh
            .unlock_fido_blob(public_key, blob, Zeroizing::new([9; 32]))
            .await
            .expect("unlocks"),
        RootStatus::Unlocked { public_key }
    );
}

#[tokio::test]
async fn fido_migration_failure_is_resumable_without_changing_identity() {
    let store = store();
    let (mut first, _broadcasts) = actor(&store);
    let public_key = create(&mut first).await;
    let wrapped: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&store),
        fail_seed_delete: false,
    });
    let (mut faulty, _broadcasts) = actor(&wrapped);
    assert!(matches!(
        faulty
            .persist_fido_enrollment("Key".to_owned(), fido_enrollment())
            .await,
        Err(EnclaveError::KeyringWrite(_))
    ));
    let (mut fresh, _broadcasts) = actor(&store);
    let pending = fresh.keyring.read_mechanism_state().expect("pending");
    let id = pending.mechanisms[0].id;
    let before = raw(&store, "mechanisms-v1");
    assert!(matches!(
        fresh
            .resume_migration(id, &[8; 32], RootMechanismKind::Fido2)
            .await,
        Err(EnclaveError::FidoUnlockFailed)
    ));
    assert_eq!(raw(&store, "mechanisms-v1"), before);
    assert!(matches!(
        fresh
            .resume_migration(id, b"password", RootMechanismKind::Password)
            .await,
        Err(EnclaveError::MechanismKindMismatch)
    ));
    let (status, mechanism) = fresh
        .resume_migration(id, &[9; 32], RootMechanismKind::Fido2)
        .await
        .expect("resume");
    assert_eq!(status, RootStatus::Unlocked { public_key });
    assert_eq!(mechanism.id, id);
    assert!(raw(&store, ROOT_SEED_USER).is_none());
}

#[tokio::test]
async fn fido_migration_resumes_after_plaintext_was_retired() {
    let store = store();
    let (mut first, _broadcasts) = actor(&store);
    let public_key = create(&mut first).await;
    let refusing: Arc<CredentialStore> = Arc::new(PayloadRefusingStore {
        inner: Arc::clone(&store),
        user: "mechanisms-v1",
        marker: "\"phase\":\"stable\"",
    });
    let (mut faulty, _broadcasts) = actor(&refusing);
    assert!(matches!(
        faulty
            .persist_fido_enrollment("Key".to_owned(), fido_enrollment())
            .await,
        Err(EnclaveError::KeyringWrite(_))
    ));
    assert!(raw(&store, ROOT_SEED_USER).is_none());
    let (mut fresh, _broadcasts) = actor(&store);
    let id = fresh
        .keyring
        .read_mechanism_state()
        .expect("pending")
        .mechanisms[0]
        .id;
    let (status, _) = fresh
        .resume_migration(id, &[9; 32], RootMechanismKind::Fido2)
        .await
        .expect("resume");
    assert_eq!(status, RootStatus::Unlocked { public_key });
}

#[tokio::test]
async fn fido_and_password_wraps_are_independent_and_removable() {
    let store = store();
    let (mut first, _broadcasts) = actor(&store);
    let (public_key, password_id) = create_wrapped(&mut first, "password").await;
    let (_, fido) = first
        .persist_fido_enrollment("Key".to_owned(), fido_enrollment())
        .await
        .expect("adds key");
    assert!(matches!(
        first.wrapped_blob(password_id, RootMechanismKind::Fido2),
        Err(EnclaveError::MechanismKindMismatch)
    ));
    first
        .remove_mechanism(fido.id)
        .await
        .expect("removes non-last key");
    assert!(raw(&store, &mechanism_user(fido.id)).is_none());
    let (mut fresh, _broadcasts) = actor(&store);
    fresh
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads");
    assert!(
        matches!(fresh.handle_message(EnclaveRequestPayload::UnlockRoot { mechanism_id: password_id, passphrase: secret("password") }).await,
        Ok(EnclaveResponse::RootUnlocked { status: RootStatus::Unlocked { public_key: key } }) if key == public_key)
    );
}

#[tokio::test]
async fn last_fido_removal_preserves_the_identity_and_deletes_private_metadata() {
    let store = store();
    let (mut first, _broadcasts) = actor(&store);
    let public_key = create(&mut first).await;
    let (_, mechanism) = first
        .persist_fido_enrollment("Key".to_owned(), fido_enrollment())
        .await
        .expect("adds key");
    let (context, responder) = responding_context(vec![]);
    first.bus_context = context;
    let status = first
        .remove_mechanism(mechanism.id)
        .await
        .expect("removes last key");
    responder.await.expect("peer status answered");
    assert_eq!(status, RootStatus::Plaintext { public_key });
    assert_eq!(public_key_of(&seed_of(&store)), public_key);
    assert!(raw(&store, &mechanism_user(mechanism.id)).is_none());
}

fn store() -> Arc<CredentialStore> {
    mock::Store::new().expect("isolated mock keyring store")
}

/// Builds an actor over `store`. The broadcast receiver is returned so sends never observe a closed channel.
fn actor(store: &Arc<CredentialStore>) -> (Actor, tokio::sync::broadcast::Receiver<YachBroadcast>) {
    let (_sender, requests) = mpsc::channel(1);
    let (broadcasts, retained) = tokio::sync::broadcast::channel(1);
    let actor = Actor::new(
        RootKeyring::with_store(NAMESPACE.to_owned(), Some(Arc::clone(store))),
        closed_context(),
        requests,
        BroadcastAdapter::new(broadcasts),
    );
    (actor, retained)
}

/// Bus context whose receiver is already gone, so every peer-status read fails without a responder.
fn closed_context() -> BusRpcContext {
    let (sender, _bus) = MockBus::new(1);
    BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()))
}

fn secret(text: &str) -> SecretString {
    SecretString(text.to_owned())
}

fn https_credential() -> super::super::types::HttpsCredential {
    super::super::types::HttpsCredential {
        username: secret("alice"),
        token: secret("private-token"),
    }
}

#[tokio::test]
async fn credential_messages_enforce_custody_and_origin() {
    use super::super::types::HttpsOrigin;
    let store = store();
    let (mut actor, _) = actor(&store);
    let (_, mechanism_id) = create_wrapped(&mut actor, "password").await;
    let origin = HttpsOrigin::parse("https://example.com").unwrap();
    let EnclaveResponse::CredentialCreated { metadata } = actor
        .handle_message(EnclaveRequestPayload::CreateCredential {
            display_name: "git".into(),
            origin: origin.clone(),
            credential: https_credential(),
        })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let id = metadata.id;
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::RenameCredential {
                id,
                display_name: "new".into()
            })
            .await,
        Ok(EnclaveResponse::CredentialRenamed { .. })
    ));
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::ReplaceCredential {
                id,
                origin: None,
                credential: Some(https_credential())
            })
            .await,
        Ok(EnclaveResponse::CredentialReplaced { .. })
    ));
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::ResolvePublishingCredential {
                id,
                requested_url: "https://other.example".into()
            })
            .await,
        Err(EnclaveError::CredentialOriginMismatch)
    ));
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::ResolvePublishingCredential {
                id,
                requested_url: "https://example.com/path".into()
            })
            .await,
        Ok(EnclaveResponse::PublishingCredentialResolved { .. })
    ));
    actor
        .handle_message(EnclaveRequestPayload::LockRoot)
        .await
        .unwrap();
    for request in [
        EnclaveRequestPayload::ListCredentials,
        EnclaveRequestPayload::ListPublishingCredentials,
    ] {
        assert!(matches!(
            actor.handle_message(request).await,
            Ok(EnclaveResponse::CredentialsListed { .. } | EnclaveResponse::PublishingCredentialsListed { .. })
        ));
    }
    for request in [
        EnclaveRequestPayload::CreateCredential {
            display_name: "git".into(),
            origin,
            credential: https_credential(),
        },
        EnclaveRequestPayload::RenameCredential {
            id,
            display_name: "locked".into(),
        },
        EnclaveRequestPayload::ReplaceCredential {
            id,
            origin: None,
            credential: None,
        },
        EnclaveRequestPayload::DeleteCredential { id },
        EnclaveRequestPayload::ResolvePublishingCredential {
            id,
            requested_url: "https://example.com".into(),
        },
    ] {
        assert!(matches!(
            actor.handle_message(request).await,
            Err(EnclaveError::CredentialLocked)
        ));
    }
    actor
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("password"),
        })
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::DeleteCredential { id })
            .await,
        Ok(EnclaveResponse::CredentialDeleted)
    ));
}

#[test]
fn credential_message_debug_redacts_secrets() {
    use super::super::messages::{CreateCredentialInput, PublishingCredentialResolvedOutput, ReplaceCredentialInput};
    use super::super::types::HttpsOrigin;
    let create = EnclaveRequestPayload::CreateCredential {
        display_name: "git".into(),
        origin: HttpsOrigin::parse("https://example.com").unwrap(),
        credential: https_credential(),
    };
    let replace = EnclaveRequestPayload::ReplaceCredential {
        id: Uuid::nil(),
        origin: None,
        credential: Some(https_credential()),
    };
    let response = EnclaveResponse::PublishingCredentialResolved {
        credential: https_credential(),
    };
    let input = CreateCredentialInput {
        display_name: "git".into(),
        origin: HttpsOrigin::parse("https://example.com").unwrap(),
        credential: https_credential(),
    };
    let replacement = ReplaceCredentialInput {
        id: Uuid::nil(),
        origin: None,
        credential: Some(https_credential()),
    };
    let output = PublishingCredentialResolvedOutput {
        credential: https_credential(),
    };
    let mut text = String::new();
    std::fmt::write(
        &mut text,
        format_args!("{create:?} {replace:?} {response:?} {input:?} {replacement:?} {output:?}"),
    )
    .unwrap();
    assert!(!text.contains("alice"));
    assert!(!text.contains("private-token"));
    assert!(serde_json::to_string(&create).is_err());
    assert!(serde_json::to_string(&response).is_err());
}

#[tokio::test]
async fn credential_custody_refuses_non_unlocked_states_and_lists_locked() {
    use super::super::types::HttpsOrigin;
    let first_store = store();
    let (mut first, _) = actor(&first_store);
    let origin = HttpsOrigin::parse("https://example.com").unwrap();
    assert!(matches!(
        first.create_credential("git".into(), origin.clone(), https_credential()),
        Err(EnclaveError::CredentialRootless)
    ));
    create(&mut first).await;
    assert!(matches!(
        first.create_credential("git".into(), origin, https_credential()),
        Err(EnclaveError::CredentialPlaintext)
    ));
    let other = store();
    let (mut wrapped, _) = actor(&other);
    create_wrapped(&mut wrapped, "password").await;
    let metadata = wrapped
        .create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    wrapped
        .handle_message(EnclaveRequestPayload::LockRoot)
        .await
        .unwrap();
    assert_eq!(wrapped.list_credentials().unwrap(), vec![metadata.clone()]);
    assert!(matches!(
        wrapped.resolve_credential(metadata.id, "https://example.com"),
        Err(EnclaveError::CredentialLocked)
    ));
    assert!(matches!(
        wrapped.delete_credential(metadata.id),
        Err(EnclaveError::CredentialLocked)
    ));
    assert!(matches!(
        wrapped.rename_credential(metadata.id, "renamed".into()),
        Err(EnclaveError::CredentialLocked)
    ));
}

#[tokio::test]
async fn credential_origin_and_corruption_fail_closed() {
    use super::super::types::HttpsOrigin;
    let store = store();
    let (mut actor, _) = actor(&store);
    create_wrapped(&mut actor, "password").await;
    let item = actor
        .create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    for url in ["http://example.com", "https://other.example", "https://example.com:444"] {
        assert!(matches!(
            actor.resolve_credential(item.id, url),
            Err(EnclaveError::CredentialOriginMismatch)
        ));
    }
    let found = actor
        .resolve_credential(item.id, "https://EXAMPLE.com:443/path")
        .unwrap();
    assert_eq!(found.username.0, "alice");
    assert_eq!(found.token.0, "private-token");
    let mut user = String::from("credential-payload-");
    user.push_str(&item.id.to_string());
    put(&store, &user, b"bad");
    assert!(matches!(
        actor.resolve_credential(item.id, "https://example.com"),
        Err(EnclaveError::CredentialPayloadCorrupt)
    ));
}

#[tokio::test]
async fn credential_rename_replace_and_delete() {
    use super::super::types::HttpsOrigin;
    let store = store();
    let (mut actor, _) = actor(&store);
    create_wrapped(&mut actor, "password").await;
    let item = actor
        .create_credential(
            "before".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    let mut user = String::from("credential-payload-");
    user.push_str(&item.id.to_string());
    let before = raw(&store, &user);
    let renamed = actor.rename_credential(item.id, "after".into()).unwrap();
    assert_eq!(renamed.display_name, "after");
    assert!(renamed.updated_at > item.updated_at);
    assert_eq!(raw(&store, &user), before);
    assert_eq!(
        actor
            .resolve_credential(item.id, "https://example.com")
            .unwrap()
            .token
            .0,
        "private-token"
    );
    let replacement = super::super::types::HttpsCredential {
        username: secret("bob"),
        token: secret("new-token"),
    };
    actor
        .replace_credential(
            item.id,
            Some(HttpsOrigin::parse("https://other.example:444").unwrap()),
            Some(replacement),
        )
        .unwrap();
    assert!(matches!(
        actor.resolve_credential(item.id, "https://example.com"),
        Err(EnclaveError::CredentialOriginMismatch)
    ));
    assert_eq!(
        actor
            .resolve_credential(item.id, "https://other.example:444")
            .unwrap()
            .token
            .0,
        "new-token"
    );
    actor.delete_credential(item.id).unwrap();
    assert!(matches!(
        actor.resolve_credential(item.id, "https://other.example:444"),
        Err(EnclaveError::CredentialNotFound)
    ));
}

#[tokio::test]
async fn deleting_corrupt_or_missing_credential_allows_rotation() {
    use super::super::types::HttpsOrigin;
    let store = store();
    let (mut actor, _) = actor(&store);
    let (_, mechanism_id) = create_wrapped(&mut actor, "password").await;
    let origin = HttpsOrigin::parse("https://example.com").unwrap();
    let corrupt = actor
        .create_credential("corrupt".into(), origin.clone(), https_credential())
        .unwrap();
    let missing = actor
        .create_credential("missing".into(), origin, https_credential())
        .unwrap();
    let mut corrupt_user = String::from("credential-payload-");
    corrupt_user.push_str(&corrupt.id.to_string());
    let mut missing_user = String::from("credential-payload-");
    missing_user.push_str(&missing.id.to_string());
    put(&store, &corrupt_user, b"corrupt");
    remove(&store, &missing_user);
    actor.delete_credential(corrupt.id).unwrap();
    actor.delete_credential(missing.id).unwrap();
    assert!(actor.list_credentials().unwrap().is_empty());
    assert!(raw(&store, &corrupt_user).is_none());
    actor
        .rotate_root(vec![RotationDecision {
            mechanism_id,
            action: RotationAction::UpdatePassword(secret("next")),
        }])
        .await
        .unwrap();
}

/// Refuses credential payload deletion while delegating all other keyring operations.
struct CredentialDeleteRefusingStore {
    inner: Arc<CredentialStore>,
}

impl CredentialStoreApi for CredentialDeleteRefusingStore {
    fn vendor(&self) -> String {
        self.inner.vendor()
    }
    fn id(&self) -> String {
        self.inner.id()
    }
    fn build(&self, service: &str, user: &str, mods: Option<&HashMap<&str, &str>>) -> CoreResult<Entry> {
        let entry = self.inner.build(service, user, mods)?;
        if user.starts_with("credential-payload-") {
            Ok(Entry::new_with_credential(Arc::new(FaultyEntry {
                entry,
                reject_writes: false,
                reject_deletes: true,
            })))
        } else {
            Ok(entry)
        }
    }
    fn search(&self, spec: &HashMap<&str, &str>) -> CoreResult<Vec<Entry>> {
        self.inner.search(spec)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn persistence(&self) -> CredentialPersistence {
        self.inner.persistence()
    }
    fn debug_fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CredentialDeleteRefusingStore")
    }
}

#[tokio::test]
async fn credential_delete_failure_restores_inventory() {
    use super::super::types::HttpsOrigin;
    let inner = store();
    let (mut first, _) = actor(&inner);
    let (_, mechanism_id) = create_wrapped(&mut first, "password").await;
    let item = first
        .create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    let refusing: Arc<CredentialStore> = Arc::new(CredentialDeleteRefusingStore {
        inner: Arc::clone(&inner),
    });
    let (mut faulty, _) = actor(&refusing);
    faulty
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    faulty
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("password"),
        })
        .await
        .unwrap();
    assert!(matches!(
        faulty.delete_credential(item.id),
        Err(EnclaveError::KeyringDelete(_))
    ));
    assert_eq!(faulty.list_credentials().unwrap(), vec![item.clone()]);
    assert_eq!(
        faulty
            .resolve_credential(item.id, "https://example.com")
            .unwrap()
            .token
            .0,
        "private-token"
    );
}

#[tokio::test]
async fn credential_corrupt_inventory_is_never_an_empty_list() {
    let store = store();
    let (mut actor, _) = actor(&store);
    create_wrapped(&mut actor, "password").await;
    put(&store, "credentials-v1", b"not-json");
    assert!(matches!(
        actor.list_credentials(),
        Err(EnclaveError::CredentialInventoryCorrupt)
    ));
}

#[tokio::test]
async fn credential_rotation_and_adoption_cleanup() {
    use super::super::types::HttpsOrigin;
    let store = store();
    let (mut actor, _) = actor(&store);
    let (_, mechanism_id) = create_wrapped(&mut actor, "password").await;
    let item = actor
        .create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    actor
        .rotate_root(vec![RotationDecision {
            mechanism_id,
            action: RotationAction::UpdatePassword(secret("next")),
        }])
        .await
        .unwrap();
    assert_eq!(
        actor
            .resolve_credential(item.id, "https://example.com")
            .unwrap()
            .token
            .0,
        "private-token"
    );
    actor.keyring.clear_root_for_adoption().unwrap();
    assert!(raw(&store, "credentials-v1").is_none());
    let mut user = String::from("credential-payload-");
    user.push_str(&item.id.to_string());
    assert!(raw(&store, &user).is_none());
}

#[tokio::test]
async fn credential_pending_transition_is_refused() {
    use super::super::types::HttpsOrigin;
    let store = store();
    let (mut actor, _) = actor(&store);
    let (_, id) = create_wrapped(&mut actor, "password").await;
    let mechanisms = actor.keyring.read_mechanisms().unwrap();
    actor
        .keyring
        .write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Removing { mechanism_id: id },
            mechanisms,
        })
        .unwrap();
    assert!(matches!(
        actor.list_credentials(),
        Err(EnclaveError::CredentialTransitionPending)
    ));
    assert!(matches!(
        actor.create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential()
        ),
        Err(EnclaveError::CredentialTransitionPending)
    ));
}

#[tokio::test]
async fn credential_rename_index_write_failure_preserves_payload() {
    use super::super::types::HttpsOrigin;
    let inner = store();
    let (mut first, _) = actor(&inner);
    let (_, mechanism_id) = create_wrapped(&mut first, "password").await;
    let item = first
        .create_credential(
            "old".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    let mut user = String::from("credential-payload-");
    user.push_str(&item.id.to_string());
    let before = raw(&inner, &user);
    let refusing: Arc<CredentialStore> = Arc::new(PayloadRefusingStore {
        inner: Arc::clone(&inner),
        user: "credentials-v1",
        marker: "new-name",
    });
    let (mut faulty, _) = actor(&refusing);
    faulty
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    faulty
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("password"),
        })
        .await
        .unwrap();
    assert!(matches!(
        faulty.rename_credential(item.id, "new-name".into()),
        Err(EnclaveError::KeyringWrite(_))
    ));
    assert_eq!(raw(&inner, &user), before);
    assert_eq!(
        faulty
            .resolve_credential(item.id, "https://example.com")
            .unwrap()
            .token
            .0,
        "private-token"
    );
    assert_eq!(faulty.list_credentials().unwrap()[0].display_name, "old");
}

#[tokio::test]
async fn credential_rotation_rollback_preserves_old_generation() {
    use super::super::types::HttpsOrigin;
    let inner = store();
    let (mut first, _) = actor(&inner);
    let (_, mechanism_id) = create_wrapped(&mut first, "password").await;
    let item = first
        .create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    let refusing: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&inner),
        fail_seed_delete: false,
    });
    let (mut faulty, _) = actor(&refusing);
    faulty
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    faulty
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("password"),
        })
        .await
        .unwrap();
    assert!(
        faulty
            .rotate_root(vec![RotationDecision {
                mechanism_id,
                action: RotationAction::UpdatePassword(secret("next"))
            }])
            .await
            .is_err()
    );
    let (mut recovered, _) = actor(&inner);
    recovered
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    recovered
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("password"),
        })
        .await
        .unwrap();
    assert_eq!(
        recovered
            .resolve_credential(item.id, "https://example.com")
            .unwrap()
            .token
            .0,
        "private-token"
    );
}

#[tokio::test]
async fn credential_rotation_recovers_after_committed_retirement_interruption() {
    use super::super::types::HttpsOrigin;
    let inner = store();
    let (mut first, _) = actor(&inner);
    let (_, mechanism_id) = create_wrapped(&mut first, "password").await;
    let item = first
        .create_credential(
            "git".into(),
            HttpsOrigin::parse("https://example.com").unwrap(),
            https_credential(),
        )
        .unwrap();
    let refusing: Arc<CredentialStore> = Arc::new(PayloadRefusingStore {
        inner: Arc::clone(&inner),
        user: "mechanisms-v1",
        marker: "\"phase\":\"stable\"",
    });
    let (mut faulty, _) = actor(&refusing);
    faulty
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    faulty
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("password"),
        })
        .await
        .unwrap();
    assert!(
        faulty
            .rotate_root(vec![RotationDecision {
                mechanism_id,
                action: RotationAction::UpdatePassword(secret("next"))
            }])
            .await
            .is_err()
    );
    let pending = faulty.keyring.read_mechanism_state().unwrap();
    assert!(matches!(pending.phase, MechanismPhase::Retiring { .. }));
    let successor_id = pending.mechanisms[0].id;
    let (mut recovered, _) = actor(&inner);
    recovered
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    recovered
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: successor_id,
            passphrase: secret("next"),
        })
        .await
        .unwrap();
    assert_eq!(
        recovered
            .resolve_credential(item.id, "https://example.com")
            .unwrap()
            .token
            .0,
        "private-token"
    );
}

#[test]
fn credential_debug_redacts_both_fields() {
    let mut text = String::new();
    std::fmt::write(&mut text, format_args!("{:?}", https_credential())).unwrap();
    assert!(!text.contains("alice"));
    assert!(!text.contains("private-token"));
}

#[test]
fn certificate_anchor_cannot_be_replaced_by_a_new_root() {
    let store = store();
    let (actor, _broadcasts) = actor(&store);
    let old = super::super::certificates::Anchor {
        public_key: PublicKey(public_key_of(&[7; ROOT_SEED_LEN])),
        domain: DomainId([1; 32]),
    };
    let successor = super::super::certificates::Anchor {
        public_key: PublicKey(public_key_of(&[8; ROOT_SEED_LEN])),
        domain: old.domain,
    };

    actor
        .keyring
        .install_certificate_anchor(&old)
        .expect("original anchor installs");
    assert!(matches!(
        actor.keyring.install_certificate_anchor(&successor),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    assert_eq!(actor.keyring.certificate_anchor().expect("anchor reads"), Some(old));
}

fn raw(store: &Arc<CredentialStore>, user: &str) -> Option<Vec<u8>> {
    let entry = store
        .build(NAMESPACE, user, None)
        .expect("building raw keyring entry");
    match entry.get_secret() {
        Ok(secret) => Some(secret),
        Err(CoreError::NoEntry) => None,
        Err(error) => panic!("unexpected keyring error: {error:?}"),
    }
}

fn mechanism_user(id: Uuid) -> String {
    let mut user = String::from("mechanism-");
    user.push_str(&id.to_string());
    user
}

fn put(store: &Arc<CredentialStore>, user: &str, bytes: &[u8]) {
    store
        .build(NAMESPACE, user, None)
        .expect("building raw keyring entry")
        .set_secret(bytes)
        .expect("writing raw fixture");
}

fn public_key_of(seed: &[u8; ROOT_SEED_LEN]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

fn seed_of(store: &Arc<CredentialStore>) -> [u8; ROOT_SEED_LEN] {
    raw(store, ROOT_SEED_USER)
        .expect("seed entry present")
        .try_into()
        .expect("seed is exactly ROOT_SEED_LEN bytes")
}

fn metadata_bytes(version: u32, holder: RootHolder, public_key: [u8; 32]) -> Vec<u8> {
    serde_json::to_vec(&RootMetadata {
        version,
        holder,
        public_key,
    })
    .expect("encoding fixture metadata")
}

async fn create(actor: &mut Actor) -> [u8; 32] {
    match actor
        .handle_message(EnclaveRequestPayload::CreateRoot { passphrase: None })
        .await
    {
        Ok(EnclaveResponse::RootCreated {
            status: RootStatus::Plaintext { public_key },
        }) => public_key,
        other => panic!("expected plaintext root creation: {other:?}"),
    }
}

/// Creates a passphrase-wrapped root and returns its public key and the mechanism ID.
async fn create_wrapped(actor: &mut Actor, passphrase: &str) -> ([u8; 32], Uuid) {
    let public_key = match actor
        .handle_message(EnclaveRequestPayload::CreateRoot {
            passphrase: Some(secret(passphrase)),
        })
        .await
    {
        Ok(EnclaveResponse::RootCreated {
            status: RootStatus::Unlocked { public_key },
        }) => public_key,
        other => panic!("expected wrapped root creation: {other:?}"),
    };
    let (_, mechanisms) = read_state(actor).await;
    (public_key, mechanisms[0].id)
}

async fn read_state(actor: &mut Actor) -> (RootStatus, Vec<RootMechanism>) {
    match actor
        .handle_message(EnclaveRequestPayload::ReadRootState)
        .await
    {
        Ok(EnclaveResponse::RootStateRead { status, mechanisms }) => (status, mechanisms),
        other => panic!("unexpected read response: {other:?}"),
    }
}

async fn read_status(actor: &mut Actor) -> RootStatus {
    read_state(actor).await.0
}

/// Keyring entry with injectable failures: secret writes can always be refused, deletes optionally.
struct FaultyEntry {
    entry: Entry,
    reject_writes: bool,
    reject_deletes: bool,
}

impl CredentialApi for FaultyEntry {
    fn set_secret(&self, secret: &[u8]) -> CoreResult<()> {
        if self.reject_writes {
            return Err(CoreError::Invalid(
                "fixture".to_owned(),
                "metadata write refused".to_owned(),
            ));
        }
        self.entry.set_secret(secret)
    }

    fn get_secret(&self) -> CoreResult<Vec<u8>> {
        self.entry.get_secret()
    }

    fn delete_credential(&self) -> CoreResult<()> {
        if self.reject_deletes {
            return Err(CoreError::Invalid(
                "fixture".to_owned(),
                "seed delete refused".to_owned(),
            ));
        }
        self.entry.delete_credential()
    }

    /// Returning `None` hands the wrapper back to the caller, as the SDK contract allows.
    fn get_credential(&self) -> CoreResult<Option<Arc<Credential>>> {
        Ok(None)
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        self.entry.get_specifiers()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Store that delegates to the mock store. The root-state entry always refuses writes;
/// with `fail_seed_delete` the seed entry also refuses deletes, blocking compensation.
struct FaultyStore {
    inner: Arc<CredentialStore>,
    fail_seed_delete: bool,
}

impl CredentialStoreApi for FaultyStore {
    fn vendor(&self) -> String {
        self.inner.vendor()
    }

    fn id(&self) -> String {
        self.inner.id()
    }

    fn build(&self, service: &str, user: &str, mods: Option<&HashMap<&str, &str>>) -> CoreResult<Entry> {
        let entry = self.inner.build(service, user, mods)?;
        match user {
            ROOT_STATE_USER => Ok(Entry::new_with_credential(Arc::new(FaultyEntry {
                entry,
                reject_writes: true,
                reject_deletes: false,
            }))),
            ROOT_SEED_USER if self.fail_seed_delete => Ok(Entry::new_with_credential(Arc::new(FaultyEntry {
                entry,
                reject_writes: false,
                reject_deletes: true,
            }))),
            _ => Ok(entry),
        }
    }

    fn search(&self, spec: &HashMap<&str, &str>) -> CoreResult<Vec<Entry>> {
        self.inner.search(spec)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        self.inner.persistence()
    }

    fn debug_fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FaultyStore")
    }
}

#[tokio::test]
async fn load_on_empty_store_reports_rootless_and_writes_nothing() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Rootless
        })
    ));
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert_eq!(raw(&store, ROOT_STATE_USER), None);
}

#[tokio::test]
async fn create_root_mints_one_plaintext_identity_matching_stored_seed() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);

    let public_key = create(&mut actor).await;

    let seed = seed_of(&store);
    assert_eq!(public_key, public_key_of(&seed));
    assert_eq!(raw(&store, ROOT_SEED_USER).map(|seed| seed.len()), Some(32));
    let metadata: RootMetadata =
        serde_json::from_slice(&raw(&store, ROOT_STATE_USER).expect("metadata written")).expect("metadata decodes");
    assert_eq!(
        metadata,
        RootMetadata {
            version: 1,
            holder: RootHolder::Plaintext,
            public_key,
        }
    );
}

#[tokio::test]
async fn reload_preserves_public_identity_without_minting() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let created = create(&mut first).await;
    let seed_before = raw(&store, ROOT_SEED_USER);
    let metadata_before = raw(&store, ROOT_STATE_USER);
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let loaded = match reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
    {
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Plaintext { public_key },
        }) => public_key,
        other => panic!("expected plaintext root load: {other:?}"),
    };

    assert_eq!(loaded, created);
    assert_eq!(raw(&store, ROOT_SEED_USER), seed_before);
    assert_eq!(raw(&store, ROOT_STATE_USER), metadata_before);
}

#[tokio::test]
async fn repeated_create_refuses_and_leaves_original_records_unchanged() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    let original = create(&mut actor).await;
    let seed_before = raw(&store, ROOT_SEED_USER);
    let metadata_before = raw(&store, ROOT_STATE_USER);

    let second = actor
        .handle_message(EnclaveRequestPayload::CreateRoot { passphrase: None })
        .await;

    assert!(matches!(second, Err(EnclaveError::RootAlreadyExists)));
    assert_eq!(raw(&store, ROOT_SEED_USER), seed_before);
    assert_eq!(raw(&store, ROOT_STATE_USER), metadata_before);
    assert!(matches!(
        read_status(&mut actor).await,
        RootStatus::Plaintext { public_key } if public_key == original
    ));
}

#[tokio::test]
async fn lock_on_rootless_store_reports_not_found_and_writes_nothing() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LockRoot).await;

    assert!(matches!(response, Err(EnclaveError::RootNotFound)));
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert_eq!(raw(&store, ROOT_STATE_USER), None);
}

#[tokio::test]
async fn lock_on_plaintext_root_refuses_and_never_reports_locked() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    let original = create(&mut actor).await;

    let response = actor.handle_message(EnclaveRequestPayload::LockRoot).await;

    assert!(matches!(response, Err(EnclaveError::RootNotLockable)));
    assert!(matches!(
        read_status(&mut actor).await,
        RootStatus::Plaintext { public_key } if public_key == original
    ));
}

#[tokio::test]
async fn seed_without_metadata_refuses_load() {
    let store = store();
    put(&store, ROOT_SEED_USER, &[7u8; ROOT_SEED_LEN]);
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::SeedWithoutMetadata
        })
    ));
}

#[tokio::test]
async fn metadata_without_seed_refuses_load() {
    let store = store();
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::Plaintext, public_key_of(&[7u8; ROOT_SEED_LEN])),
    );
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MetadataWithoutSeed
        })
    ));
}

#[tokio::test]
async fn malformed_metadata_refuses_load() {
    let store = store();
    put(&store, ROOT_SEED_USER, &[7u8; ROOT_SEED_LEN]);
    put(&store, ROOT_STATE_USER, b"not-json");
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(response, Err(EnclaveError::MetadataDecode(_))));
}

#[tokio::test]
async fn unsupported_metadata_version_refuses_load() {
    let store = store();
    let seed = [7u8; ROOT_SEED_LEN];
    put(&store, ROOT_SEED_USER, &seed);
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(2, RootHolder::Plaintext, public_key_of(&seed)),
    );
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::UnsupportedVersion
        })
    ));
}

/// A wrapped record must not sit beside a plaintext seed; that pairing is refused, not loaded.
#[tokio::test]
async fn wrapped_holder_with_plaintext_seed_refuses_load() {
    let store = store();
    let seed = [7u8; ROOT_SEED_LEN];
    put(&store, ROOT_SEED_USER, &seed);
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::WrappedLocked, public_key_of(&seed)),
    );
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::UnexpectedPlaintextSeed
        })
    ));
}

#[tokio::test]
async fn wrapped_unlocked_holder_is_never_accepted() {
    let store = store();
    let seed = [7u8; ROOT_SEED_LEN];
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::WrappedUnlocked, public_key_of(&seed)),
    );
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(response, Err(EnclaveError::RootHolderUnsupported)));
}

#[tokio::test]
async fn wrong_seed_length_refuses_load() {
    let store = store();
    put(&store, ROOT_SEED_USER, &[7u8; ROOT_SEED_LEN - 1]);
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::Plaintext, public_key_of(&[7u8; ROOT_SEED_LEN])),
    );
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::SeedLength
        })
    ));
}

#[tokio::test]
async fn seed_not_matching_recorded_public_key_refuses_load() {
    let store = store();
    put(&store, ROOT_SEED_USER, &[7u8; ROOT_SEED_LEN]);
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::Plaintext, public_key_of(&[8u8; ROOT_SEED_LEN])),
    );
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::PublicKeyMismatch
        })
    ));
}

#[tokio::test]
async fn metadata_write_failure_removes_new_seed_and_returns_write_error() {
    let inner = store();
    let wrapped: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&inner),
        fail_seed_delete: false,
    });
    let (mut actor, _broadcasts) = actor(&wrapped);

    let response = actor
        .handle_message(EnclaveRequestPayload::CreateRoot { passphrase: None })
        .await;

    assert!(matches!(response, Err(EnclaveError::KeyringWrite(_))));
    assert_eq!(raw(&inner, ROOT_SEED_USER), None);
    assert_eq!(raw(&inner, ROOT_STATE_USER), None);
    assert!(matches!(read_status(&mut actor).await, RootStatus::Rootless));
}

#[tokio::test]
async fn metadata_write_and_seed_delete_failure_reports_compensation_failed_and_keeps_seed() {
    let inner = store();
    let wrapped: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&inner),
        fail_seed_delete: true,
    });
    let (mut actor, _broadcasts) = actor(&wrapped);

    let response = actor
        .handle_message(EnclaveRequestPayload::CreateRoot { passphrase: None })
        .await;

    assert!(matches!(response, Err(EnclaveError::CreateCompensationFailed)));
    assert_eq!(raw(&inner, ROOT_SEED_USER).map(|seed| seed.len()), Some(ROOT_SEED_LEN));
    assert_eq!(raw(&inner, ROOT_STATE_USER), None);
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::ReadRootState)
            .await,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::SeedWithoutMetadata
        })
    ));
}

#[tokio::test]
async fn encrypted_create_writes_no_plaintext_seed_and_starts_unlocked() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);

    let (public_key, mechanism_id) = create_wrapped(&mut actor, "correct horse").await;

    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    let metadata: RootMetadata =
        serde_json::from_slice(&raw(&store, ROOT_STATE_USER).expect("metadata written")).expect("metadata decodes");
    assert_eq!(metadata.holder, RootHolder::WrappedLocked);
    assert_eq!(metadata.public_key, public_key);
    assert!(raw(&store, &mechanism_user(mechanism_id)).is_some());
    assert!(matches!(
        read_status(&mut actor).await,
        RootStatus::Unlocked { public_key: observed } if observed == public_key
    ));
}

#[tokio::test]
async fn encrypted_root_reloads_locked_and_unlocks_to_the_same_identity() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let loaded = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;
    assert!(matches!(
        loaded,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Locked { public_key: observed }
        }) if observed == public_key
    ));

    let unlocked = reloaded
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("correct horse"),
        })
        .await;
    assert!(matches!(
        unlocked,
        Ok(EnclaveResponse::RootUnlocked {
            status: RootStatus::Unlocked { public_key: observed }
        }) if observed == public_key
    ));
}

#[tokio::test]
async fn wrong_passphrase_leaves_the_root_locked() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");

    let response = reloaded
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id,
            passphrase: secret("wrong horse"),
        })
        .await;

    assert!(matches!(response, Err(EnclaveError::WrongPassphrase)));
    assert!(matches!(
        read_status(&mut reloaded).await,
        RootStatus::Locked { public_key: observed } if observed == public_key
    ));
}

#[tokio::test]
async fn lock_drops_the_unlocked_key_and_repeats_idempotently() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    let (public_key, _mechanism_id) = create_wrapped(&mut actor, "correct horse").await;

    for _ in 0..2 {
        let response = actor.handle_message(EnclaveRequestPayload::LockRoot).await;
        assert!(matches!(
            response,
            Ok(EnclaveResponse::RootLocked {
                status: RootStatus::Locked { public_key: observed }
            }) if observed == public_key
        ));
    }
}

#[tokio::test]
async fn unlock_with_unindexed_mechanism_is_refused() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    create_wrapped(&mut first, "correct horse").await;
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");

    let response = reloaded
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: Uuid::new_v4(),
            passphrase: secret("correct horse"),
        })
        .await;

    assert!(matches!(response, Err(EnclaveError::MechanismNotFound)));
}

#[tokio::test]
async fn unlock_on_plaintext_root_is_refused() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    create(&mut actor).await;

    let response = actor
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: Uuid::new_v4(),
            passphrase: secret("correct horse"),
        })
        .await;

    assert!(matches!(response, Err(EnclaveError::RootNotUnlockable)));
}

#[tokio::test]
async fn empty_passphrase_refuses_create_and_writes_nothing() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);

    let response = actor
        .handle_message(EnclaveRequestPayload::CreateRoot {
            passphrase: Some(secret("")),
        })
        .await;

    assert!(matches!(response, Err(EnclaveError::PassphraseEmpty)));
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert_eq!(raw(&store, ROOT_STATE_USER), None);
    assert!(matches!(read_status(&mut actor).await, RootStatus::Rootless));
}

#[tokio::test]
async fn repeated_encrypted_create_refuses_and_keeps_the_original_root() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    let (public_key, _mechanism_id) = create_wrapped(&mut actor, "correct horse").await;
    let metadata_before = raw(&store, ROOT_STATE_USER);

    let response = actor
        .handle_message(EnclaveRequestPayload::CreateRoot {
            passphrase: Some(secret("other horse")),
        })
        .await;

    assert!(matches!(response, Err(EnclaveError::RootAlreadyExists)));
    assert_eq!(raw(&store, ROOT_STATE_USER), metadata_before);
    assert!(matches!(
        read_status(&mut actor).await,
        RootStatus::Unlocked { public_key: observed } if observed == public_key
    ));
}

#[test]
fn passphrase_debug_output_is_redacted() {
    let mut output = String::new();
    std::fmt::write(&mut output, format_args!("{:?}", secret("hunter2"))).unwrap();
    assert_eq!(output, "<redacted>");
}

fn remove(store: &Arc<CredentialStore>, user: &str) {
    store
        .build(NAMESPACE, user, None)
        .expect("building raw keyring entry")
        .delete_credential()
        .expect("removing raw fixture");
}

/// Plaintext root with a passphrase mechanism indexed beside it: the mixed state is refused.
#[tokio::test]
async fn plaintext_root_beside_mechanism_index_refuses_load() {
    let store = store();
    let (mut plaintext, _broadcasts) = actor(&store);
    create(&mut plaintext).await;
    let index = serde_json::json!({"version": 1, "phase": "stable", "mechanisms": [{"id": Uuid::new_v4().to_string(), "label": "Passphrase", "created_at": 1}]}).to_string();
    put(&store, "mechanisms-v1", index.as_bytes());
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let response = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MechanismWithPlaintextRoot
        })
    ));
}

/// A wrapped root whose indexed blob is gone refuses load; no passphrase is requested.
#[tokio::test]
async fn missing_indexed_blob_refuses_load() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (_public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    remove(&store, &mechanism_user(mechanism_id));
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let response = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MetadataWithoutSeed
        })
    ));
}

/// An undecodable indexed blob refuses load with a decode error, not a silent Locked root.
#[tokio::test]
async fn corrupt_indexed_blob_refuses_load() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (_public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    put(&store, &mechanism_user(mechanism_id), b"not-json");
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let response = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(response, Err(EnclaveError::MetadataDecode(_))));
}

/// An indexed blob with an unknown encryption version refuses load.
#[tokio::test]
async fn unsupported_indexed_blob_version_refuses_load() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (_public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let user = mechanism_user(mechanism_id);
    let mut blob: serde_json::Value =
        serde_json::from_slice(&raw(&store, &user).expect("blob written")).expect("blob decodes");
    blob["version"] = serde_json::json!(2);
    put(&store, &user, &serde_json::to_vec(&blob).expect("blob encodes"));
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let response = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::UnsupportedVersion
        })
    ));
}

/// An indexed blob with a truncated ciphertext refuses load as structurally invalid.
#[tokio::test]
async fn truncated_indexed_blob_refuses_load() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (_public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let user = mechanism_user(mechanism_id);
    let mut blob: serde_json::Value =
        serde_json::from_slice(&raw(&store, &user).expect("blob written")).expect("blob decodes");
    blob["ciphertext"] = serde_json::json!([1, 2, 3]);
    put(&store, &user, &serde_json::to_vec(&blob).expect("blob encodes"));
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let response = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MechanismBlobInvalid
        })
    ));
}

/// Adds a passphrase mechanism to the actor's unlocked root.
async fn add_mechanism(actor: &mut Actor, label: &str, passphrase: &str) -> Result<RootMechanism, EnclaveError> {
    match actor
        .handle_message(EnclaveRequestPayload::AddPasswordMechanism {
            label: label.to_owned(),
            passphrase: secret(passphrase),
        })
        .await
    {
        Ok(EnclaveResponse::MechanismAdded { mechanism, .. }) => Ok(mechanism),
        Err(error) => Err(error),
        other => panic!("unexpected add response: {other:?}"),
    }
}

/// Store that refuses every write to the mechanism index while leaving blobs and reads intact.
struct IndexRefusingStore {
    inner: Arc<CredentialStore>,
}

impl CredentialStoreApi for IndexRefusingStore {
    fn vendor(&self) -> String {
        self.inner.vendor()
    }

    fn id(&self) -> String {
        self.inner.id()
    }

    fn build(&self, service: &str, user: &str, mods: Option<&HashMap<&str, &str>>) -> CoreResult<Entry> {
        let entry = self.inner.build(service, user, mods)?;
        match user {
            "mechanisms-v1" => Ok(Entry::new_with_credential(Arc::new(FaultyEntry {
                entry,
                reject_writes: true,
                reject_deletes: false,
            }))),
            _ => Ok(entry),
        }
    }

    fn search(&self, spec: &HashMap<&str, &str>) -> CoreResult<Vec<Entry>> {
        self.inner.search(spec)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        self.inner.persistence()
    }

    fn debug_fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("IndexRefusingStore")
    }
}

#[tokio::test]
async fn second_passphrase_unlocks_the_same_identity() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, first_id) = create_wrapped(&mut first, "correct horse").await;

    let added = add_mechanism(&mut first, "Backup", "battery staple")
        .await
        .expect("second mechanism adds");

    assert_eq!(added.label, "Backup");
    let (status, mechanisms) = read_state(&mut first).await;
    assert!(matches!(
        status,
        RootStatus::Unlocked { public_key: observed } if observed == public_key
    ));
    assert_eq!(
        mechanisms
            .iter()
            .map(|mechanism| mechanism.id)
            .collect::<Vec<_>>(),
        vec![first_id, added.id]
    );
    for (id, passphrase) in [(first_id, "correct horse"), (added.id, "battery staple")] {
        let (mut reloaded, _reloaded_broadcasts) = actor(&store);
        reloaded
            .handle_message(EnclaveRequestPayload::LoadRoot)
            .await
            .expect("loads locked");

        let unlocked = reloaded
            .handle_message(EnclaveRequestPayload::UnlockRoot {
                mechanism_id: id,
                passphrase: secret(passphrase),
            })
            .await;

        assert!(matches!(
            unlocked,
            Ok(EnclaveResponse::RootUnlocked {
                status: RootStatus::Unlocked { public_key: observed }
            }) if observed == public_key
        ));
    }
}

#[tokio::test]
async fn wrong_passphrase_for_added_mechanism_leaves_root_locked() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, _first_id) = create_wrapped(&mut first, "correct horse").await;
    let added = add_mechanism(&mut first, "Backup", "battery staple")
        .await
        .expect("second mechanism adds");
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");

    let response = reloaded
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: added.id,
            passphrase: secret("wrong horse"),
        })
        .await;

    assert!(matches!(response, Err(EnclaveError::WrongPassphrase)));
    assert!(matches!(
        read_status(&mut reloaded).await,
        RootStatus::Locked { public_key: observed } if observed == public_key
    ));
}

#[tokio::test]
async fn adding_while_locked_is_refused_and_leaves_index_unchanged() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    create_wrapped(&mut first, "correct horse").await;
    let index_before = raw(&store, "mechanisms-v1");
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");

    let response = add_mechanism(&mut reloaded, "Backup", "battery staple").await;

    assert!(matches!(response, Err(EnclaveError::RootNotUnlocked)));
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
}

#[tokio::test]
async fn adding_with_empty_label_or_passphrase_is_refused() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    create_wrapped(&mut first, "correct horse").await;

    assert!(matches!(
        add_mechanism(&mut first, "   ", "battery staple").await,
        Err(EnclaveError::MechanismLabelEmpty)
    ));
    assert!(matches!(
        add_mechanism(&mut first, "Backup", "").await,
        Err(EnclaveError::PassphraseEmpty)
    ));
    assert_eq!(read_state(&mut first).await.1.len(), 1);
}

#[tokio::test]
async fn index_write_failure_keeps_original_mechanism() {
    let inner = store();
    let (mut first, _first_broadcasts) = actor(&inner);
    let (public_key, original_id) = create_wrapped(&mut first, "correct horse").await;
    let index_before = raw(&inner, "mechanisms-v1");
    let wrapped: Arc<CredentialStore> = Arc::new(IndexRefusingStore {
        inner: Arc::clone(&inner),
    });
    let (mut reloaded, _reloaded_broadcasts) = actor(&wrapped);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");
    reloaded
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: original_id,
            passphrase: secret("correct horse"),
        })
        .await
        .expect("original passphrase unlocks");

    let response = add_mechanism(&mut reloaded, "Backup", "battery staple").await;

    assert!(matches!(response, Err(EnclaveError::KeyringWrite(_))));
    assert_eq!(raw(&inner, "mechanisms-v1"), index_before);
    let (status, mechanisms) = read_state(&mut reloaded).await;
    assert!(matches!(
        status,
        RootStatus::Unlocked { public_key: observed } if observed == public_key
    ));
    assert_eq!(
        mechanisms
            .iter()
            .map(|mechanism| mechanism.id)
            .collect::<Vec<_>>(),
        vec![original_id]
    );
}

/// Entry that refuses writes whose payload contains `marker`; other writes and all reads pass through.
struct PayloadRefusingEntry {
    entry: Entry,
    marker: &'static str,
}

impl CredentialApi for PayloadRefusingEntry {
    fn set_secret(&self, secret: &[u8]) -> CoreResult<()> {
        if secret
            .windows(self.marker.len())
            .any(|window| window == self.marker.as_bytes())
        {
            return Err(CoreError::Invalid(
                "fixture".to_owned(),
                "payload write refused".to_owned(),
            ));
        }
        self.entry.set_secret(secret)
    }

    fn get_secret(&self) -> CoreResult<Vec<u8>> {
        self.entry.get_secret()
    }

    fn delete_credential(&self) -> CoreResult<()> {
        self.entry.delete_credential()
    }

    fn get_credential(&self) -> CoreResult<Option<Arc<Credential>>> {
        Ok(None)
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        self.entry.get_specifiers()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Store that refuses writes to `user` whose payload contains `marker`.
struct PayloadRefusingStore {
    inner: Arc<CredentialStore>,
    user: &'static str,
    marker: &'static str,
}

impl CredentialStoreApi for PayloadRefusingStore {
    fn vendor(&self) -> String {
        self.inner.vendor()
    }

    fn id(&self) -> String {
        self.inner.id()
    }

    fn build(&self, service: &str, user: &str, mods: Option<&HashMap<&str, &str>>) -> CoreResult<Entry> {
        let entry = self.inner.build(service, user, mods)?;
        if user == self.user {
            return Ok(Entry::new_with_credential(Arc::new(PayloadRefusingEntry {
                entry,
                marker: self.marker,
            })));
        }
        Ok(entry)
    }

    fn search(&self, spec: &HashMap<&str, &str>) -> CoreResult<Vec<Entry>> {
        self.inner.search(spec)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        self.inner.persistence()
    }

    fn debug_fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PayloadRefusingStore")
    }
}

/// Store whose seed entry refuses deletes; every other operation passes through.
struct SeedDeleteRefusingStore {
    inner: Arc<CredentialStore>,
}

impl CredentialStoreApi for SeedDeleteRefusingStore {
    fn vendor(&self) -> String {
        self.inner.vendor()
    }

    fn id(&self) -> String {
        self.inner.id()
    }

    fn build(&self, service: &str, user: &str, mods: Option<&HashMap<&str, &str>>) -> CoreResult<Entry> {
        let entry = self.inner.build(service, user, mods)?;
        match user {
            ROOT_SEED_USER => Ok(Entry::new_with_credential(Arc::new(FaultyEntry {
                entry,
                reject_writes: false,
                reject_deletes: true,
            }))),
            _ => Ok(entry),
        }
    }

    fn search(&self, spec: &HashMap<&str, &str>) -> CoreResult<Vec<Entry>> {
        self.inner.search(spec)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        self.inner.persistence()
    }

    fn debug_fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SeedDeleteRefusingStore")
    }
}

/// Fresh actor over `store` that has loaded, so pending refusals are observed through the public path.
async fn fresh_loaded(store: &Arc<CredentialStore>) -> Actor {
    let (mut loaded, _broadcasts) = actor(store);
    let _ = loaded.handle_message(EnclaveRequestPayload::LoadRoot).await;
    loaded
}

fn is_pending(response: &Result<EnclaveResponse, EnclaveError>) -> bool {
    matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MechanismTransitionPending
        })
    )
}

#[tokio::test]
async fn plaintext_root_wraps_into_the_same_identity() {
    let store = store();
    let (mut plain, _broadcasts) = actor(&store);
    let original = create(&mut plain).await;

    let added = add_mechanism(&mut plain, "Backup", "battery staple")
        .await
        .expect("migration completes");

    assert_eq!(added.label, "Backup");
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    let metadata: RootMetadata =
        serde_json::from_slice(&raw(&store, ROOT_STATE_USER).expect("metadata present")).expect("metadata decodes");
    assert_eq!(metadata.holder, RootHolder::WrappedLocked);
    assert_eq!(metadata.public_key, original);
    assert!(matches!(
        read_status(&mut plain).await,
        RootStatus::Unlocked { public_key } if public_key == original
    ));
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");
    let unlocked = reloaded
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: added.id,
            passphrase: secret("battery staple"),
        })
        .await;
    assert!(matches!(
        unlocked,
        Ok(EnclaveResponse::RootUnlocked {
            status: RootStatus::Unlocked { public_key }
        }) if public_key == original
    ));
}

#[tokio::test]
async fn metadata_failure_during_migration_keeps_pending_and_retry_recovers() {
    let inner = store();
    let (mut plain, _broadcasts) = actor(&inner);
    let original = create(&mut plain).await;
    let seed_before = raw(&inner, ROOT_SEED_USER);
    let wrapped: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&inner),
        fail_seed_delete: false,
    });
    let (mut faulty, _faulty_broadcasts) = actor(&wrapped);

    let response = add_mechanism(&mut faulty, "Backup", "battery staple").await;

    assert!(matches!(response, Err(EnclaveError::KeyringWrite(_))));
    assert_eq!(raw(&inner, ROOT_SEED_USER), seed_before);
    let mut fresh = fresh_loaded(&inner).await;
    assert!(is_pending(&fresh.handle_message(EnclaveRequestPayload::LoadRoot).await));
    assert!(is_pending(
        &fresh
            .handle_message(EnclaveRequestPayload::ReadRootState)
            .await
    ));

    add_mechanism(&mut fresh, "Backup", "battery staple")
        .await
        .expect("retry resumes the same mechanism");

    assert_eq!(raw(&inner, ROOT_SEED_USER), None);
    assert!(matches!(
        read_status(&mut fresh).await,
        RootStatus::Unlocked { public_key } if public_key == original
    ));
}

#[tokio::test]
async fn seed_delete_failure_keeps_pending_and_retry_completes() {
    let inner = store();
    let (mut plain, _broadcasts) = actor(&inner);
    let original = create(&mut plain).await;
    let wrapped: Arc<CredentialStore> = Arc::new(SeedDeleteRefusingStore {
        inner: Arc::clone(&inner),
    });
    let (mut faulty, _faulty_broadcasts) = actor(&wrapped);

    let response = add_mechanism(&mut faulty, "Backup", "battery staple").await;

    assert!(matches!(response, Err(EnclaveError::KeyringDelete(_))));
    assert!(raw(&inner, ROOT_SEED_USER).is_some());
    let mut fresh = fresh_loaded(&inner).await;
    assert!(is_pending(&fresh.handle_message(EnclaveRequestPayload::LoadRoot).await));

    add_mechanism(&mut fresh, "Backup", "battery staple")
        .await
        .expect("retry removes the plaintext seed");

    assert_eq!(raw(&inner, ROOT_SEED_USER), None);
    assert!(matches!(
        read_status(&mut fresh).await,
        RootStatus::Unlocked { public_key } if public_key == original
    ));
}

#[tokio::test]
async fn stable_index_failure_keeps_pending_and_retry_completes() {
    let inner = store();
    let (mut plain, _broadcasts) = actor(&inner);
    let original = create(&mut plain).await;
    let wrapped: Arc<CredentialStore> = Arc::new(PayloadRefusingStore {
        inner: Arc::clone(&inner),
        user: "mechanisms-v1",
        marker: "\"phase\":\"stable\"",
    });
    let (mut faulty, _faulty_broadcasts) = actor(&wrapped);

    let response = add_mechanism(&mut faulty, "Backup", "battery staple").await;

    assert!(matches!(response, Err(EnclaveError::KeyringWrite(_))));
    assert_eq!(raw(&inner, ROOT_SEED_USER), None);
    let mut fresh = fresh_loaded(&inner).await;
    assert!(is_pending(&fresh.handle_message(EnclaveRequestPayload::LoadRoot).await));

    add_mechanism(&mut fresh, "Backup", "battery staple")
        .await
        .expect("retry publishes the stable index");

    assert!(matches!(
        read_status(&mut fresh).await,
        RootStatus::Unlocked { public_key } if public_key == original
    ));
}

#[tokio::test]
async fn wrong_retry_passphrase_preserves_pending_data() {
    let inner = store();
    let (mut plain, _broadcasts) = actor(&inner);
    create(&mut plain).await;
    let wrapped: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&inner),
        fail_seed_delete: false,
    });
    let (mut faulty, _faulty_broadcasts) = actor(&wrapped);
    add_mechanism(&mut faulty, "Backup", "battery staple")
        .await
        .expect_err("metadata write is refused");
    let seed_before = raw(&inner, ROOT_SEED_USER);
    let index_before = raw(&inner, "mechanisms-v1");
    let mut fresh = fresh_loaded(&inner).await;

    let response = add_mechanism(&mut fresh, "Backup", "wrong horse").await;

    assert!(matches!(response, Err(EnclaveError::WrongPassphrase)));
    assert_eq!(raw(&inner, ROOT_SEED_USER), seed_before);
    assert_eq!(raw(&inner, "mechanisms-v1"), index_before);
    assert!(is_pending(&fresh.handle_message(EnclaveRequestPayload::LoadRoot).await));
}

#[tokio::test]
async fn retry_wraps_the_remaining_seed_when_the_blob_is_missing() {
    let store = store();
    let (mut plain, _broadcasts) = actor(&store);
    let original = create(&mut plain).await;
    let id = Uuid::new_v4();
    put(
        &store,
        "mechanisms-v1",
        serde_json::json!({"version": 1, "phase": {"migrating": {"mechanism_id": id.to_string()}}, "mechanisms": [{"id": id.to_string(), "label": "Passphrase", "created_at": 1}]}).to_string()
        .as_bytes(),
    );
    let mut fresh = fresh_loaded(&store).await;

    add_mechanism(&mut fresh, "Passphrase", "correct horse")
        .await
        .expect("retry wraps the same seed");

    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert!(raw(&store, &mechanism_user(id)).is_some());
    assert!(matches!(
        read_status(&mut fresh).await,
        RootStatus::Unlocked { public_key } if public_key == original
    ));
}

#[tokio::test]
async fn pending_without_blob_or_seed_refuses_and_never_mints() {
    let store = store();
    let id = Uuid::new_v4();
    put(
        &store,
        "mechanisms-v1",
        serde_json::json!({"version": 1, "phase": {"migrating": {"mechanism_id": id.to_string()}}, "mechanisms": [{"id": id.to_string(), "label": "Passphrase", "created_at": 1}]}).to_string()
        .as_bytes(),
    );
    let mut fresh = fresh_loaded(&store).await;

    assert!(is_pending(&fresh.handle_message(EnclaveRequestPayload::LoadRoot).await));
    let retry = add_mechanism(&mut fresh, "Passphrase", "correct horse").await;

    assert!(matches!(
        retry,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MechanismTransitionPending
        })
    ));
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert_eq!(raw(&store, ROOT_STATE_USER), None);
}

#[tokio::test]
async fn interrupted_wrapped_creation_is_pending_not_rootless() {
    let inner = store();
    let wrapped: Arc<CredentialStore> = Arc::new(FaultyStore {
        inner: Arc::clone(&inner),
        fail_seed_delete: false,
    });
    let (mut creating, _creating_broadcasts) = actor(&wrapped);

    let created = creating
        .handle_message(EnclaveRequestPayload::CreateRoot {
            passphrase: Some(secret("correct horse")),
        })
        .await;
    assert!(matches!(created, Err(EnclaveError::KeyringWrite(_))));

    let mut fresh = fresh_loaded(&inner).await;
    assert!(is_pending(&fresh.handle_message(EnclaveRequestPayload::LoadRoot).await));
    assert_eq!(raw(&inner, ROOT_SEED_USER), None);

    add_mechanism(&mut fresh, "Passphrase", "correct horse")
        .await
        .expect("retry recovers the wrapped root");

    let public_key = match read_status(&mut fresh).await {
        RootStatus::Unlocked { public_key } => public_key,
        other => panic!("expected unlocked after retry: {other:?}"),
    };
    let (mut reloaded, _reloaded_broadcasts) = actor(&inner);
    assert!(matches!(
        reloaded.handle_message(EnclaveRequestPayload::LoadRoot).await,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Locked { public_key: observed }
        }) if observed == public_key
    ));
}

/// Store whose mechanism blob entries refuse deletes; every other operation passes through.
struct BlobDeleteRefusingStore {
    inner: Arc<CredentialStore>,
}

impl CredentialStoreApi for BlobDeleteRefusingStore {
    fn vendor(&self) -> String {
        self.inner.vendor()
    }

    fn id(&self) -> String {
        self.inner.id()
    }

    fn build(&self, service: &str, user: &str, mods: Option<&HashMap<&str, &str>>) -> CoreResult<Entry> {
        let entry = self.inner.build(service, user, mods)?;
        if user.starts_with("mechanism-") {
            return Ok(Entry::new_with_credential(Arc::new(FaultyEntry {
                entry,
                reject_writes: false,
                reject_deletes: true,
            })));
        }
        Ok(entry)
    }

    fn search(&self, spec: &HashMap<&str, &str>) -> CoreResult<Vec<Entry>> {
        self.inner.search(spec)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        self.inner.persistence()
    }

    fn debug_fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BlobDeleteRefusingStore")
    }
}

/// Removes one mechanism through the actor's public request path.
async fn remove_request(actor: &mut Actor, mechanism_id: Uuid) -> Result<RootStatus, EnclaveError> {
    match actor
        .handle_message(EnclaveRequestPayload::RemoveMechanism { mechanism_id })
        .await
    {
        Ok(EnclaveResponse::MechanismRemoved { status }) => Ok(status),
        Err(error) => Err(error),
        other => panic!("unexpected removal response: {other:?}"),
    }
}

#[tokio::test]
async fn non_last_removal_keeps_the_other_password() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, first_id) = create_wrapped(&mut first, "correct horse").await;
    let added = add_mechanism(&mut first, "Backup", "battery staple")
        .await
        .expect("second mechanism adds");

    let status = remove_request(&mut first, first_id).await;

    assert!(matches!(
        status,
        Ok(RootStatus::Unlocked { public_key: observed }) if observed == public_key
    ));
    assert_eq!(raw(&store, &mechanism_user(first_id)), None);
    let (_, mechanisms) = read_state(&mut first).await;
    assert_eq!(
        mechanisms
            .iter()
            .map(|mechanism| mechanism.id)
            .collect::<Vec<_>>(),
        vec![added.id]
    );
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");
    assert!(matches!(
        reloaded
            .handle_message(EnclaveRequestPayload::UnlockRoot {
                mechanism_id: added.id,
                passphrase: secret("battery staple"),
            })
            .await,
        Ok(EnclaveResponse::RootUnlocked {
            status: RootStatus::Unlocked { public_key: observed }
        }) if observed == public_key
    ));
    assert!(matches!(
        reloaded
            .handle_message(EnclaveRequestPayload::UnlockRoot {
                mechanism_id: first_id,
                passphrase: secret("correct horse"),
            })
            .await,
        Err(EnclaveError::MechanismNotFound)
    ));
}

#[tokio::test]
async fn last_removal_refuses_when_peer_status_is_unavailable_before_mutation() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let index_before = raw(&store, "mechanisms-v1");
    let blob_before = raw(&store, &mechanism_user(mechanism_id));

    let response = remove_request(&mut first, mechanism_id).await;

    assert!(matches!(response, Err(EnclaveError::PeerStatusUnavailable)));
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(raw(&store, &mechanism_user(mechanism_id)), blob_before);
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert!(matches!(
        read_status(&mut first).await,
        RootStatus::Unlocked { public_key: observed } if observed == public_key
    ));
}

/// A persisted last-mechanism removal with the plaintext seed already durable finishes as the same plaintext root.
#[tokio::test]
async fn load_finishes_last_removal_as_the_same_plaintext_identity() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let blob: EncryptedKeyBlob =
        serde_json::from_slice(&raw(&store, &mechanism_user(mechanism_id)).expect("blob written"))
            .expect("blob decodes");
    let seed = decrypt_root_seed(&blob, b"correct horse").expect("seed opens");
    put(&store, ROOT_SEED_USER, &seed[..]);
    put(
        &store,
        "mechanisms-v1",
        serde_json::json!({"version": 1, "phase": {"removing": {"mechanism_id": mechanism_id.to_string()}}, "mechanisms": [{"id": mechanism_id.to_string(), "label": "Passphrase", "created_at": 1}]}).to_string()
        .as_bytes(),
    );
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let loaded = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(
        loaded,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Plaintext { public_key: observed }
        }) if observed == public_key
    ));
    assert_eq!(raw(&store, &mechanism_user(mechanism_id)), None);
    let metadata: RootMetadata =
        serde_json::from_slice(&raw(&store, ROOT_STATE_USER).expect("metadata present")).expect("metadata decodes");
    assert_eq!(metadata.holder, RootHolder::Plaintext);
    assert_eq!(metadata.public_key, public_key);
}

/// A persisted last-mechanism removal with no plaintext seed rolls back; the wrapped root stays locked.
#[tokio::test]
async fn load_rolls_back_last_removal_when_no_seed_was_written() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    put(
        &store,
        "mechanisms-v1",
        serde_json::json!({"version": 1, "phase": {"removing": {"mechanism_id": mechanism_id.to_string()}}, "mechanisms": [{"id": mechanism_id.to_string(), "label": "Passphrase", "created_at": 1}]}).to_string()
        .as_bytes(),
    );
    let (mut reloaded, _reloaded_broadcasts) = actor(&store);

    let loaded = reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await;

    assert!(matches!(
        loaded,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Locked { public_key: observed }
        }) if observed == public_key
    ));
    assert!(raw(&store, &mechanism_user(mechanism_id)).is_some());
    let index = String::from_utf8(raw(&store, "mechanisms-v1").expect("index present")).expect("index is utf8");
    assert!(index.contains("\"phase\":\"stable\""));
}

/// A blob deletion refused mid-removal leaves the intent pending; a fresh load finishes it.
#[tokio::test]
async fn failed_blob_deletion_recovers_on_fresh_load() {
    let inner = store();
    let (mut first, _first_broadcasts) = actor(&inner);
    let (public_key, first_id) = create_wrapped(&mut first, "correct horse").await;
    let added = add_mechanism(&mut first, "Backup", "battery staple")
        .await
        .expect("second mechanism adds");
    let wrapped: Arc<CredentialStore> = Arc::new(BlobDeleteRefusingStore {
        inner: Arc::clone(&inner),
    });
    let (mut faulty, _faulty_broadcasts) = actor(&wrapped);
    faulty
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");
    faulty
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: first_id,
            passphrase: secret("correct horse"),
        })
        .await
        .expect("unlocks");

    let response = remove_request(&mut faulty, first_id).await;

    assert!(matches!(response, Err(EnclaveError::KeyringDelete(_))));
    let (mut fresh, _fresh_broadcasts) = actor(&inner);
    let loaded = fresh.handle_message(EnclaveRequestPayload::LoadRoot).await;
    assert!(matches!(
        loaded,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Locked { public_key: observed }
        }) if observed == public_key
    ));
    assert_eq!(raw(&inner, &mechanism_user(first_id)), None);
    let (_, mechanisms) = read_state(&mut fresh).await;
    assert_eq!(
        mechanisms
            .iter()
            .map(|mechanism| mechanism.id)
            .collect::<Vec<_>>(),
        vec![added.id]
    );
}

/// A stable index write refused after the blob is gone leaves the intent pending; a fresh load publishes it.
#[tokio::test]
async fn failed_index_write_recovers_on_fresh_load() {
    let inner = store();
    let (mut first, _first_broadcasts) = actor(&inner);
    let (public_key, first_id) = create_wrapped(&mut first, "correct horse").await;
    let added = add_mechanism(&mut first, "Backup", "battery staple")
        .await
        .expect("second mechanism adds");
    let wrapped: Arc<CredentialStore> = Arc::new(PayloadRefusingStore {
        inner: Arc::clone(&inner),
        user: "mechanisms-v1",
        marker: "\"phase\":\"stable\"",
    });
    let (mut faulty, _faulty_broadcasts) = actor(&wrapped);
    faulty
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");
    faulty
        .handle_message(EnclaveRequestPayload::UnlockRoot {
            mechanism_id: first_id,
            passphrase: secret("correct horse"),
        })
        .await
        .expect("unlocks");

    let response = remove_request(&mut faulty, first_id).await;

    assert!(matches!(response, Err(EnclaveError::KeyringWrite(_))));
    let (mut fresh, _fresh_broadcasts) = actor(&inner);
    assert!(matches!(
        fresh.handle_message(EnclaveRequestPayload::LoadRoot).await,
        Ok(EnclaveResponse::RootLoaded {
            status: RootStatus::Locked { public_key: observed }
        }) if observed == public_key
    ));
    let (_, mechanisms) = read_state(&mut fresh).await;
    assert_eq!(
        mechanisms
            .iter()
            .map(|mechanism| mechanism.id)
            .collect::<Vec<_>>(),
        vec![added.id]
    );
}

/// Valid Ed25519 public key used as this fixture machine's identity.
const FIXTURE_MACHINE_KEY: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

fn machine_status(admitted_remote_machines: Vec<String>) -> MachineStatus {
    MachineStatus {
        inventory: MachineInventory {
            local: MachineRecord {
                machine_key: FIXTURE_MACHINE_KEY.to_owned(),
                name: "fixture".to_owned(),
            },
        },
        transport_identity: FIXTURE_MACHINE_KEY
            .parse::<MachineIssuerId>()
            .expect("fixture machine key is valid"),
        peers: PeerAvailability {
            admitted_remote_machines,
            online: OnlineState::Unavailable,
        },
    }
}

/// Bus context plus a responder task that answers exactly one `ReadMachineStatus` with the given peers.
fn responding_context(admitted_remote_machines: Vec<String>) -> (BusRpcContext, tokio::task::JoinHandle<()>) {
    let (sender, mut bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let responder = tokio::spawn(async move {
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
        reply_with(
            request.reply_to,
            Ok(MachineResponse::MachineStatus {
                status: machine_status(admitted_remote_machines),
            }),
        );
    });
    (context, responder)
}

/// Last removal with no admitted peer returns the same seed as a plaintext root and deletes the only wrap.
#[tokio::test]
async fn last_removal_with_no_admitted_peers_restores_plaintext_identity() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let (context, responder) = responding_context(Vec::new());
    first.bus_context = context;

    let status = remove_request(&mut first, mechanism_id).await;

    responder.await.expect("responder answered the peer read");
    assert!(matches!(
        status,
        Ok(RootStatus::Plaintext { public_key: observed }) if observed == public_key
    ));
    assert_eq!(raw(&store, &mechanism_user(mechanism_id)), None);
    let seed = seed_of(&store);
    assert_eq!(public_key_of(&seed), public_key);
    let metadata: RootMetadata =
        serde_json::from_slice(&raw(&store, ROOT_STATE_USER).expect("metadata present")).expect("metadata decodes");
    assert_eq!(metadata.holder, RootHolder::Plaintext);
    assert_eq!(metadata.public_key, public_key);
    let index: serde_json::Value =
        serde_json::from_slice(&raw(&store, "mechanisms-v1").expect("index present")).expect("index decodes");
    assert_eq!(index["phase"], serde_json::json!("stable"));
    assert_eq!(index["mechanisms"], serde_json::json!([]));
    assert!(matches!(
        read_status(&mut first).await,
        RootStatus::Plaintext { public_key: observed } if observed == public_key
    ));
}

/// One admitted peer refuses the last removal before any write: seed, index, metadata and blob are unchanged.
#[tokio::test]
async fn last_removal_with_an_admitted_peer_refuses_without_mutation() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    let (public_key, mechanism_id) = create_wrapped(&mut first, "correct horse").await;
    let seed_before = raw(&store, ROOT_SEED_USER);
    let index_before = raw(&store, "mechanisms-v1");
    let metadata_before = raw(&store, ROOT_STATE_USER);
    let blob_before = raw(&store, &mechanism_user(mechanism_id));
    let (context, responder) = responding_context(vec!["00".repeat(32)]);
    first.bus_context = context;

    let response = remove_request(&mut first, mechanism_id).await;

    responder.await.expect("responder answered the peer read");
    assert!(matches!(response, Err(EnclaveError::LastMechanismHasPeers)));
    assert_eq!(raw(&store, ROOT_SEED_USER), seed_before);
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(raw(&store, ROOT_STATE_USER), metadata_before);
    assert_eq!(raw(&store, &mechanism_user(mechanism_id)), blob_before);
    assert!(matches!(
        read_status(&mut first).await,
        RootStatus::Unlocked { public_key: observed } if observed == public_key
    ));
}

/// Index in the `Removing` phase for `target`, listing `listed` in order. Written raw to model a crash.
fn removing_index(target: Uuid, listed: &[Uuid]) -> Vec<u8> {
    let mechanisms: Vec<serde_json::Value> = listed
        .iter()
        .map(|id| serde_json::json!({"id": id.to_string(), "label": "Passphrase", "created_at": 1}))
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "phase": {"removing": {"mechanism_id": target.to_string()}},
        "mechanisms": mechanisms,
    }))
    .expect("removing index encodes")
}

/// Two wrapped mechanisms, with the index overwritten to `Removing` on the first. Returns (target, survivor).
async fn pending_non_last_removal(store: &Arc<CredentialStore>) -> (Uuid, Uuid) {
    let (mut first, _broadcasts) = actor(store);
    let (_public_key, target) = create_wrapped(&mut first, "correct horse").await;
    let survivor = add_mechanism(&mut first, "Backup", "battery staple")
        .await
        .expect("second mechanism adds")
        .id;
    put(store, "mechanisms-v1", &removing_index(target, &[target, survivor]));
    (target, survivor)
}

#[tokio::test]
async fn non_last_recovery_refuses_missing_survivor_blob_without_deleting() {
    let store = store();
    let (target, survivor) = pending_non_last_removal(&store).await;
    remove(&store, &mechanism_user(survivor));
    let index_before = raw(&store, "mechanisms-v1");
    let target_before = raw(&store, &mechanism_user(target));
    let (mut fresh, _broadcasts) = actor(&store);

    let response = fresh.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MetadataWithoutSeed
        })
    ));
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(raw(&store, &mechanism_user(target)), target_before);
}

#[tokio::test]
async fn non_last_recovery_refuses_corrupt_survivor_blob_without_deleting() {
    let store = store();
    let (target, survivor) = pending_non_last_removal(&store).await;
    put(&store, &mechanism_user(survivor), b"not-json");
    let index_before = raw(&store, "mechanisms-v1");
    let survivor_before = raw(&store, &mechanism_user(survivor));
    let target_before = raw(&store, &mechanism_user(target));
    let (mut fresh, _broadcasts) = actor(&store);

    let response = fresh.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(response, Err(EnclaveError::MetadataDecode(_))));
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(raw(&store, &mechanism_user(survivor)), survivor_before);
    assert_eq!(raw(&store, &mechanism_user(target)), target_before);
}

#[tokio::test]
async fn non_last_recovery_refuses_missing_metadata_without_deleting() {
    let store = store();
    let (target, _survivor) = pending_non_last_removal(&store).await;
    remove(&store, ROOT_STATE_USER);
    let index_before = raw(&store, "mechanisms-v1");
    let target_before = raw(&store, &mechanism_user(target));
    let (mut fresh, _broadcasts) = actor(&store);

    let response = fresh.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(
        response,
        Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MechanismWithoutMetadata
        })
    ));
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(raw(&store, &mechanism_user(target)), target_before);
}

#[tokio::test]
async fn non_last_recovery_refuses_malformed_metadata_without_deleting() {
    let store = store();
    let (target, _survivor) = pending_non_last_removal(&store).await;
    put(&store, ROOT_STATE_USER, b"not-json");
    let index_before = raw(&store, "mechanisms-v1");
    let target_before = raw(&store, &mechanism_user(target));
    let (mut fresh, _broadcasts) = actor(&store);

    let response = fresh.handle_message(EnclaveRequestPayload::LoadRoot).await;

    assert!(matches!(response, Err(EnclaveError::MetadataDecode(_))));
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(raw(&store, &mechanism_user(target)), target_before);
}

#[tokio::test]
async fn rotation_recovers_after_each_durable_step() {
    for step in 2..=8 {
        let store = store();
        let (mut original, _) = actor(&store);
        let (old_key, old_id) = create_wrapped(&mut original, "old password").await;
        let old_signing_key = original.unlocked_signing_key().unwrap().clone();
        let credential = original
            .create_credential(
                "git".into(),
                super::super::types::HttpsOrigin::parse("https://example.com").unwrap(),
                https_credential(),
            )
            .unwrap();
        let old = original.keyring.read_mechanisms().unwrap();
        let mut replacement = old[0].clone();
        replacement.id = Uuid::new_v4();
        let new_key = SigningKey::from_bytes(&[42; ROOT_SEED_LEN]);
        let new_public_key = new_key.verifying_key().to_bytes();
        let new = vec![replacement.clone()];
        let old_ids = vec![old_id];
        original
            .keyring
            .write_mechanism_state(&MechanismState {
                phase: MechanismPhase::Rotating {
                    old_public_key: old_key,
                    new_public_key,
                    new_ids: new.clone(),
                    old_ids: old_ids.clone(),
                    root_rotated_proof: None,
                },
                mechanisms: old.clone(),
            })
            .unwrap();
        if step >= 3 {
            let blob =
                super::super::cryptography::encrypt_root_seed(&Zeroizing::new([42; ROOT_SEED_LEN]), b"new password")
                    .unwrap();
            original
                .keyring
                .write_wrapped_seed(replacement.id, &blob)
                .unwrap();
            let old_seed = Zeroizing::new(old_signing_key.to_bytes());
            original
                .keyring
                .stage_credentials(&old_seed, old_key, &[42; ROOT_SEED_LEN], new_public_key)
                .unwrap();
        }
        if step >= 4 {
            original
                .keyring
                .stage_rotated_certificates(&old_signing_key, &new_key)
                .unwrap();
        }
        if step >= 5 {
            put(
                &store,
                ROOT_STATE_USER,
                &metadata_bytes(1, RootHolder::WrappedLocked, new_public_key),
            );
        }
        if step >= 6 {
            original
                .keyring
                .promote_rotated_certificates(new_public_key)
                .unwrap();
        }
        if step >= 7 {
            original
                .keyring
                .write_mechanism_state(&MechanismState {
                    phase: MechanismPhase::Retiring {
                        old_ids: old_ids.clone(),
                    },
                    mechanisms: new.clone(),
                })
                .unwrap();
        }
        if step >= 8 {
            original.keyring.delete_wrapped_seed(old_id).unwrap();
        }
        let (mut reloaded, _) = actor(&store);
        let expected = if step < 5 { old_key } else { new_public_key };
        assert!(matches!(reloaded.handle_message(EnclaveRequestPayload::LoadRoot).await,
            Ok(EnclaveResponse::RootLoaded { status: RootStatus::Locked { public_key } }) if public_key == expected));
        let id = if step < 5 { old_id } else { replacement.id };
        let password = if step < 5 { "old password" } else { "new password" };
        assert!(
            matches!(reloaded.handle_message(EnclaveRequestPayload::UnlockRoot { mechanism_id: id, passphrase: secret(password) }).await,
            Ok(EnclaveResponse::RootUnlocked { status: RootStatus::Unlocked { public_key } }) if public_key == expected)
        );
        assert_eq!(
            reloaded
                .resolve_credential(credential.id, "https://example.com")
                .unwrap()
                .token
                .0,
            "private-token"
        );
        assert!(raw(&store, "certificate-anchor-v1-pending").is_none());
        assert!(raw(&store, "machine-certificates-v1-pending").is_none());
    }
}

#[tokio::test]
async fn rotation_proof_is_signed_by_old_root_and_survives_reload() {
    use aves::coordination::UserRootRotated;
    let store = store();
    let (mut original, _) = actor(&store);
    let (old, id) = create_wrapped(&mut original, "old password").await;
    let anchor = original.keyring.certificate_anchor().unwrap().unwrap();
    let user = UserId([17; 32]);
    let descriptor = signed_genesis(&original, PublicKey([2; 32]), user);
    original
        .keyring
        .record_creator_descriptor(&descriptor, true)
        .unwrap();
    let status = original
        .rotate_root(vec![RotationDecision {
            mechanism_id: id,
            action: RotationAction::UpdatePassword(secret("new password")),
        }])
        .await
        .unwrap();
    let RootStatus::Unlocked { public_key: new } = status else {
        panic!("expected unlocked root")
    };
    let bytes = original
        .keyring
        .rotation_bundle()
        .unwrap()
        .unwrap()
        .root_rotated_proof
        .unwrap();
    let proof: SignedBody<UserRootRotated> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(proof.signer, PublicKey(old));
    assert_eq!(proof.body.user, user);
    assert_eq!(proof.body.previous_root, PublicKey(old));
    assert_eq!(proof.body.new_root, PublicKey(new));
    assert!(verifies(&proof, UserRootRotated::PURPOSE, anchor.domain));
    let (mut reloaded, _) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    assert_eq!(
        reloaded
            .keyring
            .rotation_bundle()
            .unwrap()
            .unwrap()
            .root_rotated_proof,
        Some(bytes)
    );
}

#[tokio::test]
async fn rotation_without_descriptor_has_no_root_proof() {
    let store = store();
    let (mut original, _) = actor(&store);
    let (_, id) = create_wrapped(&mut original, "old password").await;
    original
        .rotate_root(vec![RotationDecision {
            mechanism_id: id,
            action: RotationAction::UpdatePassword(secret("new password")),
        }])
        .await
        .unwrap();
    assert!(
        original
            .keyring
            .rotation_bundle()
            .unwrap()
            .unwrap()
            .root_rotated_proof
            .is_none()
    );
}

#[tokio::test]
async fn interrupted_rotation_promotes_the_journaled_proof_unchanged() {
    use aves::coordination::UserRootRotated;
    let store = store();
    let (mut original, _) = actor(&store);
    let (old, old_id) = create_wrapped(&mut original, "old password").await;
    let old_key = original.unlocked_signing_key().unwrap().clone();
    let anchor = original.keyring.certificate_anchor().unwrap().unwrap();
    let user = UserId([17; 32]);
    let descriptor = signed_genesis(&original, PublicKey([2; 32]), user);
    original
        .keyring
        .record_creator_descriptor(&descriptor, true)
        .unwrap();
    let new_key = SigningKey::from_bytes(&[42; ROOT_SEED_LEN]);
    let new = new_key.verifying_key().to_bytes();
    let bytes = Actor::sign_root_body(
        &old_key,
        anchor.domain,
        UserRootRotated {
            user,
            previous_root: PublicKey(old),
            new_root: PublicKey(new),
            effective_at: 42,
        },
    )
    .unwrap();
    let old_mechanisms = original.keyring.read_mechanisms().unwrap();
    let mut replacement = old_mechanisms[0].clone();
    replacement.id = Uuid::new_v4();
    original
        .keyring
        .write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Rotating {
                old_public_key: old,
                new_public_key: new,
                new_ids: vec![replacement.clone()],
                old_ids: vec![old_id],
                root_rotated_proof: Some(bytes.clone()),
            },
            mechanisms: old_mechanisms,
        })
        .unwrap();
    let blob =
        super::super::cryptography::encrypt_root_seed(&Zeroizing::new([42; ROOT_SEED_LEN]), b"new password").unwrap();
    original
        .keyring
        .write_wrapped_seed(replacement.id, &blob)
        .unwrap();
    original
        .keyring
        .stage_rotated_certificates(&old_key, &new_key)
        .unwrap();
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::WrappedLocked, new),
    );
    let (mut reloaded, _) = actor(&store);
    reloaded
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .unwrap();
    assert_eq!(
        reloaded
            .keyring
            .rotation_bundle()
            .unwrap()
            .unwrap()
            .root_rotated_proof,
        Some(bytes)
    );
}

#[tokio::test]
async fn rotation_rejects_invalid_decisions_without_writes() {
    let store = store();
    let (mut actor, _) = actor(&store);
    let (_, id) = create_wrapped(&mut actor, "password").await;
    let before = raw(&store, "mechanisms-v1");
    let invalid = vec![
        vec![],
        vec![RotationDecision {
            mechanism_id: id,
            action: RotationAction::Remove,
        }],
        vec![RotationDecision {
            mechanism_id: Uuid::new_v4(),
            action: RotationAction::UpdatePassword(secret("new")),
        }],
        vec![RotationDecision {
            mechanism_id: id,
            action: RotationAction::UpdatePassword(secret("")),
        }],
        vec![RotationDecision {
            mechanism_id: id,
            action: RotationAction::UpdateFido { pin: None },
        }],
        vec![
            RotationDecision {
                mechanism_id: id,
                action: RotationAction::Remove,
            },
            RotationDecision {
                mechanism_id: id,
                action: RotationAction::UpdatePassword(secret("new")),
            },
        ],
    ];
    for decisions in invalid {
        assert!(
            actor
                .handle_message(EnclaveRequestPayload::RotateRoot { decisions })
                .await
                .is_err()
        );
        assert_eq!(raw(&store, "mechanisms-v1"), before);
    }
    actor
        .handle_message(EnclaveRequestPayload::LockRoot)
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(EnclaveRequestPayload::RotateRoot {
                decisions: vec![RotationDecision {
                    mechanism_id: id,
                    action: RotationAction::UpdatePassword(secret("new")),
                }]
            })
            .await,
        Err(EnclaveError::RootNotUnlocked)
    ));
}

#[tokio::test]
async fn rotation_preserves_certified_machines_and_revocations() {
    let store = store();
    let (mut actor, _) = actor(&store);
    let (old_key, id) = create_wrapped(&mut actor, "old password").await;
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let revoked = machine_binding();
    sign_binding(&mut actor, anchor.domain, revoked.clone())
        .await
        .unwrap();
    sign_unbinding(&mut actor, anchor.domain, machine_unbinding())
        .await
        .unwrap();
    let mut active = revoked.clone();
    active.machine = MachineId([7; 32]);
    sign_binding(&mut actor, anchor.domain, active.clone())
        .await
        .unwrap();
    let before = actor.keyring.certified_machines(revoked.user).unwrap();
    let response = actor
        .handle_message(EnclaveRequestPayload::RotateRoot {
            decisions: vec![RotationDecision {
                mechanism_id: id,
                action: RotationAction::UpdatePassword(secret("new password")),
            }],
        })
        .await
        .unwrap();
    assert!(
        matches!(response, EnclaveResponse::RootRotated { status: RootStatus::Unlocked { public_key } } if public_key != old_key)
    );
    let after = actor.keyring.certified_machines(revoked.user).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 1);
    assert_eq!(before[0].body, after[0].body);
    assert_eq!(after[0].body.machine, active.machine);
    assert_ne!(after[0].body.machine, revoked.machine);
    sign_binding(&mut actor, anchor.domain, revoked.clone())
        .await
        .unwrap();
    assert_eq!(
        actor
            .keyring
            .certified_machines(revoked.user)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn remote_rotation_requires_old_signature_and_preserves_revocations_on_replay() {
    use super::super::certificates::{Anchor, RotationLink};

    let source_store = store();
    let (mut source, _) = actor(&source_store);
    create_wrapped(&mut source, "correct horse").await;
    let old = source.keyring.certificate_anchor().unwrap().unwrap();
    let revoked = machine_binding();
    sign_binding(&mut source, old.domain, revoked.clone())
        .await
        .unwrap();
    sign_unbinding(&mut source, old.domain, machine_unbinding())
        .await
        .unwrap();
    let mut active = revoked.clone();
    active.machine = MachineId([7; 32]);
    sign_binding(&mut source, old.domain, active.clone())
        .await
        .unwrap();
    let history = source.keyring.certificate_history(revoked.user).unwrap();

    let receiver_store = store();
    let (mut receiver, _) = actor(&receiver_store);
    receiver.keyring.install_certificate_anchor(&old).unwrap();
    receiver
        .keyring
        .import_certificates(revoked.user, history.bindings, history.unbindings)
        .unwrap();
    let new_key = SigningKey::from_bytes(&[8; 32]);
    let anchor = source
        .keyring
        .stage_rotated_certificates(source.unlocked_signing_key().unwrap(), &new_key)
        .unwrap();
    let link: SignedBody<RotationLink> =
        serde_json::from_slice(&raw(&source_store, "certificate-rotation-link-v1-pending").unwrap()).unwrap();
    source
        .keyring
        .promote_rotated_certificates(anchor.public_key.0)
        .unwrap();
    let rotated = source.keyring.certificate_history(revoked.user).unwrap();

    let mut forged = link.clone();
    forged.sig[0] ^= 1;
    let request = |link, anchor: Anchor| EnclaveRequestPayload::AcceptRotation {
        link,
        anchor,
        bindings: rotated.bindings.clone(),
        unbindings: rotated.unbindings.clone(),
    };
    assert!(
        receiver
            .handle_message(request(forged, anchor.clone()))
            .await
            .is_err()
    );
    let wrong_domain = Anchor {
        public_key: anchor.public_key,
        domain: DomainId([9; 32]),
    };
    assert!(
        receiver
            .handle_message(request(link.clone(), wrong_domain))
            .await
            .is_err()
    );
    assert_eq!(receiver.keyring.certificate_anchor().unwrap(), Some(old));
    receiver
        .handle_message(request(link.clone(), anchor.clone()))
        .await
        .unwrap();
    receiver
        .handle_message(request(link, anchor.clone()))
        .await
        .unwrap();
    assert_eq!(receiver.keyring.certificate_anchor().unwrap(), Some(anchor));
    let machines = receiver.keyring.certified_machines(revoked.user).unwrap();
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].body.machine, active.machine);
    assert!(
        receiver
            .keyring
            .machine_binding(revoked.machine)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        receiver
            .keyring
            .certificate_history(revoked.user)
            .unwrap()
            .unbindings
            .len(),
        1
    );
}

fn machine_binding() -> MachineBound {
    MachineBound {
        user: UserId([1u8; 32]),
        machine: MachineId([2u8; 32]),
        machine_key: PublicKey([3u8; 32]),
        sonya_key: PublicKey([4u8; 32]),
        enc_key: EncKey([5u8; 32]),
        enc_epoch: 1,
    }
}

fn root_registration(domain: DomainId, root: PublicKey) -> RootRecord {
    RootRecord::OwnerRegistration(OwnerRegistration {
        domain,
        owner: UserId([1; 32]),
        root,
        revision: 1,
    })
}

fn signed_genesis(actor: &Actor, creator: PublicKey, user: UserId) -> Vec<u8> {
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let body = aves::coordination::GenesisDescriptor {
        domain: anchor.domain,
        kind: aves::coordination::ChainKind::Personal,
        owner_user: user,
        owner_root: anchor.public_key,
        creator_machine: creator,
        initial_roster: vec![(creator, 1)],
        rules_version: aves::coordination::AUTHORITY_RULES_VERSION,
    };
    actor
        .sign_root_record(
            anchor.domain,
            RootRecord::PersonalBootstrap(PersonalBootstrap::GenesisDescriptor(body)),
        )
        .unwrap()
}

#[tokio::test]
async fn mint_uses_privileged_owner_input_without_user_domain_read() {
    use super::super::certificates::CreatorDescriptorState;
    let store = store();
    let (mut actor, _) = actor(&store);
    create(&mut actor).await;
    let (context, responder) = responding_context(Vec::new());
    actor.bus_context = context;
    let creator = PublicKey(
        gix::ObjectId::from_hex(FIXTURE_MACHINE_KEY.as_bytes())
            .unwrap()
            .as_bytes()
            .try_into()
            .unwrap(),
    );
    let owner_user = UserId([17; 32]);
    let EnclaveResponse::CreatorDescriptorStateRead {
        state: CreatorDescriptorState::Created { descriptor },
    } = actor
        .handle_message(EnclaveRequestPayload::MintPersonalDescriptor {
            creator_machine: creator,
            owner_user,
        })
        .await
        .unwrap()
    else {
        panic!("expected created descriptor")
    };
    responder.await.unwrap();
    let signed: SignedBody<aves::coordination::GenesisDescriptor> =
        serde_json::from_slice(&descriptor.signed_bytes).unwrap();
    assert_eq!(signed.body.owner_user, owner_user);
    let error = actor
        .handle_message(EnclaveRequestPayload::SelectPersonalCreator {
            creator_machine: creator,
            owner_user: UserId([18; 32]),
        })
        .await
        .unwrap_err();
    assert!(matches!(error, EnclaveError::CreatorOwnerMismatch));
}

#[tokio::test]
async fn creator_descriptor_retry_is_idempotent_and_conflict_is_durable() {
    use super::super::certificates::CreatorDescriptorState;
    let store = store();
    let (mut actor, _) = actor(&store);
    create(&mut actor).await;
    let first = signed_genesis(&actor, PublicKey([2; 32]), UserId([1; 32]));
    let other = signed_genesis(&actor, PublicKey([3; 32]), UserId([1; 32]));
    let created = actor
        .keyring
        .record_creator_descriptor(&first, true)
        .unwrap();
    assert!(matches!(created, CreatorDescriptorState::Created { .. }));
    assert_eq!(
        actor
            .keyring
            .record_creator_descriptor(&first, false)
            .unwrap(),
        created
    );
    let conflict = actor
        .keyring
        .record_creator_descriptor(&other, false)
        .unwrap();
    assert!(matches!(conflict, CreatorDescriptorState::Conflict { .. }));
    assert_eq!(actor.keyring.creator_descriptor_state().unwrap(), conflict);
    assert_eq!(
        actor
            .keyring
            .record_creator_descriptor(&first, false)
            .unwrap(),
        conflict
    );
}

#[tokio::test]
async fn pairing_history_carries_only_a_pinned_descriptor() {
    use super::super::certificates::CreatorDescriptorState;
    let store = store();
    let (mut actor, _) = actor(&store);
    create(&mut actor).await;
    let user = UserId([1; 32]);
    assert!(
        actor
            .keyring
            .certificate_history(user)
            .unwrap()
            .creator_descriptor
            .is_none()
    );
    let signed = signed_genesis(&actor, PublicKey([2; 32]), user);
    assert!(matches!(
        actor
            .keyring
            .record_creator_descriptor(&signed, true)
            .unwrap(),
        CreatorDescriptorState::Created { .. }
    ));
    assert_eq!(
        actor
            .keyring
            .certificate_history(user)
            .unwrap()
            .creator_descriptor,
        Some(signed)
    );
}

#[tokio::test]
async fn typed_root_signing_enforces_custody_and_domains() {
    let store = store();
    let (mut actor, _receiver) = actor(&store);
    let public_key = create(&mut actor).await;
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let collective = DomainId([42; 32]);
    assert!(matches!(
        actor.sign_root_record(collective, root_registration(collective, PublicKey(public_key))),
        Err(EnclaveError::RootSigningPlaintext)
    ));
    let binding = || RootRecord::PersonalBootstrap(PersonalBootstrap::MachineBound(machine_binding()));
    assert!(matches!(
        actor.sign_root_record(collective, binding()),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    let first = actor.sign_root_record(anchor.domain, binding()).unwrap();
    let second = actor.sign_root_record(anchor.domain, binding()).unwrap();
    assert_eq!(first, second);
    let signed: SignedBody<MachineBound> = serde_json::from_slice(&first).unwrap();
    assert!(verifies(&signed, MachineBound::PURPOSE, anchor.domain));
}

#[tokio::test]
async fn typed_root_signing_refuses_locked_mismatched_root_and_cross_domain() {
    let store = store();
    let (mut actor, _receiver) = actor(&store);
    let (public_key, _) = create_wrapped(&mut actor, "secret").await;
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let collective = DomainId([42; 32]);
    let signed = actor
        .sign_root_record(collective, root_registration(collective, PublicKey(public_key)))
        .unwrap();
    let signed: SignedBody<OwnerRegistration> = serde_json::from_slice(&signed).unwrap();
    assert!(verifies(&signed, OwnerRegistration::PURPOSE, collective));
    assert!(matches!(
        actor.sign_root_record(collective, root_registration(collective, PublicKey([9; 32]))),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    assert!(matches!(
        actor.sign_root_record(anchor.domain, root_registration(anchor.domain, PublicKey(public_key))),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    assert!(matches!(
        actor.sign_root_record(collective, root_registration(anchor.domain, PublicKey(public_key))),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    actor
        .handle_message(EnclaveRequestPayload::LockRoot)
        .await
        .unwrap();
    assert!(matches!(
        actor.sign_root_record(collective, root_registration(collective, PublicKey(public_key))),
        Err(EnclaveError::RootSigningLocked)
    ));
}

#[tokio::test]
async fn collective_genesis_signing_checks_anchor_domain_kind_and_root() {
    use aves::coordination::{AUTHORITY_RULES_VERSION, ChainKind, GenesisDescriptor};
    let store = store();
    let (mut actor, _) = actor(&store);
    let (public_key, _) = create_wrapped(&mut actor, "secret").await;
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let domain = DomainId([42; 32]);
    let body = GenesisDescriptor {
        domain,
        kind: ChainKind::Collective,
        owner_user: UserId([1; 32]),
        owner_root: PublicKey(public_key),
        creator_machine: PublicKey([2; 32]),
        initial_roster: vec![(PublicKey([2; 32]), 1)],
        rules_version: AUTHORITY_RULES_VERSION,
    };
    let bytes = actor
        .sign_root_record(domain, RootRecord::CollectiveGenesis(body.clone()))
        .unwrap();
    let signed: SignedBody<GenesisDescriptor> = serde_json::from_slice(&bytes).unwrap();
    assert!(verifies(&signed, GenesisDescriptor::PURPOSE, domain));
    assert!(matches!(
        actor.sign_root_record(anchor.domain, RootRecord::CollectiveGenesis(body.clone())),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    let mut wrong = body.clone();
    wrong.owner_root = PublicKey([9; 32]);
    assert!(matches!(
        actor.sign_root_record(domain, RootRecord::CollectiveGenesis(wrong)),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    let mut wrong = body;
    wrong.kind = ChainKind::Personal;
    assert!(matches!(
        actor.sign_root_record(domain, RootRecord::CollectiveGenesis(wrong)),
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
}

#[tokio::test]
async fn typed_root_signing_refuses_rootless_and_pending_custody() {
    let store = store();
    let (mut actor, _receiver) = actor(&store);
    let domain = DomainId([42; 32]);
    let binding = || RootRecord::PersonalBootstrap(PersonalBootstrap::MachineBound(machine_binding()));
    assert!(matches!(
        actor.sign_root_record(domain, binding()),
        Err(EnclaveError::RootNotFound)
    ));
    let (_, id) = create_wrapped(&mut actor, "password").await;
    let mechanisms = actor.keyring.read_mechanisms().unwrap();
    actor
        .keyring
        .write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Removing { mechanism_id: id },
            mechanisms,
        })
        .unwrap();
    assert!(matches!(
        actor.sign_root_record(domain, binding()),
        Err(EnclaveError::RootSigningTransitionPending)
    ));
}

fn machine_unbinding() -> MachineUnbound {
    MachineUnbound {
        user: UserId([1u8; 32]),
        machine: MachineId([2u8; 32]),
        effective_at: 1_700_000_000,
        compromised_from: None,
    }
}

fn chain_domain() -> DomainId {
    DomainId([9u8; 32])
}

/// Verifies a signed body against the exact Aves preimage: purpose, then domain, then the body's JSON.
fn verifies<T: Serialize>(signed: &SignedBody<T>, purpose: &str, domain: DomainId) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(&signed.signer.0) else {
        return false;
    };
    let Ok(body) = serde_json::to_vec(&signed.body) else {
        return false;
    };
    let mut preimage = purpose.as_bytes().to_vec();
    preimage.extend_from_slice(domain.as_bytes());
    preimage.extend_from_slice(&body);
    key.verify_strict(&preimage, &Signature::from_bytes(&signed.sig))
        .is_ok()
}

async fn sign_binding(
    actor: &mut Actor,
    domain: DomainId,
    binding: MachineBound,
) -> Result<SignedBody<MachineBound>, EnclaveError> {
    match actor
        .handle_message(EnclaveRequestPayload::SignMachineBinding { domain, binding })
        .await
    {
        Ok(EnclaveResponse::MachineBindingSigned { signed }) => Ok(signed),
        Err(error) => Err(error),
        other => panic!("unexpected binding response: {other:?}"),
    }
}

async fn sign_unbinding(
    actor: &mut Actor,
    domain: DomainId,
    unbinding: MachineUnbound,
) -> Result<SignedBody<MachineUnbound>, EnclaveError> {
    match actor
        .handle_message(EnclaveRequestPayload::SignMachineUnbinding { domain, unbinding })
        .await
    {
        Ok(EnclaveResponse::MachineUnbindingSigned { signed }) => Ok(signed),
        Err(error) => Err(error),
        other => panic!("unexpected unbinding response: {other:?}"),
    }
}

#[test]
fn certification_purposes_match_aves_labels() {
    assert_eq!(MACHINE_BOUND_PURPOSE, "aves/coordination/record/machine-bound/v1");
    assert_eq!(MACHINE_UNBOUND_PURPOSE, "aves/coordination/record/machine-unbound/v1");
}

#[tokio::test]
async fn rootless_import_verifies_anchor_and_atomic_batch_rejection() {
    let source_store = store();
    let (mut source, _) = actor(&source_store);
    create_wrapped(&mut source, "correct horse").await;
    let anchor = source.keyring.certificate_anchor().unwrap().unwrap();
    let binding = sign_binding(&mut source, anchor.domain, machine_binding())
        .await
        .unwrap();

    let target_store = store();
    let (mut target, _) = actor(&target_store);
    target
        .handle_message(EnclaveRequestPayload::AdoptCertificateAnchor {
            public_key: anchor.public_key,
            domain: anchor.domain,
        })
        .await
        .unwrap();
    assert!(matches!(read_status(&mut target).await, RootStatus::Rootless));
    let import = |expected_user, bindings| EnclaveRequestPayload::ImportMachineCertificates {
        expected_user,
        bindings,
        unbindings: Vec::new(),
    };
    assert!(
        target
            .handle_message(import(UserId([9; 32]), vec![binding.clone()]))
            .await
            .is_err()
    );
    let mut invalid = binding.clone();
    invalid.sig[0] ^= 1;
    assert!(
        target
            .handle_message(import(binding.body.user, vec![binding.clone(), invalid]))
            .await
            .is_err()
    );
    assert_eq!(raw(&target_store, "machine-certificates-v1"), None);
    target
        .handle_message(import(binding.body.user, vec![binding.clone()]))
        .await
        .unwrap();
    let EnclaveResponse::CertifiedMachinesRead { bindings } = target
        .handle_message(EnclaveRequestPayload::ReadCertifiedMachines {
            expected_user: binding.body.user,
        })
        .await
        .unwrap()
    else {
        panic!("expected certified machines")
    };
    assert_eq!(bindings, vec![binding]);
    assert_eq!(raw(&target_store, ROOT_SEED_USER), None);
}

#[tokio::test]
async fn wrong_anchor_refuses_valid_foreign_certificate() {
    let source_store = store();
    let (mut source, _) = actor(&source_store);
    create_wrapped(&mut source, "correct horse").await;
    let domain = source.keyring.certificate_anchor().unwrap().unwrap().domain;
    let signed = sign_binding(&mut source, domain, machine_binding())
        .await
        .unwrap();
    let target_store = store();
    let (mut target, _) = actor(&target_store);
    create_wrapped(&mut target, "different root").await;
    assert!(
        target
            .handle_message(EnclaveRequestPayload::ImportMachineCertificates {
                expected_user: signed.body.user,
                bindings: vec![signed],
                unbindings: Vec::new(),
            })
            .await
            .is_err()
    );
    assert_eq!(raw(&target_store, "machine-certificates-v1"), None);
}

#[tokio::test]
async fn invalid_unbinding_cannot_revoke_a_certified_machine() {
    let source_store = store();
    let (mut source, _) = actor(&source_store);
    create_wrapped(&mut source, "correct horse").await;
    let anchor = source.keyring.certificate_anchor().unwrap().unwrap();
    let binding = sign_binding(&mut source, anchor.domain, machine_binding())
        .await
        .unwrap();
    let mut unbinding = sign_unbinding(&mut source, anchor.domain, machine_unbinding())
        .await
        .unwrap();

    let target_store = store();
    let (mut target, _) = actor(&target_store);
    target
        .handle_message(EnclaveRequestPayload::AdoptCertificateAnchor {
            public_key: anchor.public_key,
            domain: anchor.domain,
        })
        .await
        .unwrap();
    target
        .handle_message(EnclaveRequestPayload::ImportMachineCertificates {
            expected_user: binding.body.user,
            bindings: vec![binding.clone()],
            unbindings: Vec::new(),
        })
        .await
        .unwrap();
    unbinding.sig[0] ^= 1;
    assert!(matches!(
        target
            .handle_message(EnclaveRequestPayload::ImportMachineCertificates {
                expected_user: binding.body.user,
                bindings: Vec::new(),
                unbindings: vec![unbinding],
            })
            .await,
        Err(EnclaveError::CertificateInvalid)
    ));
    let EnclaveResponse::CertifiedMachinesRead { bindings } = target
        .handle_message(EnclaveRequestPayload::ReadCertifiedMachines {
            expected_user: binding.body.user,
        })
        .await
        .unwrap()
    else {
        panic!("expected certified machines")
    };
    assert_eq!(bindings, vec![binding]);
}

#[tokio::test]
async fn revocation_is_permanent_for_machine_id_but_new_id_can_bind() {
    let store = store();
    let (mut actor, _) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let old = machine_binding();
    sign_binding(&mut actor, anchor.domain, old.clone())
        .await
        .unwrap();
    sign_unbinding(&mut actor, anchor.domain, machine_unbinding())
        .await
        .unwrap();
    sign_binding(&mut actor, anchor.domain, old.clone())
        .await
        .unwrap();
    let mut fresh = old.clone();
    fresh.machine = MachineId([7; 32]);
    fresh.machine_key = PublicKey([8; 32]);
    let fresh = sign_binding(&mut actor, anchor.domain, fresh)
        .await
        .unwrap();
    let EnclaveResponse::CertifiedMachinesRead { bindings } = actor
        .handle_message(EnclaveRequestPayload::ReadCertifiedMachines {
            expected_user: old.user,
        })
        .await
        .unwrap()
    else {
        panic!("expected certified machines")
    };
    assert_eq!(bindings, vec![fresh]);
}

#[tokio::test]
async fn replacing_anchor_without_resigning_revocations_refuses_machine_reads() {
    let store = store();
    let (mut actor, _) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let mut anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let binding = machine_binding();
    sign_binding(&mut actor, anchor.domain, binding.clone())
        .await
        .unwrap();
    sign_unbinding(&mut actor, anchor.domain, machine_unbinding())
        .await
        .unwrap();

    anchor.public_key = PublicKey(public_key_of(&[8; ROOT_SEED_LEN]));
    put(&store, "certificate-anchor-v1", &serde_json::to_vec(&anchor).unwrap());

    assert!(matches!(
        actor.keyring.certified_machines(binding.user),
        Err(EnclaveError::CertificateInvalid)
    ));
}

#[tokio::test]
async fn signing_refuses_a_domain_other_than_the_stored_anchor() {
    let store = store();
    let (mut actor, _) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let anchor = actor.keyring.certificate_anchor().unwrap().unwrap();
    let mut wrong = anchor.domain;
    wrong.0[0] ^= 1;
    assert!(matches!(
        sign_binding(&mut actor, wrong, machine_binding()).await,
        Err(EnclaveError::CertificateAnchorMismatch)
    ));
    assert_eq!(raw(&store, "machine-certificates-v1"), None);
}

#[tokio::test]
async fn signed_binding_verifies_against_root_public_key_and_exact_preimage() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    let (public_key, _mechanism_id) = create_wrapped(&mut actor, "correct horse").await;
    let domain = actor.keyring.certificate_anchor().unwrap().unwrap().domain;

    let signed = sign_binding(&mut actor, domain, machine_binding())
        .await
        .expect("unlocked root signs a binding");

    assert_eq!(signed.signer, PublicKey(public_key));
    assert_eq!(signed.body, machine_binding());
    assert!(verifies(&signed, MACHINE_BOUND_PURPOSE, domain));
}

#[tokio::test]
async fn signed_unbinding_verifies_against_root_public_key_and_exact_preimage() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    let (public_key, _mechanism_id) = create_wrapped(&mut actor, "correct horse").await;
    let domain = actor.keyring.certificate_anchor().unwrap().unwrap().domain;

    let signed = sign_unbinding(&mut actor, domain, machine_unbinding())
        .await
        .expect("unlocked root signs an unbinding");

    assert_eq!(signed.signer, PublicKey(public_key));
    assert_eq!(signed.body, machine_unbinding());
    assert!(verifies(&signed, MACHINE_UNBOUND_PURPOSE, domain));
}

#[tokio::test]
async fn signed_unbinding_rejects_tampering() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let domain = actor.keyring.certificate_anchor().unwrap().unwrap().domain;
    let mut signed = sign_unbinding(&mut actor, domain, machine_unbinding())
        .await
        .expect("unlocked root signs an unbinding");

    assert!(!verifies(&signed, MACHINE_UNBOUND_PURPOSE, DomainId([8; 32])));
    assert!(!verifies(&signed, MACHINE_BOUND_PURPOSE, domain));
    signed.body.effective_at += 1;
    assert!(!verifies(&signed, MACHINE_UNBOUND_PURPOSE, domain));
}

#[tokio::test]
async fn tampered_body_or_domain_fails_verification() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let domain = actor.keyring.certificate_anchor().unwrap().unwrap().domain;

    let mut signed = sign_binding(&mut actor, domain, machine_binding())
        .await
        .expect("unlocked root signs a binding");
    assert!(verifies(&signed, MACHINE_BOUND_PURPOSE, domain));

    assert!(!verifies(&signed, MACHINE_BOUND_PURPOSE, DomainId([8u8; 32])));
    assert!(!verifies(&signed, MACHINE_UNBOUND_PURPOSE, domain));

    signed.body.enc_epoch += 1;
    assert!(!verifies(&signed, MACHINE_BOUND_PURPOSE, domain));
}

#[tokio::test]
async fn locked_root_refuses_signing() {
    let store = store();
    let (mut first, _first_broadcasts) = actor(&store);
    create_wrapped(&mut first, "correct horse").await;
    let (mut locked, _locked_broadcasts) = actor(&store);
    locked
        .handle_message(EnclaveRequestPayload::LoadRoot)
        .await
        .expect("loads locked");

    assert!(matches!(
        sign_binding(&mut locked, chain_domain(), machine_binding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
    assert!(matches!(
        sign_unbinding(&mut locked, chain_domain(), machine_unbinding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
}

#[tokio::test]
async fn rootless_store_refuses_signing_without_minting() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);

    assert!(matches!(
        sign_binding(&mut actor, chain_domain(), machine_binding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
    assert!(matches!(
        sign_unbinding(&mut actor, chain_domain(), machine_unbinding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
    assert_eq!(raw(&store, ROOT_SEED_USER), None);
    assert_eq!(raw(&store, ROOT_STATE_USER), None);
}

#[tokio::test]
async fn plaintext_root_refuses_signing() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    create(&mut actor).await;

    assert!(matches!(
        sign_binding(&mut actor, chain_domain(), machine_binding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
    assert!(matches!(
        sign_unbinding(&mut actor, chain_domain(), machine_unbinding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
}

#[tokio::test]
async fn durable_root_change_refuses_in_memory_key() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let other = public_key_of(&[8u8; ROOT_SEED_LEN]);
    put(
        &store,
        ROOT_STATE_USER,
        &metadata_bytes(1, RootHolder::WrappedLocked, other),
    );

    assert!(matches!(
        sign_binding(&mut actor, chain_domain(), machine_binding()).await,
        Err(EnclaveError::RootNotUnlocked)
    ));
}

#[tokio::test]
async fn signing_preserves_root_custody_records() {
    let store = store();
    let (mut actor, _broadcasts) = actor(&store);
    create_wrapped(&mut actor, "correct horse").await;
    let metadata_before = raw(&store, ROOT_STATE_USER);
    let index_before = raw(&store, "mechanisms-v1");
    let state_before = read_state(&mut actor).await;
    let domain = actor.keyring.certificate_anchor().unwrap().unwrap().domain;

    sign_binding(&mut actor, domain, machine_binding())
        .await
        .expect("unlocked root signs a binding");
    sign_unbinding(&mut actor, domain, machine_unbinding())
        .await
        .expect("unlocked root signs an unbinding");

    assert_eq!(raw(&store, ROOT_STATE_USER), metadata_before);
    assert_eq!(raw(&store, "mechanisms-v1"), index_before);
    assert_eq!(read_state(&mut actor).await, state_before);
}

#[test]
fn certification_responses_do_not_publish_root_state() {
    let response = EnclaveResponse::MachineBindingSigned {
        signed: SignedBody {
            body: machine_binding(),
            signer: PublicKey([0u8; 32]),
            sig: [0u8; 64],
        },
    };

    assert!(root_state_broadcast(&response).is_none());
}
