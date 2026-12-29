use aves::coordination::UserId;
use aves::machine::{MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};
use corv::DiscussSessionId;
use serde_json::{Value, from_value, to_value};
use tempfile::tempdir;
use tokio::sync::mpsc;

use super::Actor;
use crate::enclave::RootStatus;
use crate::ticket::ProjectId;
use crate::user::messages::{UserRequestPayload, UserResponse};
use crate::user::types::{
    Bill, BillNumber, CreateStickyNote, FirstTouch, HelloWorldCueState, PersonalChainRole, StickyNote, StickyNoteId,
    UpdateStickyNote, UserError, UserPublicIdentity, UserState, ViewKey, WorkshopRoom,
};
use crate::utils::migrations::apply_all_migrations;

struct PersonalRootSigner;

#[async_trait::async_trait]
impl crate::enclave::EnclaveRootSigningService for PersonalRootSigner {
    async fn sign_root_record(
        &self,
        input: crate::enclave::SignRootRecordInput,
    ) -> Result<crate::enclave::RootRecordSignedOutput, crate::enclave::EnclaveError> {
        use crate::enclave::{PersonalBootstrap, RootRecord};
        use aves::coordination::{PublicKey, SignedBody};
        let bytes = match input.record {
            RootRecord::PersonalBootstrap(PersonalBootstrap::UserRegistered(body)) => serde_json::to_vec(&SignedBody {
                body,
                signer: PublicKey([7; 32]),
                sig: [1; 64],
            })
            .unwrap(),
            RootRecord::PersonalBootstrap(PersonalBootstrap::MachineBound(body)) => serde_json::to_vec(&SignedBody {
                body,
                signer: PublicKey([7; 32]),
                sig: [1; 64],
            })
            .unwrap(),
            RootRecord::MemberPowerChanged(body) => serde_json::to_vec(&SignedBody {
                body,
                signer: PublicKey([7; 32]),
                sig: [1; 64],
            })
            .unwrap(),
            RootRecord::MemberValidatorSplitChanged(body) => serde_json::to_vec(&SignedBody {
                body,
                signer: PublicKey([7; 32]),
                sig: [1; 64],
            })
            .unwrap(),
            _ => panic!("unexpected root record"),
        };
        Ok(crate::enclave::RootRecordSignedOutput { signed_bytes: bytes })
    }
}

struct PersonalMachineSigner;

#[async_trait::async_trait]
impl crate::coordination::YachCoordinationSudoService for PersonalMachineSigner {
    async fn sign_machine_record(
        &self,
        input: crate::coordination::SignMachineRecordTypedInput,
    ) -> Result<crate::coordination::CoordinationSigned, crate::coordination::YachCoordinationError> {
        use crate::coordination::SignableMachineRecord;
        use aves::coordination::{CoordinationEventId, SignedBody};
        let SignableMachineRecord::MachineRegistered(body) = input.record else {
            panic!("unexpected machine record")
        };
        let signer = body.machine_key;
        Ok(crate::coordination::CoordinationSigned {
            signed_bytes: serde_json::to_vec(&SignedBody {
                body,
                signer,
                sig: [2; 64],
            })
            .unwrap(),
            event_id: CoordinationEventId::from_bytes([9; 32]),
        })
    }
}

fn personal_fixture() -> (
    crate::enclave::certificates::CreatorDescriptor,
    crate::enclave::certificates::PairingBundle,
    aves::machine::MachineStatus,
) {
    use crate::enclave::certificates::{Anchor, CreatorDescriptor, PairingBundle, PairingProfile};
    use aves::coordination::{
        AUTHORITY_RULES_VERSION, ChainKind, DomainId, GenesisDescriptor, GenesisFingerprint, PublicKey, SignedBody,
    };
    let transport = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public());
    let key = gix::ObjectId::from_hex(transport.to_string().as_bytes()).unwrap();
    let machine = PublicKey(key.as_bytes().try_into().unwrap());
    let domain = DomainId([4; 32]);
    let root = PublicKey([7; 32]);
    let user = UserId([8; 32]);
    let body = GenesisDescriptor {
        domain,
        kind: ChainKind::Personal,
        owner_user: user,
        owner_root: root,
        creator_machine: machine,
        initial_roster: vec![(machine, 1)],
        rules_version: AUTHORITY_RULES_VERSION,
    };
    let descriptor = CreatorDescriptor {
        signed_bytes: serde_json::to_vec(&SignedBody {
            body,
            signer: root,
            sig: [1; 64],
        })
        .unwrap(),
        fingerprint: GenesisFingerprint([5; 32]),
    };
    let bundle = PairingBundle {
        user_id: user,
        anchor: Anchor {
            public_key: root,
            domain,
        },
        bindings: vec![],
        unbindings: vec![],
        profile: PairingProfile::default(),
        creator_descriptor: Some(descriptor.signed_bytes.clone()),
    };
    let status = MachineStatus {
        inventory: MachineInventory {
            local: MachineRecord {
                machine_key: transport.to_string(),
                name: "fixture".into(),
            },
        },
        transport_identity: transport,
        peers: PeerAvailability {
            admitted_remote_machines: vec![],
            online: OnlineState::Unavailable,
        },
    };
    (descriptor, bundle, status)
}

