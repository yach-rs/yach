//! Durable handoff for a verified identity adoption.

use std::fs;
#[cfg(unix)]
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use aves::auth::MachineIssuerId;
use aves::coordination::{DomainId, GenesisDescriptor, SignedBody, UserId};
use keyring_core::api::CredentialStore;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::enclave::AdoptionKeyring;
use crate::enclave::certificates::{PairingBundle, verify_certificates, verify_creator_descriptor};
use crate::labels::pairing as labels;
use crate::user::{reset_for_adoption, write_adopted_user};
use crate::utils::error::YachError;
use crate::utils::migrations::apply_all_migrations;

const MARKER: &str = "pending-adoption.json";
const BUNDLE: &str = "bundle.json";
const PAIRED_HOST: &str = "paired-host.json";

/// Replaces the phone's authenticated host record without changing enrollment.
pub fn write_paired_host(data_dir: &Path, host: &MachineIssuerId) -> io::Result<()> {
    let write = || -> io::Result<()> {
        let mut pending = NamedTempFile::new_in(data_dir)?;
        serde_json::to_writer(&mut pending, host).map_err(io::Error::other)?;
        pending.flush()?;
        pending.as_file().sync_all()?;
        pending
            .persist(data_dir.join(PAIRED_HOST))
            .map_err(|error| error.error)?;
        sync_directory(data_dir)
    };
    write().map_err(|error| io::Error::new(error.kind(), labels::HOST_WRITE))
}

/// Reads the pinned host, distinguishing an absent record from an invalid one.
pub fn read_paired_host(data_dir: &Path) -> io::Result<Option<MachineIssuerId>> {
    match fs::read(data_dir.join(PAIRED_HOST)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, labels::HOST_INVALID)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io::Error::new(error.kind(), labels::HOST_READ)),
    }
}

/// Identity facts verified by the pairing exchange before the user confirms history loss.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdoptionDescriptor {
    pub(crate) user_id: UserId,
    pub(crate) trust_anchor: [u8; 32],
    pub(crate) domain: DomainId,
    pub(crate) source_machine: MachineIssuerId,
    #[serde(default)]
    phase: AdoptionPhase,
}

/// Records the verified descriptor after explicit confirmation; never replaces an existing handoff.
pub(crate) fn persist_pending_adoption(config_dir: &Path, descriptor: &AdoptionDescriptor) -> io::Result<()> {
    let mut pending = NamedTempFile::new_in(config_dir)?;
    serde_json::to_writer(&mut pending, descriptor).map_err(io::Error::other)?;
    pending.flush()?;
    pending.as_file().sync_all()?;
    pending
        .persist_noclobber(config_dir.join(MARKER))
        .map_err(|error| error.error)?;
    #[cfg(unix)]
    File::open(config_dir)?.sync_all()?;
    Ok(())
}