fn personal_work(
    path: &std::path::Path,
    context: aves::bus::BusRpcContext,
    root: RootStatus,
    descriptor: crate::enclave::certificates::CreatorDescriptorState,
) -> super::PersonalChainWork {
    use crate::enclave::{EnclaveManagementService, EnclaveRootSigningService};
    use aves::runtime::ServiceReader;
    use std::sync::Arc;
    let (_, bundle, _) = personal_fixture();
    let enclave: Arc<dyn EnclaveManagementService> =
        crate::enclave::personal_chain_test_service(root, descriptor, bundle, aves::coordination::PublicKey([6; 32]));
    let root_signer: Arc<dyn EnclaveRootSigningService> = Arc::new(PersonalRootSigner);
    let machine_signer: Arc<dyn crate::coordination::YachCoordinationSudoService> = Arc::new(PersonalMachineSigner);
    let (state, _) = tokio::sync::watch::channel(crate::user::PersonalChainState::Initializing);
    super::PersonalChainWork {
        config_dir: path.to_path_buf(),
        context,
        enclave: ServiceReader::from_published_test_service(enclave),
        root_signing: ServiceReader::from_published_test_service(root_signer),
        machine_signing: ServiceReader::from_published_test_service(machine_signer),
        state,
        sonya: None,
    }
}

#[tokio::test]
async fn personal_chain_locked_without_descriptor_waits_for_unlock() {
    let dir = tempdir().unwrap();
    let work = personal_work(
        dir.path(),
        aves::bus::BusRpcContext::unavailable(),
        RootStatus::Locked { public_key: [7; 32] },
        crate::enclave::certificates::CreatorDescriptorState::None,
    );
    assert_eq!(
        work.initialize().await,
        crate::user::PersonalChainState::Pending {
            reason: crate::user::PersonalChainPendingReason::RootLocked
        }
    );
}

#[tokio::test]
async fn personal_chain_conflict_stops_host() {
    use crate::enclave::certificates::CreatorDescriptorState;
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{CoordinationRequest, CoordinationRequestPayload, CoordinationResponse};
    use aves::utils::test_support::MockBus;
    let dir = tempdir().unwrap();
    let (descriptor, _, _) = personal_fixture();
    let (sender, mut bus) = MockBus::new(4);
    let server = tokio::spawn(async move {
        let envelope = bus.recv_request().await.unwrap();
        let request = envelope
            .test_downcast::<CoordinationRequest>()
            .ok()
            .unwrap();
        assert!(
            matches!(request.payload, CoordinationRequestPayload::StopServer { domain } if domain == aves::coordination::DomainId([4; 32]))
        );
        request
            .reply_to
            .send(Ok(CoordinationResponse::ServerStopped))
            .unwrap();
    });
    let work = personal_work(
        dir.path(),
        BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into())),
        RootStatus::Unlocked { public_key: [7; 32] },
        CreatorDescriptorState::Conflict {
            existing: descriptor.clone(),
            observed: descriptor,
        },
    );
    assert_eq!(work.initialize().await, crate::user::PersonalChainState::Conflict);
    server.await.unwrap();
}

#[tokio::test]
async fn personal_chain_creator_genesis_precedes_registration_and_binding() {
    use crate::coordination::{
        MachineRecord as ChainMachine, YachCoordinationDomain, YachCoordinationRequest, YachCoordinationRequestPayload,
        YachCoordinationResponse,
    };
    use crate::enclave::certificates::CreatorDescriptorState;
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
    };
    use aves::coordination::{ChainRecord, CoordinationDomain, CoordinationEventId, DomainId, Height};
    use aves::machine::{
        MachineDomain,
        messages::{MachineRequest, MachineRequestPayload, MachineResponse},
    };
    use aves::utils::{database::connect_database, test_support::MockBus};
    use std::any::TypeId;
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = crate::utils::database::open_local_db(dir.path())
        .await
        .unwrap();
    let connection = connect_database(&db).await.unwrap();
    let user = UserState {
        public_id: Some(UserId([8; 32])),
        ..UserState::default()
    };
    connection
        .execute(super::WRITE_SQL, (serde_json::to_string(&user).unwrap(),))
        .await
        .unwrap();
    let (descriptor, _, machine) = personal_fixture();
    let (sender, mut bus) = MockBus::new(16);
    let observed = Arc::new(Mutex::new(Vec::new()));
    let events = observed.clone();
    let server = tokio::spawn(async move {
        let mut committed = HashSet::new();
        while let Some(envelope) = bus.recv_request().await {
            if envelope.test_target() == TypeId::of::<MachineDomain>() {
                let request = envelope.test_downcast::<MachineRequest>().ok().unwrap();
                assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
                request
                    .reply_to
                    .send(Ok(MachineResponse::MachineStatus {
                        status: machine.clone(),
                    }))
                    .unwrap();
                continue;
            }
            if envelope.test_target() == TypeId::of::<YachCoordinationDomain>() {
                let request = envelope
                    .test_downcast::<YachCoordinationRequest>()
                    .ok()
                    .unwrap();
                let response = match request.payload {
                    YachCoordinationRequestPayload::RegisterMachine { .. } => {
                        events.lock().unwrap().push("machine");
                        let event_id = CoordinationEventId::from_bytes([9; 32]);
                        committed.insert(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    YachCoordinationRequestPayload::RegisterUser { record, .. } => {
                        events.lock().unwrap().push("user");
                        let event_id = super::event_id(&super::PersonalEvent::UserRegistered(&record)).unwrap();
                        committed.insert(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    YachCoordinationRequestPayload::GetMachine { machine, .. } => YachCoordinationResponse::Machine {
                        record: Some(ChainMachine {
                            machine,
                            registrations: vec![],
                            bindings: vec![],
                            unbindings: vec![],
                        }),
                    },
                    YachCoordinationRequestPayload::BindMachine { record, .. } => {
                        events.lock().unwrap().push("binding");
                        let event_id = super::event_id(&super::PersonalEvent::MachineBound(&record)).unwrap();
                        committed.insert(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    _ => panic!("unexpected coordination request"),
                };
                request.reply_to.send(Ok(response)).unwrap();
                continue;
            }
            assert_eq!(envelope.test_target(), TypeId::of::<CoordinationDomain>());
            let request = envelope
                .test_downcast::<CoordinationRequest>()
                .ok()
                .unwrap();
            let response = match request.payload {
                CoordinationRequestPayload::Genesis { domain, .. } => {
                    events.lock().unwrap().push("genesis");
                    CoordinationResponse::Chain {
                        record: ChainRecord {
                            domain,
                            height: Height(0),
                        },
                    }
                }
                CoordinationRequestPayload::StartServer { .. } => CoordinationResponse::ServerStarted,
                CoordinationRequestPayload::GetSubmissionStatus { event_id, .. } => {
                    CoordinationResponse::SubmissionStatus {
                        status: if committed.contains(&event_id) {
                            SubmissionStatus::Committed { height: Height(1) }
                        } else {
                            SubmissionStatus::Absent
                        },
                    }
                }
                _ => panic!("unexpected coordination request"),
            };
            request.reply_to.send(Ok(response)).unwrap();
        }
    });
    let work = personal_work(
        dir.path(),
        BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into())),
        RootStatus::Unlocked { public_key: [7; 32] },
        CreatorDescriptorState::Created { descriptor },
    );
    for _ in 0..3 {
        assert_eq!(work.initialize().await, crate::user::PersonalChainState::Initializing);
    }
    assert_eq!(
        work.initialize().await,
        crate::user::PersonalChainState::Hosted {
            domain: DomainId([4; 32]),
            role: PersonalChainRole::Creator
        }
    );
    let events = observed.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| **event != "genesis")
            .copied()
            .collect::<Vec<_>>(),
        vec!["machine", "user", "binding"]
    );
    assert_eq!(events.first(), Some(&"genesis"));
    server.abort();
}

#[tokio::test]
async fn personal_chain_without_published_services_is_pending() {
    let dir = tempdir().unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(4);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    assert!(actor.spawn_personal_chain().is_none());
    let response = actor
        .handle_message(UserRequestPayload::ReadPersonalChainState)
        .await
        .unwrap();
    assert!(matches!(
        response,
        UserResponse::PersonalChainStateRead {
            state: crate::user::PersonalChainState::Pending {
                reason: crate::user::PersonalChainPendingReason::ServicesUnavailable
            }
        }
    ));
}

#[tokio::test]
async fn personal_validator_update_refuses_a_locked_root() {
    use crate::enclave::certificates::CreatorDescriptorState;
    use aves::coordination::MachineId;

    let dir = tempdir().unwrap();
    let work = personal_work(
        dir.path(),
        aves::bus::BusRpcContext::unavailable(),
        RootStatus::Locked { public_key: [7; 32] },
        CreatorDescriptorState::None,
    );
    let (_tx, rx) = mpsc::channel(1);
    let (broadcast, _events) = mpsc::channel(1);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    actor.enclave = Some(work.enclave);
    actor
        .chain_state_sender
        .send_replace(crate::user::PersonalChainState::Hosted {
            domain: aves::coordination::DomainId([4; 32]),
            role: PersonalChainRole::Creator,
        });
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::SetPersonalValidators {
                machines: vec![(MachineId([1; 32]), 1)],
                total: 1
            })
            .await,
        Err(UserError::PersonalValidatorRootLocked)
    ));
}

#[tokio::test]
async fn rejected_personal_validator_submission_is_reported() {
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionRejectionReason,
        SubmissionStatus,
    };
    use aves::coordination::{CoordinationEventId, DomainId};
    use aves::utils::test_support::MockBus;

    let (sender, mut bus) = MockBus::new(1);
    let server = tokio::spawn(async move {
        let envelope = bus.recv_request().await.unwrap();
        let request = envelope
            .test_downcast::<CoordinationRequest>()
            .ok()
            .unwrap();
        assert!(matches!(
            request.payload,
            CoordinationRequestPayload::GetSubmissionStatus { .. }
        ));
        request
            .reply_to
            .send(Ok(CoordinationResponse::SubmissionStatus {
                status: SubmissionStatus::Rejected {
                    reason: SubmissionRejectionReason::InvalidPayload,
                    height: aves::coordination::Height(2),
                },
            }))
            .unwrap();
    });
    let status = super::validator_status(
        &BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into())),
        DomainId([4; 32]),
        CoordinationEventId::from_bytes([2; 32]),
    )
    .await
    .unwrap();
    assert_eq!(status, crate::user::PersonalValidatorSubmissionState::Rejected);
    server.await.unwrap();
}

#[tokio::test]
async fn rejected_validator_update_returns_the_unchanged_committed_roster() {
    use crate::coordination::{
        YachCoordinationDomain, YachCoordinationRequest, YachCoordinationRequestPayload, YachCoordinationResponse,
    };
    use crate::enclave::certificates::CreatorDescriptorState;
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionRejectionReason,
        SubmissionStatus,
    };
    use aves::coordination::{CoordinationDomain, CoordinationEventId, DomainId};
    use aves::utils::test_support::MockBus;

    let dir = tempdir().unwrap();
    let (descriptor, _, _) = personal_fixture();
    let (sender, mut bus) = MockBus::new(8);
    let server = tokio::spawn(async move {
        let mut status_requests = 0;
        while let Some(envelope) = bus.recv_request().await {
            if envelope.test_target() == std::any::TypeId::of::<YachCoordinationDomain>() {
                let request = envelope
                    .test_downcast::<YachCoordinationRequest>()
                    .ok()
                    .unwrap();
                let response = match request.payload {
                    YachCoordinationRequestPayload::GetMemberPower { .. } => YachCoordinationResponse::MemberPower {
                        power: None,
                        split: None,
                    },
                    YachCoordinationRequestPayload::SubmitMemberPowerChanged { .. }
                    | YachCoordinationRequestPayload::SubmitMemberValidatorSplitChanged { .. } => {
                        YachCoordinationResponse::TransactionSubmitted {
                            event_id: CoordinationEventId::from_bytes([1; 32]),
                        }
                    }
                    _ => panic!("unexpected coordination request"),
                };
                request.reply_to.send(Ok(response)).unwrap();
                continue;
            }
            assert_eq!(envelope.test_target(), std::any::TypeId::of::<CoordinationDomain>());
            let request = envelope
                .test_downcast::<CoordinationRequest>()
                .ok()
                .unwrap();
            let response = match request.payload {
                CoordinationRequestPayload::GetSubmissionStatus { .. } => {
                    status_requests += 1;
                    CoordinationResponse::SubmissionStatus {
                        status: SubmissionStatus::Rejected {
                            reason: SubmissionRejectionReason::InvalidPayload,
                            height: aves::coordination::Height(2),
                        },
                    }
                }
                _ => panic!("unexpected coordination request"),
            };
            request.reply_to.send(Ok(response)).unwrap();
            if status_requests == 2 {
                break;
            }
        }
    });
    let work = personal_work(
        dir.path(),
        BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into())),
        RootStatus::Unlocked { public_key: [7; 32] },
        CreatorDescriptorState::Created { descriptor },
    );
    let (_tx, rx) = mpsc::channel(1);
    let (broadcast, _events) = mpsc::channel(1);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    actor.context = work.context.clone();
    actor.enclave = Some(work.enclave);
    actor.root_signing = Some(work.root_signing);
    actor
        .chain_state_sender
        .send_replace(crate::user::PersonalChainState::Hosted {
            domain: DomainId([4; 32]),
            role: PersonalChainRole::Creator,
        });
    let response = actor
        .handle_message(UserRequestPayload::SetPersonalValidators {
            machines: Vec::new(),
            total: 3,
        })
        .await
        .unwrap();
    let UserResponse::PersonalValidatorsSet { update } = response else {
        panic!("unexpected response")
    };
    assert_eq!(update.roster.total, 0);
    assert!(update.roster.validators.is_empty());
    assert_eq!(
        update.power_status,
        crate::user::PersonalValidatorSubmissionState::Rejected
    );
    assert_eq!(
        update.split_status,
        crate::user::PersonalValidatorSubmissionState::Rejected
    );
    server.await.unwrap();
}