/// Validates before publishing the bundle, then publishes the marker last for recovery.
pub(crate) fn persist_pairing_bundle(
    config_dir: &Path,
    source_machine: MachineIssuerId,
    bundle: &PairingBundle,
) -> io::Result<()> {
    verify_certificates(&bundle.anchor, bundle.user_id, &bundle.bindings, &bundle.unbindings)
        .map_err(io::Error::other)?;
    if !bundle.profile.is_valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The pending identity adoption does not match its verified pairing bundle.",
        ));
    }
    if let Some(bytes) = &bundle.creator_descriptor {
        verify_creator_descriptor(&bundle.anchor, bytes).map_err(io::Error::other)?;
        let signed: SignedBody<GenesisDescriptor> = serde_json::from_slice(bytes).map_err(io::Error::other)?;
        if signed.body.owner_user != bundle.user_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The pending identity adoption does not match its verified pairing bundle.",
            ));
        }
    }
    match fs::symlink_metadata(config_dir.join(MARKER)) {
        Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let descriptor = AdoptionDescriptor {
        user_id: bundle.user_id,
        trust_anchor: bundle.anchor.public_key.0,
        domain: bundle.anchor.domain,
        source_machine,
        phase: AdoptionPhase::Staged,
    };
    let mut pending = NamedTempFile::new_in(config_dir)?;
    serde_json::to_writer(&mut pending, bundle).map_err(io::Error::other)?;
    pending.flush()?;
    pending.as_file().sync_all()?;
    pending
        .persist_noclobber(config_dir.join(BUNDLE))
        .map_err(|error| error.error)?;
    #[cfg(unix)]
    File::open(config_dir)?.sync_all()?;
    if let Err(error) = persist_pending_adoption(config_dir, &descriptor) {
        if matches!(fs::symlink_metadata(config_dir.join(MARKER)), Err(ref e) if e.kind() == io::ErrorKind::NotFound) {
            let _ = fs::remove_file(config_dir.join(BUNDLE));
        }
        return Err(error);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum AdoptionPhase {
    #[default]
    Staged,
    ResetDone,
    Imported,
    UserWritten,
}

fn save_phase(config_dir: &Path, marker: &AdoptionDescriptor) -> io::Result<()> {
    let mut pending = NamedTempFile::new_in(config_dir)?;
    serde_json::to_writer(&mut pending, marker).map_err(io::Error::other)?;
    pending.flush()?;
    pending.as_file().sync_all()?;
    pending
        .persist(config_dir.join(MARKER))
        .map_err(|error| error.error)?;
    sync_directory(config_dir)
}

fn sync_directory(config_dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(config_dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = config_dir;
    Ok(())
}

/// Resumes the confirmed adoption before constructing any backend domain.
pub async fn recover_pending_adoption(config_dir: &Path) -> Result<(), YachError> {
    recover_pending_adoption_with_store(config_dir, None).await
}

/// Resumes adoption using the initialized platform credential store when supplied.
pub async fn recover_pending_adoption_with_store(
    config_dir: &Path,
    store: Option<Arc<CredentialStore>>,
) -> Result<(), YachError> {
    recover_with_keyring(config_dir, &AdoptionKeyring::native(config_dir, store), || Ok(())).await
}

async fn recover_with_keyring(
    config_dir: &Path,
    keyring: &AdoptionKeyring,
    before_marker_removal: impl FnOnce() -> io::Result<()>,
) -> Result<(), YachError> {
    let bytes = match fs::read(config_dir.join(MARKER)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut marker: AdoptionDescriptor = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if marker.phase != AdoptionPhase::UserWritten {
        let bytes = fs::read(config_dir.join(BUNDLE))?;
        let bundle: PairingBundle = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if !bundle.profile.is_valid()
            || bundle.user_id != marker.user_id
            || bundle.anchor.public_key.0 != marker.trust_anchor
            || bundle.anchor.domain != marker.domain
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The pending identity adoption does not match its verified pairing bundle.",
            )
            .into());
        }
        verify_certificates(&bundle.anchor, bundle.user_id, &bundle.bindings, &bundle.unbindings)?;
        if let Some(bytes) = &bundle.creator_descriptor {
            verify_creator_descriptor(&bundle.anchor, bytes)?;
            let signed: SignedBody<GenesisDescriptor> = serde_json::from_slice(bytes).map_err(io::Error::other)?;
            if signed.body.owner_user != bundle.user_id {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The pending identity adoption does not match its verified pairing bundle.",
                )
                .into());
            }
        }
        if marker.phase == AdoptionPhase::Staged {
            apply_all_migrations(config_dir).await?;
            if keyring.check_existing_descriptor(&bundle)? {
                keyring.clear_root_only()?;
            } else {
                keyring.clear()?;
            }
            reset_for_adoption(config_dir, marker.user_id).await?;
            marker.phase = AdoptionPhase::ResetDone;
            save_phase(config_dir, &marker)?;
        }
        if marker.phase == AdoptionPhase::ResetDone {
            keyring.import(&bundle)?;
            marker.phase = AdoptionPhase::Imported;
            save_phase(config_dir, &marker)?;
        }
        if marker.phase == AdoptionPhase::Imported {
            write_adopted_user(
                config_dir,
                marker.user_id,
                &bundle.profile,
                marker.source_machine.clone(),
            )
            .await?;
            marker.phase = AdoptionPhase::UserWritten;
            save_phase(config_dir, &marker)?;
        }
    }
    match fs::remove_file(config_dir.join(BUNDLE)) {
        Ok(()) => sync_directory(config_dir)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    before_marker_removal()?;
    fs::remove_file(config_dir.join(MARKER))?;
    sync_directory(config_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ProfileRoots;
    use crate::coordination::MachineUnbound;
    use crate::enclave::certificates::{Anchor, PairingBill, PairingProfile};
    use crate::ticket::ProjectId;
    use crate::user::{BillNumber, UserState, ViewKey};
    use aves::coordination::{MachineId, PublicKey};
    use ed25519_dalek::{Signer, SigningKey};
    use keyring_core::api::CredentialStoreApi;
    use keyring_core::mock::Store;

    #[test]
    fn paired_host_is_replaced_without_touching_adoption() {
        let directory = tempfile::tempdir().unwrap();
        let first: MachineIssuerId = iroh::SecretKey::generate().public().into();
        let second: MachineIssuerId = iroh::SecretKey::generate().public().into();
        assert!(read_paired_host(directory.path()).unwrap().is_none());
        fs::write(directory.path().join(MARKER), b"unchanged").unwrap();
        write_paired_host(directory.path(), &first).unwrap();
        assert_eq!(read_paired_host(directory.path()).unwrap(), Some(first));
        write_paired_host(directory.path(), &second).unwrap();
        assert_eq!(read_paired_host(directory.path()).unwrap(), Some(second));
        assert_eq!(fs::read(directory.path().join(MARKER)).unwrap(), b"unchanged");
        fs::write(directory.path().join(PAIRED_HOST), b"invalid").unwrap();
        assert!(read_paired_host(directory.path()).is_err());
    }

    #[tokio::test]
    async fn adoption_recovery_uses_the_injected_store() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new().unwrap();
        let incoming = bundle();
        let peer = iroh::SecretKey::generate().public().into();
        persist_pairing_bundle(directory.path(), peer, &incoming).unwrap();
        recover_pending_adoption_with_store(directory.path(), Some(store.clone()))
            .await
            .unwrap();
        let service = ProfileRoots::keyring_service_for(directory.path(), "yach.enclave");
        let bytes = store
            .build(&service, "certificate-anchor-v1", None)
            .unwrap()
            .get_secret()
            .unwrap();
        let anchor: Anchor = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(anchor, incoming.anchor);
    }

    fn bundle() -> PairingBundle {
        let key = SigningKey::from_bytes(&[8; 32]);
        let user_id = UserId([7; 32]);
        let domain = DomainId([3; 32]);
        let body = MachineUnbound {
            user: user_id,
            machine: MachineId([1; 32]),
            effective_at: 0,
            compromised_from: None,
        };
        let mut preimage = b"aves/coordination/record/machine-unbound/v1".to_vec();
        preimage.extend_from_slice(domain.as_bytes());
        serde_json::to_writer(&mut preimage, &body).unwrap();
        let public_key = PublicKey(key.verifying_key().to_bytes());
        PairingBundle {
            user_id,
            anchor: Anchor { public_key, domain },
            bindings: Vec::new(),
            unbindings: vec![SignedBody {
                body,
                signer: public_key,
                sig: key.sign(&preimage).to_bytes(),
            }],
            profile: PairingProfile {
                display_name: Some("Ada".into()),
                avatar_letter: Some("A".into()),
                sonya_project_id: Some(ProjectId("sonya-shared".into())),
                bills: vec![PairingBill {
                    number: BillNumber::Bill01,
                    reason: "approved".into(),
                    earned_at: 123,
                }],
                approval_evidence: None,
            },
            creator_descriptor: None,
        }
    }

    #[test]
    fn pairing_profile_round_trips_without_celebration_state() {
        let original = bundle();
        let encoded = serde_json::to_value(&original).unwrap();
        assert_eq!(encoded["profile"]["bills"][0]["reason"], "approved");
        assert!(
            encoded["profile"]["bills"][0]
                .get("celebration_shown")
                .is_none()
        );
        let decoded: PairingBundle = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.profile, original.profile);
        let mut new_profile = original.profile;
        new_profile.approval_evidence = Some(false);
        let encoded = serde_json::to_value(&new_profile).unwrap();
        assert_eq!(encoded["approval_evidence"], false);
        assert_eq!(serde_json::from_value::<PairingProfile>(encoded).unwrap(), new_profile);
    }

    #[test]
    fn pairing_bundle_accepts_old_and_new_creator_descriptor_fields() {
        let mut value = serde_json::to_value(bundle()).unwrap();
        value.as_object_mut().unwrap().remove("creator_descriptor");
        let old: PairingBundle = serde_json::from_value(value.clone()).unwrap();
        assert!(old.creator_descriptor.is_none());
        value["creator_descriptor"] = serde_json::json!([1, 2, 3]);
        let new: PairingBundle = serde_json::from_value(value).unwrap();
        assert_eq!(new.creator_descriptor, Some(vec![1, 2, 3]));
    }

    #[test]
    fn descriptor_is_not_silently_discarded_during_adoption() {
        let directory = tempfile::tempdir().unwrap();
        let mut incoming = bundle();
        incoming.creator_descriptor = Some(vec![1, 2, 3]);
        let peer = iroh::SecretKey::generate().public().into();
        assert!(persist_pairing_bundle(directory.path(), peer, &incoming).is_err());
        assert!(!directory.path().join(MARKER).exists());
        assert!(!directory.path().join(BUNDLE).exists());
    }

    #[test]
    fn verified_descriptor_is_pinned_during_import() {
        use crate::enclave::certificates::CreatorDescriptorState;
        use aves::coordination::{AUTHORITY_RULES_VERSION, ChainKind, PublicKey, RegisteredTransaction};
        let mut incoming = bundle();
        let key = SigningKey::from_bytes(&[8; 32]);
        let creator = PublicKey([4; 32]);
        let body = GenesisDescriptor {
            domain: incoming.anchor.domain,
            kind: ChainKind::Personal,
            owner_user: incoming.user_id,
            owner_root: incoming.anchor.public_key,
            creator_machine: creator,
            initial_roster: vec![(creator, 1)],
            rules_version: AUTHORITY_RULES_VERSION,
        };
        let mut preimage = GenesisDescriptor::PURPOSE.as_bytes().to_vec();
        preimage.extend_from_slice(incoming.anchor.domain.as_bytes());
        serde_json::to_writer(&mut preimage, &body).unwrap();
        let signed = SignedBody {
            body,
            signer: incoming.anchor.public_key,
            sig: key.sign(&preimage).to_bytes(),
        };
        incoming.creator_descriptor = Some(serde_json::to_vec(&signed).unwrap());
        let directory = tempfile::tempdir().unwrap();
        let peer = iroh::SecretKey::generate().public().into();
        persist_pairing_bundle(directory.path(), peer, &incoming).unwrap();
        let store = Store::new().unwrap();
        let keyring = AdoptionKeyring::isolated(store.clone());
        keyring.import(&incoming).unwrap();
        let bytes = store
            .build("yach.enclave", "personal-creator-descriptor-v1", None)
            .unwrap()
            .get_secret()
            .unwrap();
        let state: CreatorDescriptorState = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(state, CreatorDescriptorState::Joined { .. }));
    }

    #[test]
    fn invalid_profile_is_rejected_before_staging() {
        let directory = tempfile::tempdir().unwrap();
        let mut invalid = bundle();
        invalid.profile.bills.push(invalid.profile.bills[0].clone());
        let peer = iroh::SecretKey::generate().public().into();
        assert!(persist_pairing_bundle(directory.path(), peer, &invalid).is_err());
        assert!(!directory.path().join(MARKER).exists());
        assert!(!directory.path().join(BUNDLE).exists());
    }

    #[test]
    fn verified_bundle_is_written_before_the_adoption_marker() {
        let directory = tempfile::tempdir().unwrap();
        let peer = iroh::SecretKey::generate().public().into();
        persist_pairing_bundle(directory.path(), peer, &bundle()).unwrap();
        assert!(directory.path().join(MARKER).exists());
        assert!(directory.path().join(BUNDLE).exists());
    }

    #[test]
    fn invalid_certificate_does_not_write_a_handoff() {
        let directory = tempfile::tempdir().unwrap();
        let mut bundle = bundle();
        bundle.unbindings.push(SignedBody {
            body: MachineUnbound {
                user: bundle.user_id,
                machine: MachineId([1; 32]),
                effective_at: 0,
                compromised_from: None,
            },
            signer: PublicKey([0; 32]),
            sig: [0; 64],
        });
        let peer = iroh::SecretKey::generate().public().into();
        assert!(persist_pairing_bundle(directory.path(), peer, &bundle).is_err());
        assert!(!directory.path().join(MARKER).exists());
        assert!(!directory.path().join(BUNDLE).exists());
    }

    #[tokio::test]
    async fn completed_handoff_resumes_without_bundle_and_preserves_other_files() {
        let directory = tempfile::tempdir().unwrap();
        let preserved = directory.path().join("provider-settings");
        fs::write(&preserved, b"preserve").unwrap();
        let descriptor = AdoptionDescriptor {
            user_id: UserId([7; 32]),
            trust_anchor: [9; 32],
            domain: DomainId([3; 32]),
            source_machine: iroh::SecretKey::generate().public().into(),
            phase: AdoptionPhase::UserWritten,
        };
        persist_pending_adoption(directory.path(), &descriptor).unwrap();
        recover_pending_adoption(directory.path()).await.unwrap();
        recover_pending_adoption(directory.path()).await.unwrap();
        assert_eq!(fs::read(preserved).unwrap(), b"preserve");
        assert!(!directory.path().join(MARKER).exists());
    }

    #[tokio::test]
    async fn imported_phase_resumes_user_write_and_removes_handoff() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let peer = iroh::SecretKey::generate().public().into();
        persist_pairing_bundle(directory.path(), peer, &bundle()).unwrap();
        let bytes = fs::read(directory.path().join(MARKER)).unwrap();
        let mut descriptor: AdoptionDescriptor = serde_json::from_slice(&bytes).unwrap();
        descriptor.phase = AdoptionPhase::Imported;
        save_phase(directory.path(), &descriptor).unwrap();
        recover_pending_adoption(directory.path()).await.unwrap();
        assert!(!directory.path().join(BUNDLE).exists());
        assert!(!directory.path().join(MARKER).exists());
        let database = crate::utils::database::open_local_db(directory.path())
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&database)
            .await
            .unwrap();
        let mut rows = connection
            .query("SELECT state FROM user_state WHERE id = 1", ())
            .await
            .unwrap();
        let json: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        let state: UserState = serde_json::from_str(&json).unwrap();
        assert_eq!(state.public_id, Some(UserId([7; 32])));
        assert_eq!(state.display_name.as_deref(), Some("Ada"));
        assert_eq!(state.avatar_letter.as_deref(), Some("A"));
        assert_eq!(state.sonya_project_id, Some(ProjectId("sonya-shared".into())));
        assert!(state.unlocked_views.contains(&ViewKey::Flows));
        assert_eq!(state.bills.len(), 2);
        assert_eq!(state.bills[0].number, BillNumber::Bill01);
        assert_eq!(state.bills[0].reason, "approved");
        assert_eq!(state.bills[0].earned_at, 123);
        assert!(state.bills[0].celebration_shown);
        assert_eq!(state.bills[1].number, BillNumber::Bill02Approval);
        assert!(state.bills[1].celebration_shown);
    }

    async fn resume_after_interruption(phase: AdoptionPhase) {
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path();
        apply_all_migrations(config_dir).await.unwrap();
        let store = Store::new().unwrap();
        let keyring = AdoptionKeyring::isolated(store.clone());
        let bundle = bundle();
        let database = crate::utils::database::open_local_db(config_dir)
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&database)
            .await
            .unwrap();
        let mut initial = UserState::default();
        initial.first_touch.selected_provider = Some("local-provider".into());
        initial.first_touch.provider_connected = true;
        initial.first_touch.project_id = Some(ProjectId("old-project".into()));
        initial.first_touch.task_context = Some("old-task".into());
        initial.first_touch.hello_world_cue = crate::user::HelloWorldCueState::Pending;
        connection.execute("INSERT INTO user_state (id, state) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET state = excluded.state", (serde_json::to_string(&initial).unwrap(),)).await.unwrap();
        drop(connection);
        let peer = iroh::SecretKey::generate().public().into();
        persist_pairing_bundle(config_dir, peer, &bundle).unwrap();

        // Model an interruption after the phase's effects but before advancing its marker.
        keyring.clear().unwrap();
        reset_for_adoption(config_dir, bundle.user_id)
            .await
            .unwrap();
        if phase == AdoptionPhase::ResetDone || phase == AdoptionPhase::Imported {
            let bytes = fs::read(config_dir.join(MARKER)).unwrap();
            let mut descriptor: AdoptionDescriptor = serde_json::from_slice(&bytes).unwrap();
            descriptor.phase = phase;
            save_phase(config_dir, &descriptor).unwrap();
            keyring.import(&bundle).unwrap();
        }

        let result = recover_with_keyring(config_dir, &keyring, || {
            assert!(!config_dir.join(BUNDLE).exists());
            assert!(config_dir.join(MARKER).exists());
            Err(io::Error::other("simulated interruption before marker removal"))
        })
        .await;
        assert!(result.is_err());
        let bytes = fs::read(config_dir.join(MARKER)).unwrap();
        let marker: AdoptionDescriptor = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(marker.phase, AdoptionPhase::UserWritten);
        recover_with_keyring(config_dir, &keyring, || Ok(()))
            .await
            .unwrap();
        assert!(!config_dir.join(MARKER).exists());
        assert!(!config_dir.join(BUNDLE).exists());
        let anchor = store
            .build("yach.enclave", "certificate-anchor-v1", None)
            .unwrap()
            .get_secret()
            .unwrap();
        let anchor: Anchor = serde_json::from_slice(&anchor).unwrap();
        assert_eq!(anchor, bundle.anchor);
        let certificates = store
            .build("yach.enclave", "machine-certificates-v1", None)
            .unwrap()
            .get_secret()
            .unwrap();
        let certificates: serde_json::Value = serde_json::from_slice(&certificates).unwrap();
        assert_eq!(
            certificates["unbindings"].as_array().unwrap().len(),
            bundle.unbindings.len()
        );
        let database = crate::utils::database::open_local_db(config_dir)
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&database)
            .await
            .unwrap();
        let mut rows = connection
            .query("SELECT state FROM user_state WHERE id = 1", ())
            .await
            .unwrap();
        let json: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        let state: UserState = serde_json::from_str(&json).unwrap();
        assert_eq!(state.public_id, Some(bundle.user_id));
        assert_eq!(state.first_touch.selected_provider.as_deref(), Some("local-provider"));
        assert!(state.first_touch.finished);
        assert!(!state.first_touch.provider_connected);
        assert!(state.first_touch.project_id.is_none());
        assert!(state.first_touch.task_context.is_none());
        assert_eq!(state.first_touch.hello_world_cue, crate::user::HelloWorldCueState::None);
    }

    #[tokio::test]
    async fn interrupted_staged_adoption_resumes_to_completion() {
        resume_after_interruption(AdoptionPhase::Staged).await;
    }

    #[tokio::test]
    async fn interrupted_reset_done_adoption_resumes_to_completion() {
        resume_after_interruption(AdoptionPhase::ResetDone).await;
    }

    #[tokio::test]
    async fn interrupted_imported_adoption_resumes_to_completion() {
        resume_after_interruption(AdoptionPhase::Imported).await;
    }

    #[tokio::test]
    async fn new_regime_profile_only_unlocks_with_approval_bill() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let mut profile = bundle().profile;
        profile.approval_evidence = Some(false);
        let source: MachineIssuerId = iroh::SecretKey::generate().public().into();
        write_adopted_user(directory.path(), UserId([7; 32]), &profile, source.clone())
            .await
            .unwrap();
        let database = crate::utils::database::open_local_db(directory.path())
            .await
            .unwrap();
        let connection = aves::utils::database::connect_database(&database)
            .await
            .unwrap();
        let mut rows = connection
            .query("SELECT state FROM user_state WHERE id = 1", ())
            .await
            .unwrap();
        let state: UserState = serde_json::from_str(
            &rows
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
        )
        .unwrap();
        drop(rows);
        assert_eq!(state.first_touch.pending_profile_import, Some(source.clone()));
        assert!(!state.tabs_unlocked());
        assert!(
            !state
                .bills
                .iter()
                .any(|bill| bill.number == BillNumber::Bill02Approval)
        );
        profile.approval_evidence = Some(true);
        profile.bills.push(PairingBill {
            number: BillNumber::Bill02Approval,
            reason: "first approval".into(),
            earned_at: 456,
        });
        write_adopted_user(directory.path(), UserId([7; 32]), &profile, source)
            .await
            .unwrap();
        let mut rows = connection
            .query("SELECT state FROM user_state WHERE id = 1", ())
            .await
            .unwrap();
        let state: UserState = serde_json::from_str(
            &rows
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
        )
        .unwrap();
        assert!(state.tabs_unlocked());
        let bill = state
            .bills
            .iter()
            .find(|bill| bill.number == BillNumber::Bill02Approval)
            .unwrap();
        assert_eq!(bill.reason, "first approval");
        assert_eq!(bill.earned_at, 456);
        assert!(bill.celebration_shown);
    }

    #[test]
    fn existing_handoff_cannot_be_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let descriptor = AdoptionDescriptor {
            user_id: UserId([1; 32]),
            trust_anchor: [2; 32],
            domain: DomainId([3; 32]),
            source_machine: iroh::SecretKey::generate().public().into(),
            phase: AdoptionPhase::Staged,
        };
        persist_pending_adoption(directory.path(), &descriptor).unwrap();
        let original = fs::read(directory.path().join(MARKER)).unwrap();
        assert!(persist_pending_adoption(directory.path(), &descriptor).is_err());
        assert_eq!(fs::read(directory.path().join(MARKER)).unwrap(), original);
    }
}