#[test]
fn local_avatar_is_normalized_and_invalid_replacement_preserves_it() {
    let config = tempdir().unwrap();
    let selection = tempdir().unwrap();
    let source = selection.path().join("chosen.png");
    image::RgbaImage::from_pixel(2, 3, image::Rgba([10, 20, 30, 255]))
        .save(&source)
        .unwrap();
    assert!(super::read_local_avatar(config.path()).unwrap().is_none());
    let saved = super::save_local_avatar(config.path(), &source).unwrap();
    std::fs::remove_file(&source).unwrap();
    assert_eq!(super::read_local_avatar(config.path()).unwrap(), Some(saved.clone()));
    std::fs::write(&source, b"not an image").unwrap();
    assert!(super::save_local_avatar(config.path(), &source).is_err());
    assert_eq!(super::read_local_avatar(config.path()).unwrap(), Some(saved));
}

#[test]
fn root_public_identity_does_not_confuse_rootless_with_locked() {
    let key = [7; 32];
    assert_eq!(super::local_root_public_key(RootStatus::Rootless), None);
    assert_eq!(
        super::local_root_public_key(RootStatus::Plaintext { public_key: key }),
        Some(key)
    );
    assert_eq!(
        super::local_root_public_key(RootStatus::Locked { public_key: key }),
        Some(key)
    );
    assert_eq!(
        super::local_root_public_key(RootStatus::Unlocked { public_key: key }),
        Some(key)
    );
}

#[test]
fn public_id_is_initialized_only_for_a_root_and_survives_rotation() {
    let mut state = UserState::default();
    assert!(
        !super::initialize_public_id(&mut state, RootStatus::Rootless, || panic!("rootless generated an id")).unwrap()
    );
    assert_eq!(state.public_id, None);
    let user_id = UserId([42; 32]);
    assert!(
        super::initialize_public_id(&mut state, RootStatus::Locked { public_key: [1; 32] }, || Ok(user_id)).unwrap()
    );
    let mut reopened: UserState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    assert!(
        !super::initialize_public_id(&mut reopened, RootStatus::Unlocked { public_key: [2; 32] }, || panic!(
            "rotation generated an id"
        ))
        .unwrap()
    );
    assert_eq!(reopened.public_id, Some(user_id));
}

#[test]
fn public_identity_round_trip_contains_only_owner_public_facts() {
    let key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    let identity = UserPublicIdentity {
        user_id: None,
        sonya_project_id: None,
        display_name: Some("Ada".into()),
        avatar_letter: Some("A".into()),
        earned_bills: vec![BillNumber::Bill01],
        local_root_public_key: None,
        machine: MachineStatus {
            inventory: MachineInventory {
                local: MachineRecord {
                    machine_key: key.into(),
                    name: "local".into(),
                },
            },
            transport_identity: key.parse().unwrap(),
            peers: PeerAvailability {
                admitted_remote_machines: vec![],
                online: OnlineState::Unavailable,
            },
        },
    };
    let encoded = to_value(&identity).unwrap();
    let object = encoded.as_object().unwrap();
    assert_eq!(object.len(), 7);
    assert_eq!(object["display_name"], "Ada");
    assert_eq!(object["avatar_letter"], "A");
    assert_eq!(object["earned_bills"], serde_json::json!(["bill01"]));
    assert!(object.contains_key("local_root_public_key"));
    assert!(object.contains_key("machine"));
    assert_eq!(from_value::<UserPublicIdentity>(encoded).unwrap(), identity);

    let state = UserState {
        display_name: Some("Ada".into()),
        avatar_letter: Some("A".into()),
        bills: vec![Bill {
            number: BillNumber::Bill01,
            reason: "private reason".into(),
            earned_at: 123,
            scene: None,
            celebration_shown: true,
        }],
        first_touch: FirstTouch {
            selected_provider: Some("private provider".into()),
            welcome_session_id: Some(DiscussSessionId::new()),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(super::public_identity(state, None, identity.machine.clone()), identity);
}

#[tokio::test]
async fn verified_adoption_survives_restart_without_changing_local_preferences() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider {
            provider: "local".into(),
        })
        .await
        .unwrap();
    let user_id = UserId([42; 32]);
    let project_id = ProjectId("shared-sonya".into());
    actor
        .handle_message(UserRequestPayload::AdoptVerifiedIdentity {
            user_id,
            sonya_project_id: Some(project_id.clone()),
        })
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::AdoptVerifiedIdentity {
                user_id: UserId([43; 32]),
                sonya_project_id: None,
            })
            .await,
        Err(UserError::InvalidInput)
    ));
    drop(actor);
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut reopened = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let UserResponse::UserStateRead { state } = reopened
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(state.public_id, Some(user_id));
    assert_eq!(state.sonya_project_id, Some(project_id));
    assert_eq!(state.first_touch.selected_provider.as_deref(), Some("local"));
}

#[tokio::test]
async fn public_identity_fails_when_enclave_is_unavailable() {
    let dir = tempdir().unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(4);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::GetUserPublicIdentity)
            .await,
        Err(UserError::ChannelReceive)
    ));
}

#[test]
fn approval_is_unconditional_and_only_marked_override_qualifies() {
    use crate::gate::DecisionKind;
    assert!(super::qualifies(DecisionKind::Approval, false));
    assert!(super::qualifies(DecisionKind::Override, true));
    assert!(!super::qualifies(DecisionKind::Override, false));
    assert!(!super::qualifies(DecisionKind::Decline, true));
}

#[test]
fn approval_unlocks_all_views_and_suppresses_only_legacy_replays() {
    for legacy in [false, true] {
        let mut state = UserState::default();
        if legacy {
            state.unlocked_views.insert(ViewKey::Flows);
        }
        super::grant_first_approval(&mut state).unwrap();
        assert_eq!(state.unlocked_views.len(), 5);
        assert!(state.tabs_unlocked());
        assert_eq!(state.bills[0].number, BillNumber::Bill02Approval);
        assert_eq!(state.bills[0].reason, "Approved your first ticket");
        assert_eq!(state.bills[0].celebration_shown, legacy);
        super::grant_first_approval(&mut state).unwrap();
        assert_eq!(state.bills.len(), 1);
        assert_eq!(state.bills[0].celebration_shown, legacy);
    }
}

#[test]
fn new_bill_names_and_room_mapping_are_stable() {
    for (bill, name) in [
        (BillNumber::Bill02Orientation, "bill02Orientation"),
        (BillNumber::Bill02Approval, "bill02Approval"),
        (BillNumber::Bill03Build, "bill03Build"),
    ] {
        assert_eq!(to_value(bill).unwrap(), name);
        assert_eq!(from_value::<BillNumber>(Value::String(name.into())).unwrap(), bill);
    }
    assert_eq!(
        from_value::<BillNumber>(Value::String("bill03Tasks".into())).unwrap(),
        BillNumber::Bill03Routines
    );
    assert_eq!(
        WorkshopRoom::of_bill(BillNumber::Bill03Build),
        Some(WorkshopRoom::Build)
    );
    assert_eq!(WorkshopRoom::Tasks.bill(), Some(BillNumber::Bill03Routines));
    for bill in [
        BillNumber::Bill01,
        BillNumber::Bill02Orientation,
        BillNumber::Bill03Build,
        BillNumber::Bill03Routines,
    ] {
        let mut state = UserState::default();
        super::grant(&mut state, bill, "earned").unwrap();
        assert!(state.unlocked_views.is_empty());
        assert!(!state.tabs_unlocked());
    }
}

#[tokio::test]
async fn workshop_bill_award_is_privileged_idempotent_and_does_not_unlock_a_view() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, mut events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let award = UserRequestPayload::AwardRoomBill {
        room: WorkshopRoom::Stages,
        reason: "Verified use".into(),
    };
    actor.handle_message(award.clone()).await.unwrap();
    actor.handle_message(award).await.unwrap();
    assert!(matches!(
        events.recv().await,
        Some(crate::user::UserBroadcast::StateChanged)
    ));
    assert!(
        matches!(events.recv().await, Some(crate::user::UserBroadcast::UnlockChanged { views, bills })
        if views.is_empty() && bills == vec![BillNumber::Bill03Stages])
    );
    assert!(events.try_recv().is_err());
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(
        state
            .bills
            .iter()
            .filter(|bill| bill.number == BillNumber::Bill03Stages)
            .count(),
        1
    );
    assert!(state.unlocked_views.is_empty());
    assert!(!state.room_unlocked(WorkshopRoom::Stages));
    assert!(!state.room_unlocked(WorkshopRoom::Tasks));
}

#[tokio::test]
async fn room_bills_are_recognition_only_including_routines() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::AwardRoomBill {
            room: WorkshopRoom::Stages,
            reason: "User asked Sonya".into(),
        })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(!state.room_unlocked(WorkshopRoom::Stages));
    assert!(!state.room_unlocked(WorkshopRoom::Tasks));
    actor
        .handle_message(UserRequestPayload::AwardRoomBill {
            room: WorkshopRoom::Tasks,
            reason: "User asked Sonya".into(),
        })
        .await
        .unwrap();
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(
        state
            .bills
            .iter()
            .any(|bill| bill.number == BillNumber::Bill03Routines)
    );
    assert!(state.unlocked_views.is_empty());
}

#[test]
fn workshop_entry_and_tabs_preserve_only_relevant_evidence() {
    let mut state = UserState::default();
    assert!(!state.workshop_visible());
    for number in [BillNumber::Bill02s, BillNumber::Bill02r, BillNumber::Bill02c] {
        let mut state = UserState::default();
        state.bills.push(Bill {
            number,
            reason: "earned".into(),
            earned_at: 0,
            scene: None,
            celebration_shown: true,
        });
        assert!(state.workshop_visible());
        assert!(state.tabs_unlocked());
    }
    state.first_touch.finished = true;
    assert!(state.workshop_visible());
    assert!(!state.tabs_unlocked());
    state.unlocked_views.insert(ViewKey::Flows);
    assert!(state.tabs_unlocked());
}

#[tokio::test]
async fn room_bill_award_requires_a_nonempty_reason() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::AwardRoomBill {
                room: WorkshopRoom::Stages,
                reason: "  ".into()
            })
            .await,
        Err(UserError::InvalidInput)
    ));
}

#[tokio::test]
async fn first_bill_two_is_durable_and_does_not_invent_identity() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, mut events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let grant = UserRequestPayload::VerifiedSonya {
        payload: Box::new(UserRequestPayload::GrantOrientation {
            reason: "Ready to shape".into(),
        }),
    };
    actor.handle_message(grant.clone()).await.unwrap();
    actor.handle_message(grant).await.unwrap();
    assert!(matches!(
        events.recv().await,
        Some(crate::user::UserBroadcast::StateChanged)
    ));
    assert!(matches!(
        events.recv().await,
        Some(crate::user::UserBroadcast::UnlockChanged { .. })
    ));
    assert!(events.try_recv().is_err());
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(state.unlocked_views.is_empty());
    assert_eq!(state.bills.len(), 1);
    assert!(!state.identity_collected);
    assert_eq!(state.display_name, None);
}

#[tokio::test]
async fn task_context_and_cue_survive_actor_restart_and_fence_duplicates() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast.clone());
    let write = UserRequestPayload::SetFirstTouchTaskContext {
        text: Some("Repair the parser".into()),
    };
    assert!(matches!(
        actor.handle_message(write.clone()).await,
        Err(UserError::SonyaScopeRequired)
    ));
    actor
        .handle_message(UserRequestPayload::VerifiedSonya {
            payload: Box::new(write),
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::RecordHelloWorldCue)
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordHelloWorldCue)
            .await,
        Err(UserError::CueStateInvalid)
    ));
    drop(actor);
    let (_tx, rx) = mpsc::channel(4);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    assert!(
        matches!(actor.handle_message(UserRequestPayload::ReadFirstTouchTaskContext).await.unwrap(), UserResponse::FirstTouchTaskContextRead { text: Some(text) } if text == "Repair the parser")
    );
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::ReadHelloWorldCue)
            .await
            .unwrap(),
        UserResponse::HelloWorldCueRead {
            cue: HelloWorldCueState::Pending
        }
    ));
    actor
        .handle_message(UserRequestPayload::FailHelloWorldCue)
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::RecordHelloWorldCue)
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::ResolveHelloWorldCue)
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordHelloWorldCue)
            .await,
        Err(UserError::CueStateInvalid)
    ));
}

#[tokio::test]
async fn orientation_requires_verified_ingress_and_a_reason() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::GrantOrientation { reason: "done".into() })
            .await,
        Err(UserError::SonyaScopeRequired)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::VerifiedSonya {
                payload: Box::new(UserRequestPayload::GrantOrientation { reason: " ".into() })
            })
            .await,
        Err(UserError::InvalidInput)
    ));
}

#[tokio::test]
async fn configured_connected_and_finished_are_independent() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::RecordExistingProfile)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(state.first_touch.existing_profile_observed);
    assert!(!state.first_touch.provider_connected);
    assert!(!state.first_touch.finished);
    assert_eq!(state.first_touch.welcome_session_id, None);
}

#[tokio::test]
async fn celebration_and_first_touch_survive_actor_recreation() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    actor
        .handle_message(UserRequestPayload::SetIdentity {
            display_name: "Ada".into(),
            avatar_letter: "A".into(),
        })
        .await
        .unwrap();
    let session = DiscussSessionId::new();
    actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider {
            provider: "provider".into(),
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::RecordWelcomeSession {
            provider: "provider".into(),
            welcome_session_id: session,
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::RecordProviderConnected {
            provider: "provider".into(),
            welcome_session_id: session,
        })
        .await
        .unwrap();
    let project_id = ProjectId("project".into());
    actor
        .handle_message(UserRequestPayload::RecordFirstTouchProject {
            project_id: project_id.clone(),
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::FinishFirstTouch {
            provider: "provider".into(),
            welcome_session_id: session,
            project_id,
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::MarkCelebrationShown {
            bill: BillNumber::Bill01,
        })
        .await
        .unwrap();
    drop(actor);
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut reopened = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let UserResponse::UserStateRead { state } = reopened
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(state.display_name.as_deref(), Some("Ada"));
    assert!(state.identity_collected);
    assert_eq!(state.first_touch.welcome_session_id, Some(session));
    assert!(state.first_touch.provider_connected);
    assert!(state.first_touch.finished);
    assert_eq!(state.bills[0].number, BillNumber::Bill01);
    assert_eq!(state.bills[0].reason, crate::labels::user::FIRST_TOUCH_COMPLETED);
    assert!(state.bills[0].celebration_shown);
}

#[tokio::test]
async fn welcome_and_connection_reject_stale_provider_and_session() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let first = DiscussSessionId::new();
    let second = DiscussSessionId::new();
    actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider { provider: "a".into() })
        .await
        .unwrap();
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::RecordWelcomeSession {
            provider: "a".into(),
            welcome_session_id: first,
        })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(!state.first_touch.provider_connected);
    assert_eq!(state.first_touch.welcome_session_id, Some(first));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: first,
                project_id: ProjectId("project".into())
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordProviderConnected {
                provider: "a".into(),
                welcome_session_id: second
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordProviderConnected {
                provider: "b".into(),
                welcome_session_id: first
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    actor
        .handle_message(UserRequestPayload::RecordProviderConnected {
            provider: "a".into(),
            welcome_session_id: first,
        })
        .await
        .unwrap();
    let project_id = ProjectId("project".into());
    actor
        .handle_message(UserRequestPayload::RecordFirstTouchProject {
            project_id: project_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: first,
                project_id: project_id.clone()
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    actor
        .handle_message(UserRequestPayload::SetIdentity {
            display_name: "Ada".into(),
            avatar_letter: "A".into(),
        })
        .await
        .unwrap();
    let finish = UserRequestPayload::FinishFirstTouch {
        provider: "a".into(),
        welcome_session_id: first,
        project_id: project_id.clone(),
    };
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "b".into(),
                welcome_session_id: first,
                project_id: project_id.clone()
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: second,
                project_id: project_id.clone()
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: first,
                project_id: ProjectId("other".into())
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    actor.handle_message(finish).await.unwrap();
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider { provider: "b".into() })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(!state.first_touch.provider_connected);
    assert_eq!(state.first_touch.welcome_session_id, None);
    assert!(state.first_touch.finished);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordWelcomeSession {
                provider: "a".into(),
                welcome_session_id: first
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordProviderConnected {
                provider: "a".into(),
                welcome_session_id: first
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(state.first_touch.selected_provider.as_deref(), Some("b"));
    assert_eq!(state.first_touch.welcome_session_id, None);
    assert!(!state.first_touch.provider_connected);
    assert!(state.first_touch.finished);
}

#[test]
fn malformed_stored_welcome_identity_is_rejected_at_deserialization() {
    let session = DiscussSessionId::new();
    let stored = FirstTouch {
        welcome_session_id: Some(session),
        ..Default::default()
    };
    let value = to_value(&stored).unwrap();
    assert_eq!(from_value::<FirstTouch>(value.clone()).unwrap(), stored);
    let mut malformed = value;
    malformed["welcome_session_id"] = Value::String("not-a-uuid".into());
    assert!(from_value::<FirstTouch>(malformed).is_err());
}

#[tokio::test]
async fn first_touch_project_failure_is_recorded_and_cleared() {
    let (_dir, mut actor, _events) = sticky_note_setup().await;
    actor
        .handle_message(UserRequestPayload::RecordFirstTouchProjectFailure {
            path: "/chosen/repo".into(),
            error: "not a repository".into(),
        })
        .await
        .unwrap();
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    let attempt = state.first_touch.failed_project_attempt.unwrap();
    assert_eq!(attempt.path, "/chosen/repo");
    assert_eq!(attempt.error, "not a repository");
    actor
        .handle_message(UserRequestPayload::ClearFirstTouchProjectFailure)
        .await
        .unwrap();
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(state.first_touch.failed_project_attempt.is_none());
}

async fn sticky_note_setup() -> (tempfile::TempDir, Actor, mpsc::Receiver<crate::user::UserBroadcast>) {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, events) = mpsc::channel(32);
    let actor = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    (dir, actor, events)
}

#[tokio::test]
async fn unrelated_user_write_retains_opaque_brief_and_hides_it_from_reads() {
    let (dir, mut actor, _events) = sticky_note_setup().await;
    let database = crate::utils::database::open_local_db(dir.path())
        .await
        .unwrap();
    let connection = aves::utils::database::connect_database(&database)
        .await
        .unwrap();
    for brief in [serde_json::json!({"nested": [1, null, {"future": true}]}), Value::Null] {
        let mut record = to_value(UserState::default()).unwrap();
        record["day_briefing"] = brief.clone();
        connection
            .execute(super::WRITE_SQL, (record.to_string(),))
            .await
            .unwrap();
        let UserResponse::UserStateChanged { state } = actor
            .handle_message(UserRequestPayload::SetIdentity {
                display_name: "Ada".into(),
                avatar_letter: "A".into(),
            })
            .await
            .unwrap()
        else {
            panic!("unexpected response")
        };
        assert!(to_value(state).unwrap().get("day_briefing").is_none());
        let UserResponse::UserStateRead { state } = actor
            .handle_message(UserRequestPayload::GetUserState)
            .await
            .unwrap()
        else {
            panic!("unexpected response")
        };
        assert!(to_value(state).unwrap().get("day_briefing").is_none());
        let mut rows = connection.query(super::READ_SQL, ()).await.unwrap();
        let json: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        let saved: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(saved.get("day_briefing"), Some(&brief));
    }
}

#[tokio::test]
async fn unrelated_user_write_does_not_add_missing_brief_key() {
    let (dir, mut actor, _events) = sticky_note_setup().await;
    let database = crate::utils::database::open_local_db(dir.path())
        .await
        .unwrap();
    let connection = aves::utils::database::connect_database(&database)
        .await
        .unwrap();
    let record = to_value(UserState::default()).unwrap();
    connection
        .execute(super::WRITE_SQL, (record.to_string(),))
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::SetIdentity {
            display_name: "Ada".into(),
            avatar_letter: "A".into(),
        })
        .await
        .unwrap();
    let mut rows = connection.query(super::READ_SQL, ()).await.unwrap();
    let json: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
    let saved: Value = serde_json::from_str(&json).unwrap();
    assert!(saved.get("day_briefing").is_none());
}

async fn create_note(actor: &mut Actor, markdown: &str) -> StickyNote {
    let UserResponse::StickyNoteCreated { note } = actor
        .handle_message(UserRequestPayload::CreateStickyNote {
            note: CreateStickyNote {
                markdown: markdown.into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    note
}

async fn list_notes(actor: &mut Actor) -> Vec<StickyNote> {
    let UserResponse::StickyNotesListed { notes } = actor
        .handle_message(UserRequestPayload::ListStickyNotes)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    notes
}

#[tokio::test]
async fn sticky_notes_persist_verbatim_and_survive_actor_recreation() {
    let (dir, mut actor, _events) = sticky_note_setup().await;
    let body = "  first  line\n\n  * second *\n";
    let created = create_note(&mut actor, body).await;
    assert!(created.id.0 > 0);
    assert_eq!(created.markdown, body);
    let notes = list_notes(&mut actor).await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, created.id);
    assert_eq!(notes[0].markdown, body);
    drop(actor);
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut reopened = Actor::new(dir.path().to_owned(), dir.path().to_owned(), rx, broadcast);
    let notes = list_notes(&mut reopened).await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, created.id);
    assert_eq!(notes[0].markdown, body);
}

#[tokio::test]
async fn sticky_notes_keep_creation_order_and_never_reuse_deleted_ids() {
    let (_dir, mut actor, _events) = sticky_note_setup().await;
    let first = create_note(&mut actor, "first").await;
    let second = create_note(&mut actor, "second").await;
    assert!(second.id.0 > first.id.0);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::UpdateStickyNote {
                note: UpdateStickyNote {
                    id: first.id,
                    markdown: " edited\nbody ".into()
                },
            })
            .await
            .unwrap(),
        UserResponse::StickyNoteUpdated
    ));
    let notes = list_notes(&mut actor).await;
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].id, second.id);
    assert_eq!(notes[0].markdown, "second");
    assert_eq!(notes[1].id, first.id);
    assert_eq!(notes[1].markdown, " edited\nbody ");
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::DeleteStickyNote { id: second.id })
            .await
            .unwrap(),
        UserResponse::StickyNoteDeleted
    ));
    let third = create_note(&mut actor, "third").await;
    assert!(third.id.0 > second.id.0);
    let notes = list_notes(&mut actor).await;
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].id, third.id);
    assert_eq!(notes[1].id, first.id);
}

#[tokio::test]
async fn sticky_notes_reject_blank_bodies_and_missing_ids_without_changes() {
    let (_dir, mut actor, _events) = sticky_note_setup().await;
    let existing = create_note(&mut actor, "unchanged").await;
    for blank in ["", " \t\n "] {
        assert!(matches!(
            actor
                .handle_message(UserRequestPayload::CreateStickyNote {
                    note: CreateStickyNote { markdown: blank.into() },
                })
                .await,
            Err(UserError::StickyNoteBlank)
        ));
        assert!(matches!(
            actor
                .handle_message(UserRequestPayload::UpdateStickyNote {
                    note: UpdateStickyNote {
                        id: existing.id,
                        markdown: blank.into()
                    },
                })
                .await,
            Err(UserError::StickyNoteBlank)
        ));
    }
    let missing = StickyNoteId(existing.id.0 + 1);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::UpdateStickyNote {
                note: UpdateStickyNote {
                    id: missing,
                    markdown: "valid".into()
                },
            })
            .await,
        Err(UserError::StickyNoteNotFound)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::DeleteStickyNote { id: missing })
            .await,
        Err(UserError::StickyNoteNotFound)
    ));
    let notes = list_notes(&mut actor).await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, existing.id);
    assert_eq!(notes[0].markdown, "unchanged");
}

#[tokio::test]
async fn sticky_notes_broadcast_once_per_successful_write_only() {
    use crate::user::UserBroadcast;

    let (_dir, mut actor, mut events) = sticky_note_setup().await;
    assert!(list_notes(&mut actor).await.is_empty());
    assert!(events.try_recv().is_err());
    let note = create_note(&mut actor, "original").await;
    assert!(matches!(events.try_recv(), Ok(UserBroadcast::StickyNotesChanged)));
    assert!(events.try_recv().is_err());
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::UpdateStickyNote {
                note: UpdateStickyNote {
                    id: note.id,
                    markdown: "updated".into()
                },
            })
            .await
            .unwrap(),
        UserResponse::StickyNoteUpdated
    ));
    assert!(matches!(events.try_recv(), Ok(UserBroadcast::StickyNotesChanged)));
    assert!(events.try_recv().is_err());
    list_notes(&mut actor).await;
    assert!(events.try_recv().is_err());
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::CreateStickyNote {
                note: CreateStickyNote { markdown: " \n".into() },
            })
            .await,
        Err(UserError::StickyNoteBlank)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::UpdateStickyNote {
                note: UpdateStickyNote {
                    id: note.id,
                    markdown: " ".into()
                },
            })
            .await,
        Err(UserError::StickyNoteBlank)
    ));
    let missing = StickyNoteId(note.id.0 + 1);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::UpdateStickyNote {
                note: UpdateStickyNote {
                    id: missing,
                    markdown: "valid".into()
                },
            })
            .await,
        Err(UserError::StickyNoteNotFound)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::DeleteStickyNote { id: missing })
            .await,
        Err(UserError::StickyNoteNotFound)
    ));
    assert!(events.try_recv().is_err());
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::DeleteStickyNote { id: note.id })
            .await
            .unwrap(),
        UserResponse::StickyNoteDeleted
    ));
    assert!(matches!(events.try_recv(), Ok(UserBroadcast::StickyNotesChanged)));
    assert!(events.try_recv().is_err());
    assert!(list_notes(&mut actor).await.is_empty());
    assert!(events.try_recv().is_err());
}
